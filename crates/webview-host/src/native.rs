//! Native WebView2 (Windows) / WKWebView (macOS) shell using Wry.
//!
//! The local Vite bundle is served through one custom scheme; no dev server or
//! arbitrary file URL is used. `POST /__atlas/ipc` is the typed login/session
//! bridge; `/__atlas/api` and the same-origin `/api/` route forward HTTP
//! requests with a token injected only inside Rust.
//! Linux is intentionally not compiled here yet and keeps the egui fallback.

use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::bridge::{
    ApiProxyCall, ApiProxyDispatcher, ApiProxyReply, ApiProxyRequest, DesktopBridge, IpcDispatcher,
};
use crate::desktop_settings::{DesktopSettings, DesktopSettingsCommand};
use atlas_core::desktop_ipc_contract::{Response, parse_request};
use atlas_core::web_dist::{API_PROXY_PATH, IPC_PATH, WebBundle, WebBundleError};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::WindowBuilder;
use wry::http::{Method, Response as HttpResponse, StatusCode, header::CONTENT_TYPE};
use wry::{WebContext, WebViewBuilder};

/// Preload API injected into the local document. Passwords are passed through
/// the local custom-scheme request only; responses never carry a token.
pub const BRIDGE_INIT_SCRIPT: &str = r#"
(() => {
  const pending = new Map();
  let nextId = 1;
  let desktopOnline = true;
  const setDesktopOnline = (next) => {
    if (desktopOnline === next) return;
    desktopOnline = next;
    try { window.dispatchEvent(new Event(next ? "online" : "offline")); } catch { /* */ }
  };
  try {
    const navigatorProto = typeof Navigator !== "undefined" ? Navigator.prototype : null;
    if (navigatorProto) Object.defineProperty(navigatorProto, "onLine", { configurable: true, get: () => desktopOnline });
  } catch { /* older engines keep the native flag */ }
  const nativeFetch = window.fetch.bind(window);
  const isApiUrl = (input) => {
    try {
      const raw = typeof input === "string" ? input : (input && typeof input.url === "string" ? input.url : "");
      const url = new URL(raw, location.href);
      return url.origin === location.origin && url.pathname.startsWith("/api/");
    } catch { return false; }
  };
  window.fetch = async (input, init) => {
    const apiCall = isApiUrl(input);
    try {
      const response = await nativeFetch(input, init);
      if (apiCall) {
        if (response.status === 502 || response.status === 504) {
          try {
            const payload = await response.clone().json();
            const code = payload && payload.code;
            setDesktopOnline(!(code === "desktop_proxy_unavailable" || code === "desktop_proxy_timeout"));
          } catch { setDesktopOnline(true); }
        } else {
          setDesktopOnline(true);
        }
      }
      return response;
    } catch (error) {
      if (apiCall) setDesktopOnline(false);
      throw error;
    }
  };
  async function request(operation, fields) {
    const id = nextId++;
    const response = await fetch("/__atlas/ipc", {
      method: "POST",
      cache: "no-store",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ version: 2, id, operation, ...fields }),
    });
    if (!response.ok) throw new Error("desktop_ipc_unavailable");
    const result = await response.json();
    if (result?.status === "error" && (result.error === "transport" || result.error === "timeout")) {
      setDesktopOnline(false);
    } else if (result?.status === "ok" && (operation === "login" || operation === "verify_otp")) {
      setDesktopOnline(true);
    }
    return result;
  }
  async function apiRequest(input) {
    let response;
    try {
      response = await fetch("/__atlas/api", {
        method: "POST",
        cache: "no-store",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          path: String(input?.path || ""),
          method: String(input?.method || "GET"),
          headers: input?.headers || {},
          body: typeof input?.body === "string" ? input.body : null,
        }),
        signal: input?.signal,
      });
    } catch (error) {
      setDesktopOnline(false);
      throw error;
    }
    if (!response.ok) throw new Error("desktop_api_unavailable");
    const result = await response.json();
    if (result && typeof result.status === "number") {
      const code = result.body && result.body.code;
      if ((result.status === 502 || result.status === 504) && (code === "desktop_proxy_unavailable" || code === "desktop_proxy_timeout")) {
        setDesktopOnline(false);
      } else if (result.status > 0) {
        setDesktopOnline(true);
      }
    }
    return result;
  }
  async function settingsCommand(command, fields) {
    const response = await fetch("/__atlas/settings", {
      method: "POST",
      cache: "no-store",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(Object.assign({ action: command }, fields || {})),
    });
    if (!response.ok) throw new Error("desktop_settings_unavailable");
    return await response.json();
  }
  window.atlasDesktop = Object.freeze({
    getCapabilities: () => request("get_capabilities", {}),
    login: (username, password) => request("login", { username, password }),
    verifyOtp: (code) => request("verify_otp", { code }),
    getSessionStatus: () => request("get_session_status", {}),
    logout: () => request("logout", {}),
    apiRequest,
    getDesktopSettings: () => settingsCommand("get_state", {}),
    checkForUpdate: () => settingsCommand("check_for_update", {}),
    installUpdate: () => settingsCommand("install_update", {}),
    setAutoDownload: (enabled) => settingsCommand("set_auto_download", { enabled: !!enabled }),
    setAutoSilent: (enabled) => settingsCommand("set_auto_silent", { enabled: !!enabled }),
    setAutostart: (enabled) => settingsCommand("set_autostart", { enabled: !!enabled }),
  });
})();
"#;

/// Desktop-owned browser chrome layered over the bundled React document.
/// It adds a tab strip, profile/quick-action controls and a local updater /
/// autostart card inside the web Settings screen. All privileged operations
/// go through the closed host command endpoint; nothing here reads or writes
/// a session credential.
const DESKTOP_CHROME_SCRIPT: &str = r##"
(() => {
  const tabRouteTitle = (path) => {
    const p = String(path || "/").split("?")[0];
    const exact = {
      "/": "Tableau de bord", "/dashboard": "Tableau de bord", "/settings": "Réglages",
      "/products": "Produits", "/stock": "Stock", "/inventory": "Inventaire",
      "/sales": "Ventes", "/invoices": "Factures", "/clients": "Clients",
      "/suppliers": "Fournisseurs", "/expenses": "Dépenses", "/employees": "Employés",
      "/payroll": "Paie", "/reports": "Rapports", "/accounting": "Comptabilité",
      "/login": "Connexion", "/agent": "Agent IA", "/appointments": "Rendez-vous",
    };
    if (exact[p]) return exact[p];
    const part = p.split("/").filter(Boolean).pop() || "Accueil";
    return part.replace(/[-_]/g, " ").replace(/^./, (c) => c.toUpperCase());
  };
  const route = () => location.pathname + location.search;
  const nativePush = history.pushState.bind(history);
  const tabs = [];
  let active = 0;
  let bar, tabList, overflowMenu, profileMenu, overflowTrigger, profileTrigger, settingsPanel, settingsTimer, renderQueued = false;
  const onLoginRoute = () => location.pathname === "/login" || location.pathname === "/register" || location.pathname.startsWith("/auth/");
  const navigate = (path) => {
    if (path === route()) return;
    nativePush(null, "", path);
    window.dispatchEvent(new PopStateEvent("popstate"));
  };
  const syncRoute = () => {
    if (!tabs.length) tabs.push({ path: route(), title: tabRouteTitle(route()) });
    tabs[active].path = route();
    tabs[active].title = tabRouteTitle(route());
    renderChrome();
    ensureSettingsPanel();
  };
  history.pushState = function (...args) { const result = nativePush(...args); syncRoute(); return result; };
  const nativeReplace = history.replaceState.bind(history);
  history.replaceState = function (...args) { const result = nativeReplace(...args); syncRoute(); return result; };
  window.addEventListener("popstate", syncRoute);
  window.addEventListener("atlas-profile-changed", () => { renderProfile(); ensureSettingsPanel(); });

  const ICON_PATHS = {
    close: '<path d="M6 6l12 12M18 6 6 18"/>',
    plus: '<path d="M12 5v14M5 12h14"/>',
    home: '<path d="M3 10.5 12 3l9 7.5"/><path d="M5 9.5V21h14V9.5z"/>',
    settings: '<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>',
    refresh: '<path d="M20 11a8 8 0 1 0 1 5"/><path d="M20 4v7h-7"/>',
    more: '<circle cx="5" cy="12" r="1.25" fill="currentColor" stroke="none"/><circle cx="12" cy="12" r="1.25" fill="currentColor" stroke="none"/><circle cx="19" cy="12" r="1.25" fill="currentColor" stroke="none"/>',
    logout: '<path d="M10 17l5-5-5-5M15 12H3"/><path d="M15 4h4a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1h-4"/>',
  };
  const iconSvg = (name) => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">${ICON_PATHS[name] || ""}</svg>`;
  const button = (label, title, onClick, className, iconName) => {
    const element = document.createElement("button");
    element.type = "button";
    element.textContent = label;
    if (iconName) element.insertAdjacentHTML("afterbegin", iconSvg(iconName));
    element.title = title;
    element.setAttribute("aria-label", title);
    if (className) element.className = className;
    element.addEventListener("click", onClick);
    return element;
  };
  const closeMenus = () => {
    overflowMenu?.classList.remove("open");
    profileMenu?.classList.remove("open");
    overflowTrigger?.setAttribute("aria-expanded", "false");
    profileTrigger?.setAttribute("aria-expanded", "false");
  };

  function renderProfile() {
    if (!bar) return;
    const name = String(localStorage.getItem("stock_display_name") || localStorage.getItem("stock_auth_user") || "Compte").trim() || "Compte";
    const role = String(localStorage.getItem("stock_role") || "").trim();
    const initials = name.split(/\s+/).slice(0, 2).map((part) => part.slice(0, 1)).join("").toUpperCase() || "A";
    const chip = bar.querySelector("#atlas-desktop-profile-chip");
    if (chip) chip.textContent = name.slice(0, 22);
    const avatar = bar.querySelector("#atlas-desktop-profile-avatar");
    if (avatar) avatar.textContent = initials;
    const who = profileMenu?.querySelector("#atlas-desktop-profile-name");
    if (who) who.textContent = name;
    const whoRole = profileMenu?.querySelector("#atlas-desktop-profile-role");
    if (whoRole) whoRole.textContent = role || "Session locale";
    const menuAvatar = profileMenu?.querySelector("#atlas-desktop-profile-avatar-menu");
    if (menuAvatar) menuAvatar.textContent = initials;
  }

  function renderChrome() {
    if (!bar) return;
    bar.hidden = onLoginRoute();
    document.documentElement.style.setProperty("--atlas-desktop-chrome-height", bar.hidden ? "0px" : "40px");
    document.body.style.paddingTop = bar.hidden ? "" : "var(--atlas-desktop-chrome-height)";
    if (bar.hidden) return;
    if (!tabs.length) tabs.push({ path: route(), title: tabRouteTitle(route()) });
    tabList.replaceChildren();
    tabs.forEach((tab, index) => {
      const item = document.createElement("div");
      item.className = "atlas-desktop-tab" + (index === active ? " active" : "");
      item.setAttribute("role", "tab");
      item.setAttribute("aria-selected", index === active ? "true" : "false");
      const label = document.createElement("button");
      label.type = "button";
      label.className = "atlas-desktop-tab-label";
      label.textContent = tab.title;
      label.title = tab.path;
      label.addEventListener("click", () => {
        active = index;
        closeMenus();
        navigate(tab.path);
        renderChrome();
      });
      item.appendChild(label);
      if (tabs.length > 1) {
        const close = button("", "Fermer l’onglet", (event) => {
          event.stopPropagation();
          const closingActive = index === active;
          tabs.splice(index, 1);
          if (active > index) active -= 1;
          if (active >= tabs.length) active = tabs.length - 1;
          if (closingActive) navigate(tabs[active].path);
          renderChrome();
        }, "atlas-desktop-tab-close", "close");
        item.appendChild(close);
      }
      tabList.appendChild(item);
    });
    renderProfile();
  }

  function buildChrome() {
    const style = document.createElement("style");
    style.textContent = `
      html body .ac-topbar { top: var(--atlas-desktop-chrome-height, 0px) !important; }
      #atlas-desktop-tabs { position: fixed; top: 0; left: 0; right: 0; height: var(--atlas-desktop-chrome-height, 40px); z-index: 2147483000; display: flex; align-items: center; gap: 0; padding: 0 10px; background: var(--ac-paper, #ffffff); color: var(--ac-ink, #0f172a); border-bottom: 1px solid var(--ac-line, #e8eaef); font: 500 13px/1.2 var(--atlas-sans, "Mona Sans", "DM Sans", system-ui, sans-serif); box-shadow: none; }
      #atlas-desktop-tabs[hidden] { display: none; }
      #atlas-desktop-tab-list { display: flex; align-items: center; gap: 2px; min-width: 0; flex: 1; height: 100%; overflow: hidden; }
      .atlas-desktop-tab { display: flex; align-items: center; flex: 0 1 auto; height: 32px; min-width: 88px; max-width: 220px; margin-top: 4px; border: 1px solid transparent; border-radius: var(--atlas-radius, 4px) var(--atlas-radius, 4px) 0 0; background: transparent; color: var(--ac-muted, #64748b); }
      .atlas-desktop-tab:hover { background: var(--ac-nav-hover, #f1f5f9); color: var(--ac-ink, #0f172a); }
      .atlas-desktop-tab.active { background: var(--ac-bg, #f4f5f7); color: var(--ac-ink, #0f172a); border-color: var(--ac-line, #e8eaef); box-shadow: inset 0 -2px 0 var(--ac-primary, #0a0a0a); font-weight: 650; }
      .atlas-desktop-tab-label { flex: 1; min-width: 0; padding: 0 9px; height: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; background: transparent; color: inherit; border: 0; font: inherit; cursor: pointer; text-align: left; }
      .atlas-desktop-tab-close { display: inline-flex; align-items: center; justify-content: center; flex: 0 0 auto; width: 24px; height: 24px; margin-right: 4px; padding: 0; border: 0; border-radius: var(--atlas-radius, 4px); background: transparent; color: var(--ac-muted, #64748b); cursor: pointer; }
      .atlas-desktop-tab-close:hover { background: var(--ac-nav-hover, #f1f5f9); color: var(--ac-ink, #0f172a); }
      .atlas-desktop-tab-close svg { width: 13px; height: 13px; }
      .atlas-desktop-chrome-actions { display: flex; align-items: center; gap: 2px; flex: 0 0 auto; height: 100%; margin-left: 8px; padding-left: 8px; border-left: 1px solid var(--ac-line, #e8eaef); }
      .atlas-desktop-chrome-action { display: inline-flex; align-items: center; justify-content: center; gap: 6px; height: 28px; min-width: 28px; padding: 0 6px; border: 1px solid transparent; border-radius: var(--atlas-radius, 4px); background: transparent; color: var(--ac-muted, #64748b); cursor: pointer; font: 600 12px/1 var(--atlas-sans, "Mona Sans", "DM Sans", system-ui, sans-serif); white-space: nowrap; }
      .atlas-desktop-chrome-action svg { width: 15px; height: 15px; flex: 0 0 auto; }
      .atlas-desktop-chrome-action:hover, .atlas-desktop-chrome-action[aria-expanded="true"] { background: var(--ac-nav-hover, #f1f5f9); color: var(--ac-ink, #0f172a); }
      .atlas-desktop-tab-label:focus-visible, .atlas-desktop-tab-close:focus-visible, .atlas-desktop-chrome-action:focus-visible, .atlas-desktop-chrome-menu button:focus-visible { outline: 2px solid var(--ac-ring, rgba(37, 99, 235, .35)); outline-offset: -2px; }
      .atlas-desktop-avatar { display: inline-flex; align-items: center; justify-content: center; flex: 0 0 auto; width: 20px; height: 20px; border-radius: 999px; background: var(--ac-nav-hover, #f1f5f9); color: var(--ac-ink, #0f172a); font: 700 10px/1 var(--atlas-sans, "Mona Sans", "DM Sans", system-ui, sans-serif); letter-spacing: 0; }
      .atlas-desktop-avatar--lg { width: 30px; height: 30px; font-size: 11px; }
      .atlas-desktop-profile-label { max-width: 112px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
      .atlas-desktop-chrome-menu { position: fixed; top: calc(var(--atlas-desktop-chrome-height, 40px) + 4px); right: 10px; z-index: 2147483001; display: none; min-width: 224px; padding: 6px; border: 1px solid var(--ac-line, #e8eaef); border-radius: var(--atlas-radius-lg, 8px); background: var(--ac-paper, #ffffff); color: var(--ac-ink, #0f172a); box-shadow: var(--ac-shadow, 0 1px 2px rgba(15, 23, 42, .04)); font: 13px/1.35 var(--atlas-sans, "Mona Sans", "DM Sans", system-ui, sans-serif); }
      .atlas-desktop-chrome-menu.open { display: block; }
      .atlas-desktop-chrome-menu button { display: flex; align-items: center; gap: 8px; width: 100%; min-height: 32px; padding: 6px 8px; border: 0; border-radius: var(--atlas-radius, 4px); background: transparent; color: var(--ac-ink, #0f172a); text-align: left; cursor: pointer; font: 500 13px/1.35 var(--atlas-sans, "Mona Sans", "DM Sans", system-ui, sans-serif); }
      .atlas-desktop-chrome-menu button:hover { background: var(--ac-nav-hover, #f1f5f9); }
      .atlas-desktop-chrome-menu button svg { width: 15px; height: 15px; flex: 0 0 auto; color: var(--ac-muted, #64748b); }
      .atlas-desktop-chrome-divider { height: 1px; margin: 5px 4px; background: var(--ac-line, #e8eaef); }
      #atlas-desktop-profile-menu { right: 10px; }
      #atlas-desktop-profile-header { display: flex; align-items: center; gap: 9px; padding: 7px 8px 9px; margin-bottom: 4px; border-bottom: 1px solid var(--ac-line, #e8eaef); }
      #atlas-desktop-profile-identity { min-width: 0; }
      #atlas-desktop-profile-name { color: var(--ac-ink, #0f172a); font-weight: 650; overflow-wrap: anywhere; }
      #atlas-desktop-profile-role { margin-top: 1px; color: var(--ac-muted, #64748b); font-size: 11px; font-weight: 600; letter-spacing: .04em; text-transform: uppercase; }
      #atlas-desktop-settings { color: var(--ac-ink, #0f172a); background: var(--ac-paper, #ffffff); border: 1px solid var(--ac-line, #e8eaef); border-radius: var(--atlas-radius-lg, 8px); padding: 18px 20px; margin: 20px 0; font: 13px/1.5 var(--atlas-sans, "Mona Sans", "DM Sans", system-ui, sans-serif); box-shadow: var(--ac-shadow, 0 1px 2px rgba(15, 23, 42, .04)); }
      #atlas-desktop-settings h3 { margin: 0 0 4px; font-size: 16px; font-weight: 650; color: var(--ac-ink, #0f172a); }
      #atlas-desktop-settings .atlas-desktop-settings-row { display: flex; gap: 14px; align-items: center; justify-content: space-between; flex-wrap: wrap; padding: 10px 0; border-top: 1px solid var(--ac-line, #e8eaef); }
      #atlas-desktop-settings label.atlas-desktop-settings-toggle { display: flex; align-items: flex-start; gap: 9px; width: 100%; cursor: pointer; }
      #atlas-desktop-settings input[type="checkbox"] { margin-top: 3px; accent-color: var(--ac-primary, #0a0a0a); }
      #atlas-desktop-settings .atlas-desktop-settings-actions { display: flex; gap: 8px; flex-wrap: wrap; }
      #atlas-desktop-settings .atlas-desktop-settings-actions button { min-height: 32px; padding: 7px 12px; border: 1px solid var(--ac-line, #e8eaef); border-radius: 999px; background: var(--ac-paper, #ffffff); color: var(--ac-ink, #0f172a); cursor: pointer; font: 600 12px/1.2 var(--atlas-sans, "Mona Sans", "DM Sans", system-ui, sans-serif); }
      #atlas-desktop-settings .atlas-desktop-settings-actions button:hover { background: var(--ac-nav-hover, #f1f5f9); }
      #atlas-desktop-settings button:disabled { opacity: .5; cursor: default; }
      #atlas-desktop-settings .atlas-desktop-settings-status { min-height: 21px; margin: 4px 0 2px; color: var(--ac-muted, #64748b); }
    `;
    document.head.appendChild(style);
    bar = document.createElement("div");
    bar.id = "atlas-desktop-tabs";
    bar.setAttribute("role", "navigation");
    bar.setAttribute("aria-label", "Onglets du bureau");
    tabList = document.createElement("div");
    tabList.id = "atlas-desktop-tab-list";
    tabList.setAttribute("role", "tablist");
    tabList.setAttribute("aria-label", "Onglets ouverts");
    bar.appendChild(tabList);
    const actionList = document.createElement("div");
    actionList.className = "atlas-desktop-chrome-actions";
    actionList.setAttribute("role", "toolbar");
    actionList.setAttribute("aria-label", "Actions rapides du bureau");
    actionList.appendChild(button("", "Nouvel onglet", () => {
      tabs.push({ path: "/", title: tabRouteTitle("/") });
      active = tabs.length - 1;
      closeMenus();
      navigate("/");
      renderChrome();
    }, "atlas-desktop-chrome-action", "plus"));
    actionList.appendChild(button("", "Accueil", () => navigate("/"), "atlas-desktop-chrome-action", "home"));
    actionList.appendChild(button("", "Réglages", () => navigate("/settings"), "atlas-desktop-chrome-action", "settings"));
    actionList.appendChild(button("", "Recharger", () => location.reload(), "atlas-desktop-chrome-action", "refresh"));
    overflowTrigger = button("", "Actions rapides", (event) => {
      event.stopPropagation();
      const wasOpen = overflowMenu.classList.contains("open");
      closeMenus();
      if (!wasOpen) {
        overflowMenu.classList.add("open");
        overflowTrigger.setAttribute("aria-expanded", "true");
      }
    }, "atlas-desktop-chrome-action", "more");
    overflowTrigger.setAttribute("aria-haspopup", "menu");
    overflowTrigger.setAttribute("aria-expanded", "false");
    overflowTrigger.setAttribute("aria-controls", "atlas-desktop-overflow-menu");
    actionList.appendChild(overflowTrigger);
    profileTrigger = button("", "Compte et session", (event) => {
      event.stopPropagation();
      const wasOpen = profileMenu.classList.contains("open");
      closeMenus();
      if (!wasOpen) {
        profileMenu.classList.add("open");
        profileTrigger.setAttribute("aria-expanded", "true");
      }
    }, "atlas-desktop-chrome-action atlas-desktop-profile-trigger");
    profileTrigger.setAttribute("aria-haspopup", "menu");
    profileTrigger.setAttribute("aria-expanded", "false");
    profileTrigger.setAttribute("aria-controls", "atlas-desktop-profile-menu");
    const avatar = document.createElement("span");
    avatar.id = "atlas-desktop-profile-avatar";
    avatar.className = "atlas-desktop-avatar";
    avatar.setAttribute("aria-hidden", "true");
    const chip = document.createElement("span");
    chip.id = "atlas-desktop-profile-chip";
    chip.className = "atlas-desktop-profile-label";
    profileTrigger.append(avatar, chip);
    actionList.appendChild(profileTrigger);
    bar.appendChild(actionList);
    document.body.appendChild(bar);

    overflowMenu = document.createElement("div");
    overflowMenu.id = "atlas-desktop-overflow-menu";
    overflowMenu.className = "atlas-desktop-chrome-menu";
    overflowMenu.setAttribute("role", "menu");
    overflowMenu.setAttribute("aria-label", "Actions rapides");
    overflowMenu.appendChild(button("Nouvel onglet au tableau de bord", "Nouvel onglet", () => { tabs.push({ path: "/", title: "Tableau de bord" }); active = tabs.length - 1; closeMenus(); navigate("/"); renderChrome(); }, "atlas-desktop-menu-item", "plus"));
    overflowMenu.appendChild(button("Réinitialiser les onglets", "Réinitialiser les onglets", () => { tabs.splice(0, tabs.length, { path: route(), title: tabRouteTitle(route()) }); active = 0; closeMenus(); renderChrome(); }, "atlas-desktop-menu-item", "refresh"));
    overflowMenu.appendChild(button("Paramètres du bureau", "Paramètres du bureau", () => { closeMenus(); navigate("/settings"); }, "atlas-desktop-menu-item", "settings"));
    const overflowDivider = document.createElement("div");
    overflowDivider.className = "atlas-desktop-chrome-divider";
    overflowMenu.appendChild(overflowDivider);
    overflowMenu.appendChild(button("Recharger la fenêtre", "Recharger", () => location.reload(), "atlas-desktop-menu-item", "refresh"));
    overflowMenu.querySelectorAll("button").forEach((item) => item.setAttribute("role", "menuitem"));
    document.body.appendChild(overflowMenu);

    profileMenu = document.createElement("div");
    profileMenu.id = "atlas-desktop-profile-menu";
    profileMenu.className = "atlas-desktop-chrome-menu";
    profileMenu.setAttribute("role", "menu");
    profileMenu.setAttribute("aria-label", "Compte et session");
    const profileHeader = document.createElement("div");
    profileHeader.id = "atlas-desktop-profile-header";
    const menuAvatar = document.createElement("span");
    menuAvatar.id = "atlas-desktop-profile-avatar-menu";
    menuAvatar.className = "atlas-desktop-avatar atlas-desktop-avatar--lg";
    menuAvatar.setAttribute("aria-hidden", "true");
    const identity = document.createElement("div");
    identity.id = "atlas-desktop-profile-identity";
    const name = document.createElement("div");
    name.id = "atlas-desktop-profile-name";
    const role = document.createElement("div");
    role.id = "atlas-desktop-profile-role";
    identity.append(name, role);
    profileHeader.append(menuAvatar, identity);
    profileMenu.appendChild(profileHeader);
    profileMenu.appendChild(button("Ouvrir les réglages", "Ouvrir les réglages", () => { closeMenus(); navigate("/settings"); }, "atlas-desktop-menu-item", "settings"));
    const profileDivider = document.createElement("div");
    profileDivider.className = "atlas-desktop-chrome-divider";
    profileMenu.appendChild(profileDivider);
    profileMenu.appendChild(button("Fermer la session", "Fermer la session", () => {
      closeMenus();
      const menuButton = document.querySelector(".ac-topbar-user-btn");
      if (!menuButton) { location.assign("/login"); return; }
      menuButton.click();
      window.setTimeout(() => {
        const logout = document.querySelector(".ac-user-dropdown-logout");
        if (logout) logout.click();
        window.setTimeout(() => document.querySelector(".ac-confirm-ok")?.click(), 90);
      }, 90);
    }, "atlas-desktop-menu-item", "logout"));
    profileMenu.querySelectorAll("button").forEach((item) => item.setAttribute("role", "menuitem"));
    document.body.appendChild(profileMenu);
    document.addEventListener("click", closeMenus);
    document.addEventListener("keydown", (event) => { if (event.key === "Escape") closeMenus(); });
  }

  function settingsEl(tag, attrs, text) {
    const element = document.createElement(tag);
    for (const [key, value] of Object.entries(attrs || {})) element.setAttribute(key, value);
    if (text !== undefined) element.textContent = text;
    return element;
  }
  function buildSettingsPanel() {
    const panel = document.createElement("section");
    panel.id = "atlas-desktop-settings";
    panel.setAttribute("data-settings-anchor", "atlas-desktop-updates");
    panel.appendChild(settingsEl("h3", {}, "Atlas Desktop · mises à jour et démarrage"));
    const status = settingsEl("p", { class: "atlas-desktop-settings-status", role: "status" }, "Chargement de l’état local…");
    panel.appendChild(status);
    const actions = settingsEl("div", { class: "atlas-desktop-settings-actions" });
    const check = settingsEl("button", { type: "button", id: "atlas-desktop-check-update" }, "Vérifier les mises à jour");
    const install = settingsEl("button", { type: "button", id: "atlas-desktop-install-update" }, "Installer la mise à jour (silencieux)");
    const refresh = settingsEl("button", { type: "button", id: "atlas-desktop-refresh-settings" }, "Actualiser");
    actions.append(check, install, refresh);
    panel.appendChild(actions);
    const autoDownload = settingsEl("input", { type: "checkbox", id: "atlas-desktop-auto-download" });
    const autoDownloadRow = settingsEl("label", { class: "atlas-desktop-settings-toggle" });
    autoDownloadRow.append(autoDownload, settingsEl("span", {}, "Télécharger automatiquement les mises à jour disponibles en arrière-plan"));
    const autoSilent = settingsEl("input", { type: "checkbox", id: "atlas-desktop-auto-silent" });
    const autoSilentRow = settingsEl("label", { class: "atlas-desktop-settings-toggle" });
    autoSilentRow.append(autoSilent, settingsEl("span", {}, "Installer automatiquement les mises à jour en silence et redémarrer (mises à jour automatiques)"));
    const autostart = settingsEl("input", { type: "checkbox", id: "atlas-desktop-autostart" });
    const autostartRow = settingsEl("label", { class: "atlas-desktop-settings-toggle" });
    autostartRow.append(autostart, settingsEl("span", {}, "Démarrer Atlas Commerce à l’ouverture de session (démarrage automatique)"));
    for (const row of [autoDownloadRow, autoSilentRow, autostartRow]) {
      const wrap = settingsEl("div", { class: "atlas-desktop-settings-row" });
      wrap.appendChild(row);
      panel.appendChild(wrap);
    }
    const act = async (work) => {
      if (!window.atlasDesktop) return;
      try { applySettings(await work()); }
      catch (error) { status.textContent = "Action bureau indisponible : " + String(error?.message || error); }
    };
    const snapshot = (value) => {
      if (!value || typeof value !== "object") return null;
      return value;
    };
    const applySettings = (value) => {
      const state = snapshot(value);
      if (!state) return;
      const phases = { idle: "Prêt", checking: "Recherche en cours…", available: "Mise à jour disponible", downloading: "Téléchargement…", ready: "Téléchargée", installing: "Installation silencieuse…", up_to_date: "À jour", error: "Erreur" };
      let text = phases[state.phase] || state.phase;
      if (state.phase === "downloading" && state.progressTotal) text += " " + Math.min(100, Math.round(100 * state.progressReceived / state.progressTotal)) + "%";
      if (state.availableVersion && !state.downloadedVersion) text += " · v" + state.availableVersion;
      if (state.downloadedVersion) text += " · v" + state.downloadedVersion;
      if (state.message) text += " — " + state.message;
      status.textContent = text;
      autoDownload.checked = !!state.autoDownload;
      autoSilent.checked = !!state.autoSilent;
      autostart.checked = !!state.autostart;
      check.disabled = !state.canCheck;
      install.disabled = !state.canInstall;
      panel.dataset.version = state.currentVersion || "";
      panel.dataset.phase = state.phase || "";
      autostart.title = "État plateforme : " + (state.autostartState || "inconnu");
    };
    const refreshState = async () => {
      try { applySettings(await window.atlasDesktop.getDesktopSettings()); }
      catch (error) { status.textContent = String(error?.message || error); }
    };
    check.addEventListener("click", () => { void act(() => window.atlasDesktop.checkForUpdate()); });
    install.addEventListener("click", () => { void act(() => window.atlasDesktop.installUpdate()); });
    refresh.addEventListener("click", () => { void refreshState(); });
    autoDownload.addEventListener("change", () => { void act(() => window.atlasDesktop.setAutoDownload(autoDownload.checked)); });
    autoSilent.addEventListener("change", () => { void act(() => window.atlasDesktop.setAutoSilent(autoSilent.checked)); });
    autostart.addEventListener("change", () => { void act(() => window.atlasDesktop.setAutostart(autostart.checked)); });
    panel.__atlasRefresh = refreshState;
    return panel;
  }
  function ensureSettingsPanel() {
    if (onLoginRoute() || !location.pathname.startsWith("/settings")) {
      settingsPanel?.remove();
      return;
    }
    if (!settingsPanel) settingsPanel = buildSettingsPanel();
    const host = document.querySelector(".content") || document.querySelector("main") || document.getElementById("root") || document.body;
    if (host && settingsPanel.parentElement !== host) host.appendChild(settingsPanel);
    if (!settingsTimer) {
      settingsTimer = window.setInterval(() => {
        if (settingsPanel?.isConnected) void settingsPanel.__atlasRefresh?.();
      }, 900);
    }
    void settingsPanel.__atlasRefresh?.();
  }
  const scheduleChrome = () => {
    if (renderQueued) return;
    renderQueued = true;
    window.requestAnimationFrame(() => { renderQueued = false; renderChrome(); ensureSettingsPanel(); });
  };
  const boot = () => {
    buildChrome();
    syncRoute();
    new MutationObserver(scheduleChrome).observe(document.body, { childList: true, subtree: true });
    window.addEventListener("load", scheduleChrome);
  };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", boot);
  else boot();
})();
"##;

/// Appended only in `--smoke-test`: mounts the real bundle, checks that React
/// rendered into `#root`, and performs one live `get_capabilities` IPC round
/// trip. The title is the only signal read by Rust; no credential is involved.
const SMOKE_SCRIPT: &str = r#"
(() => {
  const fail = (stage, detail) => {
    document.title = "ATLAS_WEBVIEW_SMOKE_FAIL|" + stage + "|" + String(detail || "").slice(0, 400);
  };
  window.addEventListener("error", (event) => fail("window-error", event.message));
  window.addEventListener("unhandledrejection", (event) => fail("rejection", event.reason));
  setTimeout(() => fail("timeout", "probe did not finish"), 25000);
  window.addEventListener("load", () => {
    const deadline = Date.now() + 20000;
    const probe = async () => {
      const rendered = (document.getElementById("root")?.childElementCount ?? 0) > 0;
      if (!rendered && Date.now() < deadline) {
        setTimeout(probe, 250);
        return;
      }
      try {
        const response = await window.atlasDesktop.getCapabilities();
        if (response?.status === "ok" && response?.capabilities?.login && rendered) {
          document.title = "ATLAS_WEBVIEW_SMOKE_OK";
        } else {
          const root = document.getElementById("root");
          fail("capabilities", "root=" + rendered + "|url=" + location.href + "|title=" + document.title + "|html=" + (document.documentElement?.outerHTML.slice(0, 160) ?? "") + "|" + JSON.stringify(response));
        }
      } catch (error) {
        fail("fetch", error);
      }
    };
    setTimeout(probe, 250);
  });
})();
"#;

/// Appended only to the opt-in `--smoke-auth` harness. It drives the real
/// bundled login form, OTP form and logout menu through the frontend's
/// desktop adapter (never by calling the login/verify bridge directly). The
/// runtime values stay in the WebView only and the host uses an in-memory vault.
const SMOKE_AUTH_SCRIPT: &str = r##"
(() => {
  const fail = (stage, detail) => {
    document.title = "ATLAS_WEBVIEW_SMOKE_FAIL|" + stage + "|" + String(detail || "").slice(0, 400);
  };
  window.addEventListener("error", (event) => fail("window-error", event.message));
  window.addEventListener("unhandledrejection", (event) => fail("rejection", event.reason?.message || event.reason));
  setTimeout(() => fail("timeout", "real-frontend auth probe did not finish"), 65000);
  const config = window.__atlasSmokeAuth;
  const phase = (() => { try { return sessionStorage.getItem("atlas-smoke-phase") || "login"; } catch { return "login"; } })();
  const tokenWrites = [];
  try {
    const originalSetItem = Storage.prototype.setItem;
    Storage.prototype.setItem = function(key, value) {
      if (String(key) === "stock_auth_token") tokenWrites.push("stock_auth_token");
      return originalSetItem.call(this, key, value);
    };
    if (phase === "login") localStorage.setItem("atlas_welcome_completed", "true");
  } catch (error) { fail("setup", error?.message || error); }
  const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
  const waitFor = async (read, timeout, label) => {
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) {
      const value = read();
      if (value) return value;
      await sleep(100);
    }
    throw new Error("timeout_" + label);
  };
  const fill = (element, value) => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    if (!setter) throw new Error("input_value_setter_unavailable");
    setter.call(element, value);
    element.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const assertNoTokenStorage = () => {
    if (tokenWrites.length > 0) throw new Error("stock_auth_token_written");
    if (localStorage.getItem("stock_auth_token") !== null || sessionStorage.getItem("stock_auth_token") !== null) {
      throw new Error("stock_auth_token_present");
    }
    const text = JSON.stringify([Object.entries(localStorage), Object.entries(sessionStorage)]);
    if (text.includes(config.password) || text.includes(config.otp)) throw new Error("secret_in_web_storage");
    if (text.includes("desktop-session-managed-by-rust")) throw new Error("session_marker_in_web_storage");
  };
  const finishLogout = async () => {
    const usernameInput = await waitFor(() => document.querySelector("#username"), 20000, "login_form_after_logout");
    if (location.pathname !== "/login" || !usernameInput) throw new Error("logout_route_" + location.pathname);
    await sleep(300);
    const status = await window.atlasDesktop.getSessionStatus();
    if (status?.status !== "ok" || status?.session?.state !== "anonymous") throw new Error("bridge_session_not_anonymous_after_logout");
    if (localStorage.getItem("stock_auth_user") !== null || localStorage.getItem("stock_role") !== null) {
      throw new Error("ui_profile_state_not_cleared");
    }
    assertNoTokenStorage();
    sessionStorage.removeItem("atlas-smoke-phase");
    document.title = "ATLAS_WEBVIEW_SMOKE_OK";
  };
  const runLoginFlow = async () => {
    if (!config?.username || !config?.password || !config?.otp) throw new Error("missing_smoke_args");
    const usernameInput = await waitFor(() => document.querySelector("#username"), 20000, "username_input");
    const passwordInput = await waitFor(() => document.querySelector("#password"), 5000, "password_input");
    if (usernameInput.disabled || passwordInput.disabled) throw new Error("login_input_disabled");
    fill(usernameInput, config.username);
    fill(passwordInput, config.password);
    await sleep(150);
    const form = usernameInput.closest("form");
    const submit = form?.querySelector('button[type="submit"]');
    if (!submit || submit.disabled) throw new Error("login_submit_unavailable");
    submit.click();
    await sleep(150);
    const started = Date.now();
    const [caps, status] = await Promise.all([
      window.atlasDesktop.getCapabilities(),
      window.atlasDesktop.getSessionStatus(),
    ]);
    if (Date.now() - started > 1500) throw new Error("concurrent_calls_blocked");
    if (caps?.status !== "ok" || !(caps?.capabilities?.login && caps?.capabilities?.verify_otp && caps?.capabilities?.logout && caps?.capabilities?.session_status)) {
      throw new Error("capabilities_not_wired");
    }
    if (status?.status !== "ok" || status?.session?.state !== "anonymous") throw new Error("concurrent_status_invalid");
    const otpInput = await waitFor(() => document.querySelector('input[name="one-time-code"]'), 12000, "otp_input");
    fill(otpInput, config.otp);
    await sleep(150);
    const otpForm = otpInput.closest("form");
    const otpSubmit = otpForm?.querySelector('button[type="submit"]');
    if (!otpSubmit || otpSubmit.disabled) throw new Error("otp_submit_unavailable");
    otpSubmit.click();
    await waitFor(() => location.pathname !== "/login" && !location.pathname.startsWith("/welcome") && document.querySelector(".ac-topbar-user-btn"), 25000, "authenticated_shell");
    const authenticated = await window.atlasDesktop.getSessionStatus();
    if (authenticated?.status !== "ok" || authenticated?.session?.state !== "authenticated" || authenticated?.session?.username !== config.username) {
      throw new Error("session_not_authenticated_in_frontend");
    }
    if (Object.prototype.hasOwnProperty.call(authenticated, "token")) throw new Error("token_exposed_to_frontend");
    assertNoTokenStorage();
    const desktopTabs = document.querySelector("#atlas-desktop-tabs");
    if (!desktopTabs || desktopTabs.hidden || !desktopTabs.querySelector(".atlas-desktop-tab")) throw new Error("desktop_tab_strip_missing");
    const routeBeforeTabs = location.pathname + location.search;
    desktopTabs.querySelector('button[aria-label="Nouvel onglet"]')?.click();
    await waitFor(() => document.querySelectorAll(".atlas-desktop-tab").length === 2, 2500, "desktop_new_tab");
    document.querySelector(".atlas-desktop-tab:last-child .atlas-desktop-tab-close")?.click();
    await waitFor(() => document.querySelectorAll(".atlas-desktop-tab").length === 1, 2500, "desktop_close_tab");
    await waitFor(() => location.pathname + location.search === routeBeforeTabs, 4000, "desktop_tab_restore_route");
    const rootEl = document.documentElement;
    const previousTheme = rootEl.getAttribute("data-theme");
    const overflowMenuEl = document.querySelector("#atlas-desktop-overflow-menu");
    const chromeTransition = desktopTabs.style.getPropertyValue("transition");
    const chromeTransitionPriority = desktopTabs.style.getPropertyPriority("transition");
    const menuTransition = overflowMenuEl.style.getPropertyValue("transition");
    const menuTransitionPriority = overflowMenuEl.style.getPropertyPriority("transition");
    desktopTabs.style.setProperty("transition", "none", "important");
    overflowMenuEl.style.setProperty("transition", "none", "important");
    const rgbParts = (color) => {
      const parts = String(color).match(/[\d.]+/g);
      if (!parts || parts.length < 3) throw new Error("desktop_color_unparsable|" + color);
      return parts.slice(0, 3).map(Number);
    };
    const luminance = (color) => {
      const channels = rgbParts(color).map((value) => {
        const channel = value / 255;
        return channel <= 0.04045 ? channel / 12.92 : Math.pow((channel + 0.055) / 1.055, 2.4);
      });
      return 0.2126 * channels[0] + 0.7152 * channels[1] + 0.0722 * channels[2];
    };
    const contrast = (first, second) => {
      const a = luminance(first), b = luminance(second);
      return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    };
    for (const theme of ["light", "dark"]) {
      rootEl.setAttribute("data-theme", theme);
      await sleep(40);
      const probe = document.createElement("span");
      probe.setAttribute("aria-hidden", "true");
      probe.style.cssText = "position:fixed;left:-9999px;top:0;visibility:hidden;transition:none!important;background-color:var(--ac-paper);color:var(--ac-ink);border:1px solid var(--ac-line);";
      document.body.appendChild(probe);
      const probeStyle = getComputedStyle(probe);
      const expected = { paper: probeStyle.backgroundColor, ink: probeStyle.color, line: probeStyle.borderTopColor };
      probe.remove();
      const barStyle = getComputedStyle(desktopTabs);
      const menuStyle = getComputedStyle(overflowMenuEl);
      const detail = "|" + expected.paper + "|" + expected.ink + "|" + expected.line + "|" + barStyle.backgroundColor + "|" + barStyle.color + "|" + barStyle.borderBottomColor + "|" + menuStyle.backgroundColor + "|" + menuStyle.color + "|" + menuStyle.borderTopColor;
      if (barStyle.backgroundColor !== expected.paper || barStyle.color !== expected.ink || barStyle.borderBottomColor !== expected.line) throw new Error("desktop_chrome_tokens_" + theme + detail);
      if (menuStyle.backgroundColor !== expected.paper || menuStyle.color !== expected.ink || menuStyle.borderTopColor !== expected.line) throw new Error("desktop_menu_tokens_" + theme + detail);
      if ((barStyle.backdropFilter && barStyle.backdropFilter !== "none") || (menuStyle.backdropFilter && menuStyle.backdropFilter !== "none")) throw new Error("desktop_chrome_glass_" + theme);
      if (contrast(expected.ink, expected.paper) < 4.5) throw new Error("desktop_chrome_contrast_" + theme);
      if (theme === "light" && luminance(expected.paper) < 0.8) throw new Error("desktop_chrome_not_light");
      if (theme === "dark" && luminance(expected.paper) > 0.1) throw new Error("desktop_chrome_not_dark");
    }
    desktopTabs.style.setProperty("transition", chromeTransition, chromeTransitionPriority);
    overflowMenuEl.style.setProperty("transition", menuTransition, menuTransitionPriority);
    if (previousTheme === null) rootEl.removeAttribute("data-theme"); else rootEl.setAttribute("data-theme", previousTheme);
    const overflowButton = desktopTabs.querySelector('button[aria-label="Actions rapides"]');
    const profileButton = desktopTabs.querySelector('button[aria-label="Compte et session"]');
    overflowButton?.click();
    await waitFor(() => overflowButton?.getAttribute("aria-expanded") === "true" && getComputedStyle(document.querySelector("#atlas-desktop-overflow-menu")).display !== "none", 2500, "desktop_overflow_open");
    document.body.click();
    await waitFor(() => overflowButton?.getAttribute("aria-expanded") === "false", 2500, "desktop_overflow_close");
    profileButton?.click();
    await waitFor(() => profileButton?.getAttribute("aria-expanded") === "true" && getComputedStyle(document.querySelector("#atlas-desktop-profile-menu")).display !== "none", 2500, "desktop_profile_open");
    if (!document.querySelector("#atlas-desktop-profile-name")?.textContent?.trim()) throw new Error("desktop_profile_identity_missing");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await waitFor(() => profileButton?.getAttribute("aria-expanded") === "false", 2500, "desktop_profile_close");
    const initialDesktopSettings = await window.atlasDesktop.getDesktopSettings();
    if (!initialDesktopSettings || typeof initialDesktopSettings.currentVersion !== "string" || !initialDesktopSettings.phase) throw new Error("desktop_settings_state_missing");
    const autoDownloadOn = await window.atlasDesktop.setAutoDownload(true);
    if (!autoDownloadOn?.autoDownload) throw new Error("desktop_auto_download_toggle_failed");
    const autoSilentOn = await window.atlasDesktop.setAutoSilent(true);
    if (!autoSilentOn?.autoSilent || !autoSilentOn?.autoDownload) throw new Error("desktop_auto_silent_toggle_failed");
    const autoSilentOff = await window.atlasDesktop.setAutoSilent(false);
    if (autoSilentOff?.autoSilent) throw new Error("desktop_auto_silent_off_failed");
    const autoDownloadOff = await window.atlasDesktop.setAutoDownload(false);
    if (autoDownloadOff?.autoDownload) throw new Error("desktop_auto_download_off_failed");
    if (!window.atlasDesktop.getDesktopSettings || !window.atlasDesktop.checkForUpdate || !window.atlasDesktop.installUpdate) throw new Error("desktop_update_actions_missing");
    desktopTabs.querySelector('button[aria-label="Réglages"]')?.click();
    const desktopSettingsPanel = await waitFor(() => document.querySelector("#atlas-desktop-settings"), 8000, "desktop_settings_panel");
    await waitFor(() => !!desktopSettingsPanel.dataset.version, 6000, "desktop_settings_panel_ready");
    if (desktopSettingsPanel.dataset.version !== initialDesktopSettings.currentVersion) throw new Error("desktop_settings_panel_version_mismatch");
    if (!desktopSettingsPanel.querySelector("#atlas-desktop-auto-silent") || !desktopSettingsPanel.querySelector("#atlas-desktop-autostart")) throw new Error("desktop_settings_controls_missing");
    window.history.pushState(null, "", routeBeforeTabs);
    window.dispatchEvent(new PopStateEvent("popstate"));
    await waitFor(() => location.pathname + location.search === routeBeforeTabs, 8000, "desktop_leave_settings");
    const errorViaApi = await window.atlasDesktop.apiRequest({ path: "/api/proxy/error", method: "GET" });
    if (errorViaApi?.status !== 422 || errorViaApi?.body?.code !== "VALIDATION_TEST") throw new Error("api_error_status_not_forwarded");
    if (JSON.stringify(errorViaApi).includes("must-not-leak")) throw new Error("api_error_token_not_redacted");
    const errorViaFetch = await fetch("/api/proxy/error");
    const errorFetchBody = await errorViaFetch.json();
    if (errorViaFetch.status !== 422 || errorFetchBody?.code !== "VALIDATION_TEST") throw new Error("direct_error_status_not_forwarded");
    if (JSON.stringify(errorFetchBody).includes("must-not-leak")) throw new Error("direct_error_token_not_redacted");
    const binaryViaFetch = await fetch("/api/proxy/binary");
    const binaryBytes = Array.from(new Uint8Array(await binaryViaFetch.arrayBuffer()));
    if (binaryViaFetch.status !== 200 || binaryViaFetch.headers.get("content-type") !== "application/octet-stream" || JSON.stringify(binaryBytes) !== JSON.stringify([0, 1, 2, 127, 128, 255, 10, 13])) throw new Error("direct_binary_not_preserved");
    const binaryViaApi = await window.atlasDesktop.apiRequest({ path: "/api/proxy/binary", method: "GET" });
    if (binaryViaApi?.status !== 415 || binaryViaApi?.body?.code !== "desktop_binary_unsupported") throw new Error("api_binary_guard_missing");
    const streamViaApi = await window.atlasDesktop.apiRequest({ path: "/api/proxy/stream", method: "GET" });
    if (streamViaApi?.status !== 501 || streamViaApi?.body?.code !== "desktop_streaming_unsupported" || JSON.stringify(streamViaApi).includes("still-open")) throw new Error("api_stream_guard_missing");
    const streamViaFetch = await fetch("/api/proxy/stream");
    const streamFetchBody = await streamViaFetch.json();
    if (streamViaFetch.status !== 501 || streamFetchBody?.code !== "desktop_streaming_unsupported") throw new Error("direct_stream_guard_missing");
    const oversizedApi = await window.atlasDesktop.apiRequest({ path: "/api/proxy/oversized", method: "GET" });
    if (oversizedApi?.status !== 502 || oversizedApi?.body?.code !== "desktop_proxy_unavailable") throw new Error("api_oversized_response_not_rejected");
    const oversizedFetch = await fetch("/api/proxy/oversized");
    const oversizedFetchBody = await oversizedFetch.json();
    if (oversizedFetch.status !== 502 || oversizedFetchBody?.code !== "desktop_proxy_unavailable") throw new Error("direct_oversized_response_not_rejected");
    const hugeRequest = "x".repeat(33 * 1024 * 1024);
    let oversizedApiRejected = false;
    try { await window.atlasDesktop.apiRequest({ path: "/api/proxy/should-not-reach", method: "POST", headers: { "content-type": "text/plain" }, body: hugeRequest }); } catch { oversizedApiRejected = true; }
    if (!oversizedApiRejected) throw new Error("api_oversized_request_not_rejected");
    const oversizedDirect = await fetch("/api/proxy/should-not-reach", { method: "POST", headers: { "content-type": "text/plain" }, body: hugeRequest });
    if (oversizedDirect.status !== 413) throw new Error("direct_oversized_request_status_" + oversizedDirect.status);
    const connectivityEvents = [];
    window.addEventListener("offline", () => connectivityEvents.push("offline"));
    window.addEventListener("online", () => connectivityEvents.push("online"));
    const offlineApi = await window.atlasDesktop.apiRequest({ path: "/api/proxy/offline", method: "GET" });
    if (offlineApi?.status !== 502 || offlineApi?.body?.code !== "desktop_proxy_unavailable") throw new Error("offline_api_error_missing");
    if (navigator.onLine !== false || !connectivityEvents.includes("offline")) throw new Error("offline_signal_missing_for_api_request");
    await waitFor(() => document.querySelector(".atlas-offline"), 4000, "offline_indicator");
    const offlineSession = await window.atlasDesktop.getSessionStatus();
    if (offlineSession?.status !== "ok" || offlineSession?.session?.state !== "authenticated") throw new Error("vault_session_lost_offline");
    const onlineAgain = await window.atlasDesktop.apiRequest({ path: "/api/auth/me", method: "GET" });
    if (onlineAgain?.status !== 200 || navigator.onLine !== true || connectivityEvents[connectivityEvents.length - 1] !== "online") throw new Error("online_recovery_missing_for_api_request");
    await waitFor(() => !document.querySelector(".atlas-offline"), 4000, "offline_indicator_clear");
    await fetch("/api/proxy/offline").catch(() => {});
    if (navigator.onLine !== false || connectivityEvents[connectivityEvents.length - 1] !== "offline") throw new Error("offline_signal_missing_for_direct_fetch");
    const onlineDirect = await fetch("/api/auth/device-status", { method: "POST", headers: { "content-type": "application/json" }, body: "{}" });
    if (onlineDirect.status !== 200 || navigator.onLine !== true || connectivityEvents[connectivityEvents.length - 1] !== "online") throw new Error("online_recovery_missing_for_direct_fetch");
    sessionStorage.setItem("atlas-smoke-phase", "logout-expected");
    const userButton = await waitFor(() => document.querySelector(".ac-topbar-user-btn"), 10000, "user_menu_button");
    userButton.click();
    const logoutItem = await waitFor(() => document.querySelector(".ac-user-dropdown-logout"), 5000, "logout_menu_item");
    logoutItem.click();
    const confirm = await waitFor(() => document.querySelector(".ac-confirm-ok"), 5000, "logout_confirm");
    confirm.click();
  };
  window.addEventListener("load", () => {
    void (async () => {
      try {
        if (!config?.username || !config?.password || !config?.otp) throw new Error("missing_smoke_args");
        if (phase === "logout-expected") await finishLogout();
        else await runLoginFlow();
      } catch (error) {
        fail("auth", error?.message || error);
      }
    })();
  });
})();
"##;

/// Build the runtime-only credentials for the opt-in authenticated smoke
/// probe. Values stay in the WebView initialization script and are never
/// logged by the host.
#[must_use]
pub fn smoke_auth_script(username: &str, password: &str, otp: &str) -> String {
    let config = serde_json::json!({
        "username": username,
        "password": password,
        "otp": otp,
    });
    format!("window.__atlasSmokeAuth = {config};\n{SMOKE_AUTH_SCRIPT}")
}

fn response(
    status: StatusCode,
    content_type: &'static str,
    body: Vec<u8>,
    csp: Option<&str>,
) -> HttpResponse<Cow<'static, [u8]>> {
    let mut builder = HttpResponse::builder()
        .status(status)
        .header(CONTENT_TYPE, content_type)
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer");
    if let Some(policy) = csp {
        builder = builder.header("Content-Security-Policy", policy);
    }
    match builder.body(Cow::Owned(body)) {
        Ok(response) => response,
        Err(_) => {
            let mut fallback = HttpResponse::new(Cow::Borrowed(&b"response unavailable"[..]));
            *fallback.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            fallback
        }
    }
}

fn plain_error(status: StatusCode, message: &'static str) -> HttpResponse<Cow<'static, [u8]>> {
    response(
        status,
        "text/plain; charset=utf-8",
        message.as_bytes().to_vec(),
        None,
    )
}

fn json_error(status: StatusCode, body: &'static [u8]) -> HttpResponse<Cow<'static, [u8]>> {
    response(
        status,
        "application/json; charset=utf-8",
        body.to_vec(),
        None,
    )
}

fn asset_response(
    bundle: &WebBundle,
    path: &str,
    server_url: &str,
) -> HttpResponse<Cow<'static, [u8]>> {
    // The local desktop origin is already offline-capable. Leaving the web
    // PWA service worker active can intercept later navigations with its
    // cached "Offline" fallback on custom-scheme origins, so it is disabled.
    if path == "/sw.js" || path == "/service-worker.js" {
        return plain_error(StatusCode::NOT_FOUND, "Not found");
    }
    match bundle.get(path) {
        Ok(Some(asset)) if asset.is_html => {
            match bundle.content_security_policy(Some(server_url)) {
                Ok(csp) => response(StatusCode::OK, asset.content_type, asset.bytes, Some(&csp)),
                Err(_) => plain_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Content policy unavailable",
                ),
            }
        }
        Ok(Some(asset)) => response(StatusCode::OK, asset.content_type, asset.bytes, None),
        Ok(None) => plain_error(StatusCode::NOT_FOUND, "Not found"),
        Err(WebBundleError::UnsafePath) => plain_error(StatusCode::FORBIDDEN, "Forbidden"),
        Err(WebBundleError::TooLarge) => {
            plain_error(StatusCode::PAYLOAD_TOO_LARGE, "Asset too large")
        }
        Err(_) => plain_error(StatusCode::INTERNAL_SERVER_ERROR, "Asset unavailable"),
    }
}

/// Upper bound enforced by the worker for every IPC request.
pub const IPC_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const DESKTOP_SETTINGS_PATH: &str = "/__atlas/settings";

fn encode_response(response: Response) -> HttpResponse<Cow<'static, [u8]>> {
    match response.to_json() {
        Ok(json) => response_json(json),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            br#"{"error":"response_unavailable"}"#,
        ),
    }
}

fn response_json(body: Vec<u8>) -> HttpResponse<Cow<'static, [u8]>> {
    response(
        StatusCode::OK,
        "application/json; charset=utf-8",
        body,
        None,
    )
}

fn is_json_media_type(value: &str) -> bool {
    let media_type = value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    media_type.ends_with("/json") || media_type.ends_with("+json")
}

fn api_proxy_http_response(reply: ApiProxyReply) -> HttpResponse<Cow<'static, [u8]>> {
    let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut builder = HttpResponse::builder()
        .status(status)
        .header("X-Content-Type-Options", "nosniff");
    for (name, value) in reply.headers {
        builder = builder.header(name, value);
    }
    builder.body(Cow::Owned(reply.body)).unwrap_or_else(|_| {
        plain_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "API response unavailable",
        )
    })
}

fn api_proxy_json_response(reply: ApiProxyReply) -> HttpResponse<Cow<'static, [u8]>> {
    let content_type = reply.headers.get("content-type").map(String::as_str);
    let media_type = content_type
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let is_json = content_type.is_some_and(is_json_media_type);
    let is_text = content_type.is_none()
        || media_type.starts_with("text/")
        || media_type.ends_with("+xml")
        || matches!(
            media_type.as_str(),
            "application/xml" | "application/javascript" | "application/x-www-form-urlencoded"
        );
    let body = if reply.body.is_empty() {
        // Empty responses keep their real status (204/304/etc.) regardless of
        // the declared media type; there are no binary bytes to lose.
        serde_json::Value::String(String::new())
    } else if is_json {
        serde_json::from_slice::<serde_json::Value>(&reply.body).unwrap_or(serde_json::Value::Null)
    } else if is_text {
        let Ok(text) = std::str::from_utf8(&reply.body) else {
            return api_proxy_binary_unsupported();
        };
        serde_json::Value::String(text.to_owned())
    } else {
        // `DesktopApiResponse.body` is a JSON value. Do not silently turn
        // arbitrary binary bytes into lossy UTF-8: the direct `/api/*` route
        // forwards raw bytes exactly, while the JSON wrapper rejects them.
        return api_proxy_binary_unsupported();
    };
    let envelope = serde_json::json!({
        "status": reply.status,
        "headers": reply.headers,
        "body": body,
    });
    match serde_json::to_vec(&envelope) {
        Ok(bytes) => response_json(bytes),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            br#"{"error":"response_unavailable"}"#,
        ),
    }
}

fn api_proxy_binary_unsupported() -> HttpResponse<Cow<'static, [u8]>> {
    let error = serde_json::json!({
        "status": 415_u16,
        "headers": { "content-type": "application/json; charset=utf-8" },
        "body": {
            "success": false,
            "code": "desktop_binary_unsupported",
            "error": "Utilisez le fetch direct pour les réponses binaires."
        }
    });
    match serde_json::to_vec(&error) {
        Ok(bytes) => response_json(bytes),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            br#"{"error":"response_unavailable"}"#,
        ),
    }
}

/// Run the local WebView shell until its window is closed.
///
/// # Errors
/// The bundle cannot be opened, the bridge cannot construct its client, or the
/// platform WebView cannot be created.
pub fn run(
    dist: &Path,
    server_url: &str,
    fingerprint: &str,
    smoke_test: bool,
) -> Result<(), String> {
    let bridge = Arc::new(DesktopBridge::new(server_url, fingerprint).map_err(str::to_owned)?);
    run_with_bridge(dist, server_url, bridge, smoke_test, None)
}

/// Run the shell with a caller-provided bridge and optional extra smoke
/// script. Production callers use [`run`] (OS vault); the authenticated smoke
/// test supplies an in-memory vault and a script that exercises the bridge.
///
/// # Errors
/// The bundle cannot be opened, the WebView cannot be created, or a smoke
/// probe reports failure.
pub fn run_with_bridge(
    dist: &Path,
    server_url: &str,
    bridge: Arc<DesktopBridge>,
    smoke_test: bool,
    extra_smoke_script: Option<&str>,
) -> Result<(), String> {
    let bundle = Arc::new(WebBundle::open(dist).map_err(|error| error.to_string())?);
    let bootstrap = serde_json::to_string(&bridge.session_projection())
        .unwrap_or_else(|_| r#"{"state":"anonymous"}"#.to_owned());
    let ipc = IpcDispatcher::spawn(Arc::clone(&bridge), IPC_REQUEST_TIMEOUT);
    let api_proxy = ApiProxyDispatcher::spawn(bridge, IPC_REQUEST_TIMEOUT);
    let exit_requested = Arc::new(AtomicBool::new(false));
    let settings_path = if smoke_test {
        let path = std::env::temp_dir().join(format!(
            "atlas-webview-smoke-settings-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        path
    } else {
        atlas_core::AppPaths::discover().settings_file()
    };
    let mut event_loop: EventLoop<()> = EventLoop::new();
    let loop_proxy = event_loop.create_proxy();
    let wake_proxy = loop_proxy.clone();
    let desktop_settings = Arc::new(DesktopSettings::new(
        settings_path,
        Arc::clone(&exit_requested),
        !smoke_test,
        Some(Arc::new(move || {
            let _ = wake_proxy.send_event(());
        })),
    ));
    let settings_handler = Arc::clone(&desktop_settings);
    let window = WindowBuilder::new()
        .with_title("Atlas Commerce")
        .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 800.0))
        .build(&event_loop)
        .map_err(|error| format!("window unavailable: {error}"))?;

    let asset_bundle = Arc::clone(&bundle);
    let csp_server_url = server_url.to_owned();
    let base_script = format!(
        "window.__atlasDesktopSession = {bootstrap};\n{BRIDGE_INIT_SCRIPT}\n{DESKTOP_CHROME_SCRIPT}"
    );
    let script = match (smoke_test, extra_smoke_script) {
        (_, Some(extra)) => format!("{base_script}\n{extra}"),
        (true, None) => format!("{base_script}\n{SMOKE_SCRIPT}"),
        (false, None) => base_script,
    };
    let smoke_ok = Arc::new(AtomicBool::new(false));
    let smoke_failed = Arc::new(AtomicBool::new(false));
    let title_ok = Arc::clone(&smoke_ok);
    let title_failed = Arc::clone(&smoke_failed);
    let mut context = WebContext::new(smoke_test.then(|| {
        let profile = std::env::temp_dir().join(format!(
            "atlas-webview-smoke-profile-{}",
            std::process::id()
        ));
        // Smoke profiles are disposable and a previous crashed run with the
        // same PID must not leak a phase marker or session into this run.
        let _ = std::fs::remove_dir_all(&profile);
        profile
    }));
    let mut builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_initialization_script(script)
        .with_asynchronous_custom_protocol("atlas".into(), move |_id, request, responder| {
            if smoke_test {
                if let Ok(mut log) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(std::env::temp_dir().join("atlas-smoke-requests.log"))
                {
                    use std::io::Write;
                    let _ = writeln!(log, "{} {}", request.method(), request.uri());
                }
                eprintln!(
                    "webview smoke request: {} {}",
                    request.method(),
                    request.uri().path()
                );
            }
            if request.uri().path() == IPC_PATH {
                if *request.method() != Method::POST {
                    responder.respond(json_error(
                        StatusCode::METHOD_NOT_ALLOWED,
                        br#"{"error":"method_not_allowed"}"#,
                    ));
                    return;
                }
                let request = match parse_request(request.body()) {
                    Ok(request) => request,
                    Err(_) => {
                        responder.respond(json_error(
                            StatusCode::BAD_REQUEST,
                            br#"{"error":"invalid_request"}"#,
                        ));
                        return;
                    }
                };
                // Enqueue and return to the WebView event loop immediately.
                ipc.dispatch(request, move |response| {
                    responder.respond(encode_response(response));
                });
                return;
            }
            if request.uri().path() == API_PROXY_PATH {
                if *request.method() != Method::POST {
                    responder.respond(json_error(
                        StatusCode::METHOD_NOT_ALLOWED,
                        br#"{"error":"method_not_allowed"}"#,
                    ));
                    return;
                }
                if request.body().len()
                    > atlas_api::proxy::MAX_PROXY_REQUEST_BYTES + 2 * 1024 * 1024
                {
                    responder.respond(json_error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        br#"{"error":"request_too_large"}"#,
                    ));
                    return;
                }
                let parsed = match serde_json::from_slice::<ApiProxyRequest>(request.body()) {
                    Ok(parsed) => parsed,
                    Err(_) => {
                        responder.respond(json_error(
                            StatusCode::BAD_REQUEST,
                            br#"{"error":"invalid_api_request"}"#,
                        ));
                        return;
                    }
                };
                let call = parsed.into_call();
                if call
                    .body
                    .as_ref()
                    .is_some_and(|body| body.len() > atlas_api::proxy::MAX_PROXY_REQUEST_BYTES)
                {
                    responder.respond(json_error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        br#"{"error":"request_too_large"}"#,
                    ));
                    return;
                }
                api_proxy.dispatch(call, move |reply| {
                    responder.respond(api_proxy_json_response(reply));
                });
                return;
            }
            if request.uri().path() == DESKTOP_SETTINGS_PATH {
                if *request.method() != Method::POST {
                    responder.respond(json_error(
                        StatusCode::METHOD_NOT_ALLOWED,
                        br#"{"error":"method_not_allowed"}"#,
                    ));
                    return;
                }
                let command = match serde_json::from_slice::<DesktopSettingsCommand>(request.body())
                {
                    Ok(command) => command,
                    Err(_) => {
                        responder.respond(json_error(
                            StatusCode::BAD_REQUEST,
                            br#"{"error":"invalid_settings_command"}"#,
                        ));
                        return;
                    }
                };
                let reply = settings_handler.execute(command);
                let bytes = match serde_json::to_vec(&reply) {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        responder.respond(json_error(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            br#"{"error":"settings_reply_unavailable"}"#,
                        ));
                        return;
                    }
                };
                responder.respond(response_json(bytes));
                return;
            }
            if request.uri().path().starts_with("/api/") {
                if request.body().len() > atlas_api::proxy::MAX_PROXY_REQUEST_BYTES {
                    responder.respond(json_error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        br#"{"error":"request_too_large"}"#,
                    ));
                    return;
                }
                let path = request.uri().path_and_query().map_or_else(
                    || request.uri().path().to_owned(),
                    |value| value.as_str().to_owned(),
                );
                let method = request.method().as_str().to_owned();
                let headers = request
                    .headers()
                    .iter()
                    .filter_map(|(name, value)| {
                        value
                            .to_str()
                            .ok()
                            .map(|value| (name.as_str().to_owned(), value.to_owned()))
                    })
                    .collect();
                let body = if request.body().is_empty() {
                    None
                } else {
                    Some(request.body().to_vec())
                };
                api_proxy.dispatch(
                    ApiProxyCall {
                        path,
                        method,
                        headers,
                        body,
                    },
                    move |reply| {
                        responder.respond(api_proxy_http_response(reply));
                    },
                );
                return;
            }
            if *request.method() != Method::GET && *request.method() != Method::HEAD {
                responder.respond(plain_error(
                    StatusCode::METHOD_NOT_ALLOWED,
                    "Method not allowed",
                ));
                return;
            }
            let path = request.uri().path().to_owned();
            responder.respond(asset_response(&asset_bundle, &path, &csp_server_url));
        })
        .with_url(if smoke_test && extra_smoke_script.is_some() {
            "atlas://localhost/login"
        } else {
            "atlas://localhost/"
        });
    #[cfg(target_os = "windows")]
    {
        use wry::WebViewBuilderExtWindows;
        builder = builder.with_https_scheme(true);
    }
    if smoke_test {
        builder = builder.with_on_page_load_handler(move |event, url| {
            let stage = match event {
                wry::PageLoadEvent::Started => "started",
                wry::PageLoadEvent::Finished => "finished",
            };
            eprintln!("webview smoke page load: {stage} {url}");
        });
        builder = builder.with_document_title_changed_handler(move |title| {
            if title == "ATLAS_WEBVIEW_SMOKE_OK" {
                title_ok.store(true, Ordering::SeqCst);
            } else if title.starts_with("ATLAS_WEBVIEW_SMOKE_FAIL") {
                eprintln!("webview smoke title: {title}");
                title_failed.store(true, Ordering::SeqCst);
            }
            if title.starts_with("ATLAS_WEBVIEW_SMOKE_") {
                let _ = loop_proxy.send_event(());
            }
        });
    }
    let _webview = builder
        .build(&window)
        .map_err(|error| format!("webview unavailable: {error}"))?;

    let smoke_ok_for_loop = Arc::clone(&smoke_ok);
    let exit_requested_for_loop = Arc::clone(&exit_requested);
    event_loop.run_return(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if exit_requested_for_loop.load(Ordering::SeqCst) {
            *control_flow = ControlFlow::Exit;
            return;
        }
        if smoke_test
            && (smoke_ok_for_loop.load(Ordering::SeqCst) || smoke_failed.load(Ordering::SeqCst))
        {
            *control_flow = ControlFlow::Exit;
            return;
        }
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });
    if smoke_test && !smoke_ok.load(Ordering::SeqCst) {
        return Err("webview smoke test did not complete with a local bundle and IPC reply".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_script_is_typed_and_never_embeds_a_token() {
        assert!(BRIDGE_INIT_SCRIPT.contains("window.atlasDesktop"));
        assert!(BRIDGE_INIT_SCRIPT.contains("getSessionStatus"));
        assert!(BRIDGE_INIT_SCRIPT.contains("verifyOtp"));
        assert!(!BRIDGE_INIT_SCRIPT.contains("token"));
        assert!(BRIDGE_INIT_SCRIPT.contains("/__atlas/ipc"));
        assert!(!BRIDGE_INIT_SCRIPT.contains("localStorage"));
        assert!(!BRIDGE_INIT_SCRIPT.contains("sessionStorage"));
        assert!(!BRIDGE_INIT_SCRIPT.contains("indexedDB"));
        assert!(!BRIDGE_INIT_SCRIPT.contains("console."));
    }

    #[test]
    fn desktop_chrome_exposes_tabs_and_settings_without_writing_storage() {
        assert!(DESKTOP_CHROME_SCRIPT.contains("atlas-desktop-tabs"));
        assert!(DESKTOP_CHROME_SCRIPT.contains("atlas-desktop-settings"));
        assert!(DESKTOP_CHROME_SCRIPT.contains("checkForUpdate"));
        assert!(DESKTOP_CHROME_SCRIPT.contains("setAutostart"));
        assert!(DESKTOP_CHROME_SCRIPT.contains("Démarrer Atlas Commerce"));
        assert!(DESKTOP_CHROME_SCRIPT.contains("var(--ac-paper"));
        assert!(DESKTOP_CHROME_SCRIPT.contains("var(--ac-ink"));
        assert!(DESKTOP_CHROME_SCRIPT.contains("var(--ac-line"));
        assert!(DESKTOP_CHROME_SCRIPT.contains("var(--atlas-sans"));
        assert!(DESKTOP_CHROME_SCRIPT.contains("var(--atlas-radius"));
        assert!(!DESKTOP_CHROME_SCRIPT.contains("backdrop-filter"));
        assert!(!DESKTOP_CHROME_SCRIPT.contains("#18181b"));
        assert!(!DESKTOP_CHROME_SCRIPT.contains("setItem"));
        assert!(!DESKTOP_CHROME_SCRIPT.contains("stock_auth_token"));
    }

    #[test]
    fn html_responses_carry_the_computed_csp_header_and_nosniff() {
        let typed = response(
            StatusCode::OK,
            "text/html; charset=utf-8",
            b"<html></html>".to_vec(),
            Some("default-src 'self'; script-src 'self' 'sha256-AAAA'"),
        );
        assert_eq!(
            typed
                .headers()
                .get("Content-Security-Policy")
                .unwrap()
                .to_str()
                .unwrap(),
            "default-src 'self'; script-src 'self' 'sha256-AAAA'"
        );
        assert_eq!(
            typed
                .headers()
                .get("X-Content-Type-Options")
                .unwrap()
                .to_str()
                .unwrap(),
            "nosniff"
        );
        let asset = response(
            StatusCode::OK,
            "text/javascript; charset=utf-8",
            b"export {}".to_vec(),
            None,
        );
        assert!(asset.headers().get("Content-Security-Policy").is_none());
    }

    #[test]
    fn api_proxy_helpers_forward_errors_and_guard_binary_json_wrapper() {
        use std::collections::BTreeMap;

        let headers = BTreeMap::from([("content-type".to_owned(), "application/json".to_owned())]);
        let wrapped = api_proxy_json_response(ApiProxyReply {
            status: 409,
            headers: headers.clone(),
            body: br#"{"success":false,"code":"STALE_REVISION"}"#.to_vec(),
        });
        assert_eq!(wrapped.status(), StatusCode::OK);
        let value: serde_json::Value = serde_json::from_slice(wrapped.body()).unwrap();
        assert_eq!(value["status"], 409);
        assert_eq!(value["body"]["code"], "STALE_REVISION");

        let binary_bytes = vec![0_u8, 1, 2, 0x80, 0xff, 0];
        let direct = api_proxy_http_response(ApiProxyReply {
            status: 418,
            headers: BTreeMap::from([(
                "content-type".to_owned(),
                "application/octet-stream".to_owned(),
            )]),
            body: binary_bytes.clone(),
        });
        assert_eq!(direct.status(), StatusCode::IM_A_TEAPOT);
        assert_eq!(
            direct.headers().get("content-type").unwrap(),
            "application/octet-stream"
        );
        assert_eq!(direct.body().as_ref(), binary_bytes.as_slice());

        let guarded = api_proxy_json_response(ApiProxyReply {
            status: 200,
            headers: BTreeMap::from([(
                "content-type".to_owned(),
                "application/octet-stream".to_owned(),
            )]),
            body: binary_bytes,
        });
        let value: serde_json::Value = serde_json::from_slice(guarded.body()).unwrap();
        assert_eq!(value["status"], 415);
        assert_eq!(value["body"]["code"], "desktop_binary_unsupported");
        assert_eq!(
            value["headers"]["content-type"],
            "application/json; charset=utf-8"
        );

        let empty = api_proxy_json_response(ApiProxyReply {
            status: 204,
            headers: BTreeMap::from([(
                "content-type".to_owned(),
                "application/octet-stream".to_owned(),
            )]),
            body: Vec::new(),
        });
        let value: serde_json::Value = serde_json::from_slice(empty.body()).unwrap();
        assert_eq!(value["status"], 204);
        assert_eq!(value["body"], "");

        let text = api_proxy_json_response(ApiProxyReply {
            status: 200,
            headers: BTreeMap::from([("content-type".to_owned(), "text/plain".to_owned())]),
            body: b"plain text".to_vec(),
        });
        let value: serde_json::Value = serde_json::from_slice(text.body()).unwrap();
        assert_eq!(value["body"], "plain text");
    }
}

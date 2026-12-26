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
#[cfg(target_os = "windows")]
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "windows")]
use std::sync::mpsc;
use std::time::Duration;

use crate::bridge::{
    ApiProxyCall, ApiProxyDispatcher, ApiProxyReply, ApiProxyRequest, DesktopBridge, IpcDispatcher,
};
use crate::desktop_settings::{DesktopSettings, DesktopSettingsCommand};
#[cfg(target_os = "windows")]
use crate::native_shell::{
    NativeShell, NotificationTone, SIDEBAR_WIDTH_LOGICAL, ShellAction, ShellEvent, ShellMenuResult,
    ShellModel, ShellNotification, ShellNotifications, ShellStatus, ShellTheme,
    TOOLBAR_HEIGHT_LOGICAL,
};
#[cfg(target_os = "windows")]
use atlas_api::models::{Alert, NavBadges};
use atlas_core::desktop_ipc_contract::{Response, SessionState, parse_request};
use atlas_core::web_dist::{API_PROXY_PATH, IPC_PATH, WebBundle, WebBundleError};
#[cfg(target_os = "windows")]
use atlas_ui::tray::{TrayCommand, TrayHandle};
use tao::event::{Event, WindowEvent};
#[cfg(target_os = "windows")]
use tao::event_loop::EventLoopProxy;
use tao::event_loop::{ControlFlow, EventLoop};
use tao::platform::run_return::EventLoopExtRunReturn;
#[cfg(target_os = "windows")]
use tao::platform::windows::WindowExtWindows;
use tao::window::WindowBuilder;
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::HANDLE;
#[cfg(target_os = "windows")]
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
#[cfg(target_os = "windows")]
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
#[cfg(target_os = "windows")]
use windows::Win32::System::Ole::CF_UNICODETEXT;
#[cfg(target_os = "windows")]
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
#[cfg(target_os = "windows")]
use wry::Rect;
#[cfg(target_os = "windows")]
use wry::WebViewBuilderExtWindows;
#[cfg(target_os = "windows")]
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::http::{Method, Response as HttpResponse, StatusCode, header::CONTENT_TYPE};
#[cfg(target_os = "windows")]
use wry::{MemoryUsageLevel, Theme, WebViewExtWindows};
use wry::{WebContext, WebViewBuilder};

/// Preload API injected into the local document. Passwords are passed through
/// the local custom-scheme request only; responses never carry a token.
#[cfg(target_os = "windows")]
const GPU_BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,BackForwardCache,SpareRendererForSitePerProcess --enable-gpu --ignore-gpu-blocklist --enable-gpu-rasterization --enable-accelerated-2d-canvas --disable-background-networking --disable-component-update --disable-default-apps --disable-sync --disable-translate --disable-extensions --disable-domain-reliability --disable-client-side-phishing-detection --disable-gpu-shader-disk-cache --disable-breakpad --media-cache-size=33554432 --metrics-recording-only --no-first-run --renderer-process-limit=1 --js-flags=--max-old-space-size=256";

#[cfg(target_os = "windows")]
fn browser_args(cache_limit_mb: u32) -> String {
    format!(
        "{GPU_BROWSER_ARGS} --disk-cache-size={}",
        u64::from(cache_limit_mb.clamp(16, 2048)) * 1024 * 1024
    )
}

#[cfg(target_os = "windows")]
fn enforce_per_monitor_v2_dpi_awareness() {
    // Must run before tao creates any HWND or WebView2 controller. Tao also
    // requests V2 during EventLoop::new; doing it explicitly here keeps the
    // process contract independent of tao's internal first-call order.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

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
    setCloseToTray: (enabled) => settingsCommand("set_close_to_tray", { enabled: !!enabled }),
    setOfflineMode: (enabled) => settingsCommand("set_offline_mode", { enabled: !!enabled }),
    setCacheLimitMb: (limitMb) => settingsCommand("set_cache_limit_mb", { limit_mb: Number(limitMb) }),
    setStorageLimitMb: (limitMb) => settingsCommand("set_storage_limit_mb", { limit_mb: Number(limitMb) }),
  });
})();
"#;

/// Non-secret route/theme/profile reporter for the native Rust chrome. It never
/// creates DOM and never reads or writes a session credential.
const SHELL_STATE_SCRIPT: &str = include_str!("shell_state.js");
const AVATAR_SCRIPT: &str = include_str!("avatar_bridge.js");
const SIDEBAR_SCRIPT: &str = include_str!("native_sidebar.js");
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
    if (usernameInput.disabled) throw new Error("login_input_disabled");
    fill(usernameInput, config.username);
    let passwordInput = document.querySelector("#password");
    if (!passwordInput) {
      await sleep(150);
      const confirm = usernameInput.closest("form")?.querySelector('button[type="submit"]');
      if (!confirm || confirm.disabled) throw new Error("login_confirm_unavailable");
      confirm.click();
      passwordInput = await waitFor(() => document.querySelector("#password"), 20000, "password_input");
    }
    if (passwordInput.disabled) throw new Error("login_input_disabled");
    fill(passwordInput, config.password);
    await sleep(150);
    const form = passwordInput.closest("form");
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
    if (document.querySelector("#atlas-desktop-tabs, #atlas-desktop-settings, .atlas-desktop-chrome-menu")) throw new Error("js_chrome_still_injected");
    await waitFor(() => {
      const dock = document.querySelector(".ac-desktop-dock");
      const root = document.documentElement;
      return dock
        && window.__atlasDesktopHost?.nativeShell === true
        && root.classList.contains("atlas-native-shell")
        && root.getAttribute("data-atlas-native-shell") === "true"
        && getComputedStyle(dock).display === "none";
    }, 5000, "web_floating_topbar_hidden_under_native_shell");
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
    const routeBeforeAppSettings = location.pathname + location.search;
    window.history.pushState(null, "", "/settings?tab=desktop");
    window.dispatchEvent(new PopStateEvent("popstate"));
    const appSettings = await waitFor(() => {
      const panel = document.querySelector('[data-atlas-desktop-settings="true"]');
      return panel && panel.textContent?.includes("Télécharger automatiquement") ? panel : null;
    }, 12000, "desktop_app_settings_visible");
    if (!appSettings.offsetParent) throw new Error("desktop_app_settings_hidden");
    if (!appSettings.textContent?.includes("Application de bureau") || !appSettings.textContent?.includes("Télécharger automatiquement")) throw new Error("desktop_app_settings_content_missing");
    if (appSettings.querySelectorAll('input[type="checkbox"]').length < 5 || !appSettings.querySelector('select[aria-label="Page d’ouverture d’un nouvel onglet"]')) throw new Error("desktop_app_settings_controls_missing");
    if (!document.querySelector('[data-atlas-settings-panel="desktop"]')) throw new Error("desktop_app_settings_panel_not_active");
    window.history.pushState(null, "", routeBeforeAppSettings);
    window.dispatchEvent(new PopStateEvent("popstate"));
    await waitFor(() => location.pathname + location.search === routeBeforeAppSettings, 10000, "desktop_leave_app_settings");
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
    let path_without_query = path.split('?').next().unwrap_or(path);
    if matches!(
        path_without_query,
        "/sw.js" | "/service-worker.js" | "/registerSW.js"
    ) {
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
const SHELL_STATE_PATH: &str = "/__atlas/shell-state";
const SHELL_SHORTCUT_PATH: &str = "/__atlas/shell-shortcut";
const SHELL_AVATAR_PATH: &str = "/__atlas/shell-avatar";

#[cfg(target_os = "windows")]
#[derive(Default)]
struct NotificationFetchState {
    pending: usize,
    badges: Option<NavBadges>,
    alerts: Option<Vec<Alert>>,
    badges_ok: bool,
    alerts_ok: bool,
}

#[cfg(target_os = "windows")]
fn proxy_data_value(reply: &ApiProxyReply) -> Option<serde_json::Value> {
    if reply.status != 200 {
        return None;
    }
    let mut value: serde_json::Value = serde_json::from_slice(&reply.body).ok()?;
    if value.get("success").and_then(serde_json::Value::as_bool) == Some(false) {
        return None;
    }
    match value.get_mut("data") {
        Some(data) => Some(data.take()),
        None => Some(value),
    }
}

#[cfg(target_os = "windows")]
fn build_notifications(
    badges: Option<NavBadges>,
    alerts: Option<Vec<Alert>>,
    available: bool,
) -> ShellNotifications {
    if !available {
        return ShellNotifications {
            total: 0,
            available: false,
            items: vec![ShellNotification {
                title: "Notifications indisponibles".to_owned(),
                subtitle: "Vérifiez votre connexion puis réessayez.".to_owned(),
                href: None,
                glyph: "\u{E7BA}",
                tone: NotificationTone::Neutral,
            }],
        };
    }
    let badges = badges.unwrap_or_default();
    let count = |value: i64| value.max(0) as usize;
    let plural = |value: usize| if value > 1 { "s" } else { "" };
    let actions = count(badges.actions_pending);
    let low = count(badges.products_low);
    let unpaid = count(badges.invoices_unpaid);
    let pay_due = count(badges.employees_pay_due);
    let mut covered = std::collections::HashSet::new();
    let mut items = Vec::new();
    if actions > 0 {
        covered.insert("mobile_actions");
        items.push(ShellNotification {
            title: "Actions mobile".to_owned(),
            subtitle: format!("{actions} demande{} en attente", plural(actions)),
            href: Some("/actions".to_owned()),
            glyph: "\u{E8EA}",
            tone: NotificationTone::Warning,
        });
    }
    if low > 0 {
        covered.insert("low_stock");
        items.push(ShellNotification {
            title: "Stock bas".to_owned(),
            subtitle: format!("{low} article{} sous le seuil", plural(low)),
            href: Some("/products".to_owned()),
            glyph: "\u{E7B8}",
            tone: NotificationTone::Danger,
        });
    }
    if unpaid > 0 {
        covered.insert("unpaid_invoices");
        items.push(ShellNotification {
            title: "Factures impayées".to_owned(),
            subtitle: format!("{unpaid} facture{} à encaisser", plural(unpaid)),
            href: Some("/invoices".to_owned()),
            glyph: "\u{E8A5}",
            tone: NotificationTone::Danger,
        });
    }
    if pay_due > 0 {
        covered.insert("pay_due");
        items.push(ShellNotification {
            title: "Paies dues".to_owned(),
            subtitle: format!("{pay_due} employé(s)"),
            href: Some("/employees".to_owned()),
            glyph: "\u{E716}",
            tone: NotificationTone::Warning,
        });
    }
    let extras: Vec<Alert> = alerts
        .unwrap_or_default()
        .into_iter()
        .filter(|alert| !covered.contains(alert.kind.to_lowercase().as_str()))
        .take(6)
        .collect();
    let extra_count = extras.len();
    for alert in extras {
        let tone = match alert.severity.as_deref().unwrap_or_default() {
            "high" | "danger" | "critical" => NotificationTone::Danger,
            "medium" | "warning" => NotificationTone::Warning,
            _ => NotificationTone::Neutral,
        };
        items.push(ShellNotification {
            title: if alert.label.trim().is_empty() {
                "Alerte".to_owned()
            } else {
                alert.label
            },
            subtitle: if alert.kind.trim().is_empty() {
                "alerte".to_owned()
            } else {
                alert.kind.replace('_', " ")
            },
            href: alert
                .href
                .filter(|href| href.starts_with('/') && !href.starts_with("//")),
            glyph: "\u{E7ED}",
            tone,
        });
    }
    let total = actions + low + unpaid + pay_due + extra_count;
    if items.is_empty() {
        items.push(ShellNotification {
            title: "Tout est à jour".to_owned(),
            subtitle: "Aucune alerte ou demande en attente.".to_owned(),
            href: None,
            glyph: "\u{E73E}",
            tone: NotificationTone::Neutral,
        });
    }
    ShellNotifications {
        total,
        available: true,
        items,
    }
}

#[cfg(target_os = "windows")]
fn request_notification_snapshot(
    proxy: &ApiProxyDispatcher,
    shell_tx: &mpsc::Sender<ShellEvent>,
    wake: &EventLoopProxy<()>,
    state: &Arc<Mutex<NotificationFetchState>>,
) {
    {
        let mut state = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.pending > 0 {
            return;
        }
        *state = NotificationFetchState {
            pending: 2,
            ..Default::default()
        };
    }
    for (is_badges, path) in [(true, "/api/nav-badges"), (false, "/api/alerts")] {
        let state = Arc::clone(state);
        let tx = shell_tx.clone();
        let wake = wake.clone();
        proxy.dispatch(
            ApiProxyCall {
                path: path.to_owned(),
                method: "GET".to_owned(),
                headers: vec![("accept".to_owned(), "application/json".to_owned())],
                body: None,
            },
            move |reply| {
                let value = proxy_data_value(&reply);
                let mut state = state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if is_badges {
                    state.badges = value.and_then(|value| serde_json::from_value(value).ok());
                    state.badges_ok = state.badges.is_some();
                } else {
                    state.alerts = value.and_then(|value| serde_json::from_value(value).ok());
                    state.alerts_ok = state.alerts.is_some();
                }
                state.pending = state.pending.saturating_sub(1);
                if state.pending > 0 {
                    return;
                }
                let available = state.badges_ok && state.alerts_ok;
                let badges = state.badges.take();
                let alerts = state.alerts.take();
                *state = NotificationFetchState::default();
                drop(state);
                let _ = tx.send(ShellEvent::Notifications(build_notifications(
                    badges, alerts, available,
                )));
                let _ = wake.send_event(());
            },
        );
    }
}

fn startup_path(authenticated: bool) -> &'static str {
    if authenticated {
        "/dashboard"
    } else {
        "/login"
    }
}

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

#[cfg(target_os = "windows")]
fn webview_bounds(
    window: &tao::window::Window,
    chrome_visible: bool,
    sidebar_visible: bool,
) -> Rect {
    let size = window.inner_size();
    let scale = window.scale_factor().max(0.5);
    let top = if chrome_visible {
        TOOLBAR_HEIGHT_LOGICAL
    } else {
        0.0
    };
    let left = if sidebar_visible {
        SIDEBAR_WIDTH_LOGICAL
    } else {
        0.0
    };
    let width = (size.width as f64 / scale - left).max(1.0);
    let height = (size.height as f64 / scale - top).max(1.0);
    Rect {
        position: LogicalPosition::new(left, top).into(),
        size: LogicalSize::new(width, height).into(),
    }
}

#[cfg(target_os = "windows")]
fn sync_webview_layout(webview: &wry::WebView, shell: &NativeShell, window: &tao::window::Window) {
    // A frameless minimized window can report a tiny nonzero client before the
    // restored bounds arrive. Keep the desktop layout while iconic.
    if window.is_minimized() {
        return;
    }
    let size = window.inner_size();
    // Minimizing a Tao window reports a zero-sized client. Keep the last
    // visible bounds instead of squeezing both children into a 1x1 mobile
    // shell viewport; Windows will report the restored size again.
    if size.width == 0 || size.height == 0 {
        return;
    }
    shell.resize(size.width as i32, size.height as i32, window.scale_factor());
    let _ = webview.set_bounds(webview_bounds(
        window,
        shell.visible(),
        shell.show_sidebar(),
    ));
}

#[cfg(target_os = "windows")]
fn sync_webview_theme(webview: &wry::WebView, shell: &NativeShell) {
    let theme = match shell.theme() {
        ShellTheme::Dark => Theme::Dark,
        ShellTheme::Light => Theme::Light,
    };
    let _ = webview.set_theme(theme);
    let (red, green, blue) = shell.background_rgb();
    let _ = webview.set_background_color((red, green, blue, 255));
}

#[cfg(target_os = "windows")]
fn sync_webview_activity(webview: &wry::WebView, window: &tao::window::Window) {
    let active = window.is_visible() && !window.is_minimized();
    let _ = webview.set_visible(active);
    let _ = webview.set_memory_usage_level(if active && window.is_focused() {
        MemoryUsageLevel::Normal
    } else {
        MemoryUsageLevel::Low
    });
}

#[cfg(target_os = "windows")]
fn dismiss_web_popovers(webview: &wry::WebView) {
    let _ = webview.evaluate_script("window.__atlasDismissWebPopovers?.();");
}

#[cfg(target_os = "windows")]
fn navigate_webview(webview: &wry::WebView, path: &str) {
    let path = serde_json::to_string(path).unwrap_or_else(|_| "\"/dashboard\"".to_owned());
    let js = format!(
        "(() => {{ const target = {path}; if (location.pathname + location.search !== target) {{ window.history.pushState(null, '', target); window.dispatchEvent(new PopStateEvent('popstate')); }} }})();"
    );
    let _ = webview.evaluate_script(&js);
}

#[cfg(target_os = "windows")]
fn reload_webview(webview: &wry::WebView) {
    let _ = webview.evaluate_script("window.location.reload();");
}

#[cfg(target_os = "windows")]
fn toggle_webview_theme(webview: &wry::WebView) {
    let _ = webview.evaluate_script(
        r#"(() => {
  const dockToggle = document.querySelector('.ac-desktop-dock [data-theme-toggle]');
  if (dockToggle) { dockToggle.click(); return; }
  const root = document.documentElement;
  const dark = root.getAttribute('data-theme') === 'dark' || root.classList.contains('theme-dark');
  const next = dark ? 'light' : 'dark';
  try { localStorage.setItem('atlas-theme', next); } catch { /* storage unavailable */ }
  window.dispatchEvent(new Event('atlas-theme-change'));
})();"#,
    );
}

#[cfg(target_os = "windows")]
fn logout_webview(webview: &wry::WebView) {
    let _ = webview.evaluate_script(
        "(() => { const done = () => window.location.assign('/login'); try { Promise.resolve(window.atlasDesktop?.logout()).then(done, done); } catch { done(); } })();",
    );
}

#[cfg(target_os = "windows")]
fn should_route_to_dashboard(status: &ShellStatus) -> bool {
    if !status.authenticated {
        return false;
    }
    let path = status.path.split('?').next().unwrap_or("/");
    matches!(path, "" | "/" | "/welcome" | "/home" | "/landing")
}

#[cfg(target_os = "windows")]
fn copy_text_to_clipboard(text: &str) {
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();
        if let Ok(global) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let pointer = GlobalLock(global).cast::<u16>();
            if !pointer.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), pointer, wide.len());
                let _ = GlobalUnlock(global);
                let _ = SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(global.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

#[cfg(target_os = "windows")]
fn spawn_detached_window(path: &str) -> Result<(), String> {
    if !path.starts_with('/') || path.starts_with("//") {
        return Err("detached tab route must be local".to_owned());
    }
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let depth = std::env::var("ATLAS_DETACHED_DEPTH")
        .ok()
        .and_then(|value| value.parse::<u8>().ok())
        .unwrap_or(0);
    if depth >= 1 {
        return Err("detached window already reached the supported window depth".to_owned());
    }
    std::process::Command::new(executable)
        .arg("--detached-window")
        .arg(path)
        .env("ATLAS_DETACHED_DEPTH", (depth + 1).to_string())
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(target_os = "windows")]
fn detach_tab_window(webview: &wry::WebView, shell: &NativeShell, index: usize) {
    if std::env::var("ATLAS_DETACHED_DEPTH")
        .ok()
        .and_then(|value| value.parse::<u8>().ok())
        .unwrap_or(0)
        >= 1
    {
        log::info!("Detached windows do not spawn further detached windows");
        return;
    }
    if let Some((detached_path, next_path)) = shell.detach_tab(index) {
        match spawn_detached_window(&detached_path) {
            Ok(()) => log::info!("Opened a detached Atlas window for the selected tab"),
            Err(error) => {
                log::warn!("Unable to open detached Atlas window: {error}");
            }
        }
        if let Some(path) = next_path {
            navigate_webview(webview, &path);
        }
    }
}

#[cfg(target_os = "windows")]
fn handle_native_menu(result: ShellMenuResult, webview: &wry::WebView, shell: &NativeShell) {
    match result {
        ShellMenuResult::NewTab => {
            let path = shell.new_tab();
            navigate_webview(webview, &path);
        }
        ShellMenuResult::ResetTabs => shell.reset_tabs(),
        ShellMenuResult::Navigate(path) => navigate_webview(webview, &path),
        ShellMenuResult::Reload => reload_webview(webview),
        ShellMenuResult::Logout => logout_webview(webview),
        ShellMenuResult::CopyText(text) => copy_text_to_clipboard(&text),
        ShellMenuResult::OpenCookiePreferences => {
            let _ = webview
                .evaluate_script("window.dispatchEvent(new CustomEvent('atlas-consent-open'));");
        }
        ShellMenuResult::SetLanguage(language) => {
            if matches!(language.as_str(), "fr" | "en" | "ar") {
                let _ =
                    webview.evaluate_script(&format!("window.atlasSetLanguage?.({language:?});"));
            }
        }
        ShellMenuResult::CreateGroup { tab } => {
            shell.create_group_for_tab(tab);
        }
        ShellMenuResult::AssignGroup { tab, group } => {
            shell.assign_group(tab, Some(group));
        }
        ShellMenuResult::UngroupTab { tab } => {
            shell.assign_group(tab, None);
        }
        ShellMenuResult::CloseTab(index) => {
            if let Some(path) = shell.close_tab(index) {
                navigate_webview(webview, &path);
            }
        }
        ShellMenuResult::ToggleGroup(group) => {
            shell.toggle_group(group);
        }
        ShellMenuResult::SetGroupColor { group, color } => {
            shell.set_group_color(group, color);
        }
        ShellMenuResult::DissolveGroup { group } => {
            shell.dissolve_group(group);
        }
        ShellMenuResult::DetachTab(index) => detach_tab_window(webview, shell, index),
    }
}

#[cfg(target_os = "windows")]
fn handle_native_action(
    action: ShellAction,
    webview: &wry::WebView,
    shell: &NativeShell,
    window: &tao::window::Window,
    control_flow: &mut ControlFlow,
) {
    match action {
        ShellAction::NewTab => {
            let path = shell.new_tab();
            navigate_webview(webview, &path);
        }
        ShellAction::ActivateTab(index) => {
            if let Some(path) = shell.activate_tab(index) {
                navigate_webview(webview, &path);
            }
        }
        ShellAction::CloseTab(index) => {
            if let Some(path) = shell.close_tab(index) {
                navigate_webview(webview, &path);
            }
        }
        ShellAction::CloseActiveTab => {
            if let Some(path) = shell.close_active_tab() {
                navigate_webview(webview, &path);
            }
        }
        ShellAction::SelectNextTab => {
            if let Some(path) = shell.cycle_tab(1) {
                navigate_webview(webview, &path);
            }
        }
        ShellAction::SelectPreviousTab => {
            if let Some(path) = shell.cycle_tab(-1) {
                navigate_webview(webview, &path);
            }
        }
        ShellAction::Navigate(path) => navigate_webview(webview, &path),
        ShellAction::Reload => reload_webview(webview),
        ShellAction::MinimizeWindow => {
            window.set_minimized(true);
            sync_webview_activity(webview, window);
        }
        ShellAction::ToggleMaximizeWindow => {
            window.set_maximized(!window.is_maximized());
        }
        ShellAction::CloseWindow => {
            *control_flow = ControlFlow::Exit;
        }
        ShellAction::DragWindow => {
            let _ = window.drag_window();
        }
        ShellAction::Back => {
            let _ = webview.evaluate_script("window.history.back();");
        }
        ShellAction::Forward => {
            let _ = webview.evaluate_script("window.history.forward();");
        }
        ShellAction::ToggleTheme => toggle_webview_theme(webview),
        ShellAction::Search => {
            let _ =
                webview.evaluate_script("window.dispatchEvent(new Event('atlas-search-open'));");
        }
        ShellAction::InvokePageAction(id) => {
            let id = serde_json::to_string(&id).unwrap_or_else(|_| "\"\"".to_owned());
            let _ = webview.evaluate_script(&format!("window.__atlasInvokePageAction?.({id});"));
        }
        ShellAction::DetachTab(index) => detach_tab_window(webview, shell, index),
        ShellAction::OpenLanguages => {
            if let Some(result) = shell.open_language_menu(ShellAction::OpenLanguages) {
                handle_native_menu(result, webview, shell);
            }
        }
        ShellAction::Notifications | ShellAction::OpenNotifications => {
            if let Some(result) = shell.open_notifications_menu() {
                handle_native_menu(result, webview, shell);
            }
        }
        ShellAction::OpenOverflow => {
            if let Some(result) = shell.open_overflow_menu() {
                handle_native_menu(result, webview, shell);
            }
        }
        ShellAction::OpenProfile => {
            if let Some(result) = shell.open_profile_menu() {
                handle_native_menu(result, webview, shell);
            }
        }
        ShellAction::OpenTabMenu(index) => {
            if let Some(result) = shell.open_tab_menu(index) {
                handle_native_menu(result, webview, shell);
            }
        }
        ShellAction::ToggleGroup(group) => {
            shell.toggle_group(group);
        }
        ShellAction::OpenGroupMenu(group) => {
            if let Some(result) = shell.open_group_menu(group) {
                handle_native_menu(result, webview, shell);
            }
        }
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
    let bootstrap_projection = bridge.session_projection();
    let detached_path = std::env::var("ATLAS_DETACHED_PATH").ok().filter(|path| {
        path.starts_with('/')
            && !path.starts_with("//")
            && !path.starts_with("/login")
            && path.len() <= 1024
    });
    let (initial_path, _initial_name, _initial_role, _initial_authenticated) =
        match &bootstrap_projection {
            SessionState::Authenticated {
                username,
                role,
                display_name,
                ..
            } => (
                detached_path
                    .clone()
                    .unwrap_or_else(|| startup_path(true).to_owned()),
                if display_name.trim().is_empty() {
                    username.clone()
                } else {
                    display_name.clone()
                },
                role.clone(),
                true,
            ),
            SessionState::Anonymous => (
                startup_path(false).to_owned(),
                String::new(),
                String::new(),
                false,
            ),
        };
    let bootstrap = serde_json::to_string(&bootstrap_projection)
        .unwrap_or_else(|_| r#"{"state":"anonymous"}"#.to_owned());
    let ipc = IpcDispatcher::spawn(Arc::clone(&bridge), IPC_REQUEST_TIMEOUT);
    let api_proxy = ApiProxyDispatcher::spawn(bridge, IPC_REQUEST_TIMEOUT);
    #[cfg(target_os = "windows")]
    let notifications_proxy = api_proxy.clone();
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
    #[cfg(target_os = "windows")]
    enforce_per_monitor_v2_dpi_awareness();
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
    #[cfg(target_os = "windows")]
    let mut tray = if smoke_test || std::env::var_os("ATLAS_DETACHED_PATH").is_some() {
        None
    } else {
        let tray_wake = loop_proxy.clone();
        TrayHandle::spawn(atlas_ui::i18n::Locale::French, move || {
            let _ = tray_wake.send_event(());
        })
    };
    let settings_handler = Arc::clone(&desktop_settings);
    let mut window_builder = WindowBuilder::new()
        .with_title("Atlas Commerce")
        .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 800.0));
    #[cfg(target_os = "windows")]
    {
        window_builder = window_builder.with_decorations(false);
    }
    let window = window_builder
        .build(&event_loop)
        .map_err(|error| format!("window unavailable: {error}"))?;

    #[cfg(target_os = "windows")]
    let (shell_tx, shell_rx) = mpsc::channel::<ShellEvent>();
    #[cfg(target_os = "windows")]
    let shell_tx_for_protocol = shell_tx.clone();
    #[cfg(target_os = "windows")]
    let notifications_tx = shell_tx_for_protocol.clone();
    #[cfg(target_os = "windows")]
    let notifications_wake = loop_proxy.clone();
    #[cfg(target_os = "windows")]
    let native_shell = {
        let initial_model = ShellModel::new(ShellStatus {
            path: initial_path.clone(),
            theme: "light".to_owned(),
            name: _initial_name.clone(),
            role: _initial_role.clone(),
            username: String::new(),
            lang: "fr".to_owned(),
            nav: Vec::new(),
            actions: Vec::new(),
            authenticated: _initial_authenticated,
            prefs: Default::default(),
        });
        let initial_size = window.inner_size();
        NativeShell::create(
            window.hwnd(),
            initial_model,
            initial_size.width as i32,
            initial_size.height as i32,
            window.scale_factor(),
            shell_tx,
            loop_proxy.clone(),
        )
        .map_err(|error| format!("native shell unavailable: {error}"))?
    };
    #[cfg(target_os = "windows")]
    let protocol_wake = loop_proxy.clone();
    #[cfg(target_os = "windows")]
    if smoke_test {
        eprintln!(
            "native shell created: visible={} tabs={}",
            native_shell.visible(),
            native_shell.tab_count()
        );
    }

    let asset_bundle = Arc::clone(&bundle);
    let csp_server_url = server_url.to_owned();
    // The native toolbar is a Windows Win32 shell. The web core owns the
    // rail-only presentation behind this marker while keeping the floating
    // web top bar visible below the native chrome. macOS/browser do not get
    // the marker and keep their normal web layout.
    let base_script = if cfg!(target_os = "windows") {
        // The initialization script is re-injected on every navigation. Only
        // expose the launch-time session bootstrap once per WebView tab;
        // otherwise a full reload after logout would resurrect a stale
        // authenticated projection and fight the bridge's live session.
        let bootstrap_script = format!(
            r#"(() => {{
  try {{
    const key = "atlas-desktop-bootstrap-consumed";
    if (!sessionStorage.getItem(key)) {{
      window.__atlasDesktopSession = {bootstrap};
      sessionStorage.setItem(key, "1");
    }}
  }} catch {{
    window.__atlasDesktopSession = {bootstrap};
  }}
}})();"#
        );
        format!(
            "window.__atlasDesktopHost = {{ nativeShell: true }};\n{bootstrap_script}\n{BRIDGE_INIT_SCRIPT}\n{SHELL_STATE_SCRIPT}\n{AVATAR_SCRIPT}\n{SIDEBAR_SCRIPT}"
        )
    } else {
        format!("window.__atlasDesktopSession = {bootstrap};\n{BRIDGE_INIT_SCRIPT}")
    };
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
    let builder =
        WebViewBuilder::new_with_web_context(&mut context).with_initialization_script(script);
    #[cfg(target_os = "windows")]
    let webview_browser_args = browser_args(desktop_settings.view().cache_limit_mb);
    #[cfg(target_os = "windows")]
    let builder = builder
        .with_additional_browser_args(&webview_browser_args)
        .with_browser_accelerator_keys(false)
        .with_default_context_menus(false);
    let mut builder = builder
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
            if request.uri().path() == SHELL_AVATAR_PATH {
                #[cfg(target_os = "windows")]
                match *request.method() {
                    Method::POST if request.body().len() <= 512 * 1024 => {
                        let _ =
                            shell_tx_for_protocol.send(ShellEvent::Avatar(request.body().to_vec()));
                        let _ = protocol_wake.send_event(());
                    }
                    Method::DELETE => {
                        let _ = shell_tx_for_protocol.send(ShellEvent::Avatar(Vec::new()));
                        let _ = protocol_wake.send_event(());
                    }
                    _ => {}
                }
                responder.respond(response_json(b"{}".to_vec()));
                return;
            }
            if request.uri().path() == SHELL_SHORTCUT_PATH {
                if *request.method() != Method::POST {
                    responder.respond(json_error(
                        StatusCode::METHOD_NOT_ALLOWED,
                        br#"{"error":"method_not_allowed"}"#,
                    ));
                    return;
                }
                if request.body().len() > 512 {
                    responder.respond(json_error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        br#"{"error":"request_too_large"}"#,
                    ));
                    return;
                }
                let action = serde_json::from_slice::<String>(request.body()).unwrap_or_default();
                #[cfg(target_os = "windows")]
                let shell_action = match action.as_str() {
                    "search" => Some(ShellAction::Search),
                    "notifications" => Some(ShellAction::Notifications),
                    "reload" => Some(ShellAction::Reload),
                    "new_tab" => Some(ShellAction::NewTab),
                    "close_tab" => Some(ShellAction::CloseActiveTab),
                    "next_tab" => Some(ShellAction::SelectNextTab),
                    "prev_tab" => Some(ShellAction::SelectPreviousTab),
                    "back" => Some(ShellAction::Back),
                    "forward" => Some(ShellAction::Forward),
                    "settings" => Some(ShellAction::Navigate(
                        crate::native_shell::SETTINGS_ROUTE.to_owned(),
                    )),
                    other => other.strip_prefix("tab:").and_then(|value| {
                        let index = value.parse::<usize>().ok()?;
                        (1..=9)
                            .contains(&index)
                            .then_some(ShellAction::ActivateTab(index - 1))
                    }),
                };
                #[cfg(target_os = "windows")]
                if let Some(shell_action) = shell_action {
                    let _ = shell_tx_for_protocol.send(ShellEvent::Action(shell_action));
                    let _ = protocol_wake.send_event(());
                }
                #[cfg(not(target_os = "windows"))]
                let _ = action;
                responder.respond(response_json(b"{}".to_vec()));
                return;
            }
            if request.uri().path() == SHELL_STATE_PATH {
                if *request.method() != Method::POST {
                    responder.respond(json_error(
                        StatusCode::METHOD_NOT_ALLOWED,
                        br#"{"error":"method_not_allowed"}"#,
                    ));
                    return;
                }
                if request.body().len() > 8 * 1024 {
                    responder.respond(json_error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        br#"{"error":"request_too_large"}"#,
                    ));
                    return;
                }
                #[cfg(target_os = "windows")]
                if let Ok(status) = serde_json::from_slice::<ShellStatus>(request.body()) {
                    let _ = shell_tx_for_protocol.send(ShellEvent::Status(status));
                    let _ = protocol_wake.send_event(());
                }
                responder.respond(response_json(b"{}".to_vec()));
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
        .with_url(&if smoke_test && extra_smoke_script.is_some() {
            "atlas://localhost/login".to_owned()
        } else {
            format!("atlas://localhost{initial_path}")
        });
    #[cfg(target_os = "windows")]
    {
        use wry::WebViewBuilderExtWindows;
        builder = builder.with_https_scheme(true).with_bounds(webview_bounds(
            &window,
            native_shell.visible(),
            native_shell.show_sidebar(),
        ));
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
    let webview = builder
        .build_as_child(&window)
        .map_err(|error| format!("webview unavailable: {error}"))?;
    #[cfg(target_os = "windows")]
    sync_webview_theme(&webview, &native_shell);
    #[cfg(target_os = "windows")]
    sync_webview_activity(&webview, &window);
    #[cfg(not(target_os = "windows"))]
    let _webview_keepalive = &webview;

    #[cfg(target_os = "windows")]
    let notifications_fetch = Arc::new(Mutex::new(NotificationFetchState::default()));
    #[cfg(target_os = "windows")]
    let mut notifications_open_after_fetch = false;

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
        #[cfg(target_os = "windows")]
        if let Some(tray_handle) = tray.as_mut() {
            for command in tray_handle.drain() {
                match command {
                    TrayCommand::Show => {
                        window.set_visible(true);
                        window.set_minimized(false);
                        window.set_focus();
                        sync_webview_activity(&webview, &window);
                    }
                    TrayCommand::QuickStats => {
                        window.set_visible(true);
                        window.set_minimized(false);
                        window.set_focus();
                        sync_webview_activity(&webview, &window);
                        navigate_webview(&webview, "/dashboard");
                    }
                    TrayCommand::Quit => {
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                }
            }
        }
        #[cfg(target_os = "windows")]
        while let Ok(shell_event) = shell_rx.try_recv() {
            #[cfg(target_os = "windows")]
            if matches!(&shell_event, ShellEvent::Action(ShellAction::Notifications)) {
                notifications_open_after_fetch = true;
                request_notification_snapshot(
                    &notifications_proxy,
                    &notifications_tx,
                    &notifications_wake,
                    &notifications_fetch,
                );
                continue;
            }
            match shell_event {
                ShellEvent::Status(status) => {
                    let was_visible = native_shell.visible();
                    native_shell.update_status(status.clone());
                    if smoke_test
                        && (was_visible != native_shell.visible() || status.path == "/dashboard")
                    {
                        eprintln!(
                            "native shell: visible={} tabs={} path={}",
                            native_shell.visible(),
                            native_shell.tab_count(),
                            status.path
                        );
                    }
                    sync_webview_layout(&webview, &native_shell, &window);
                    sync_webview_theme(&webview, &native_shell);
                    if should_route_to_dashboard(&status) {
                        navigate_webview(&webview, "/dashboard");
                    }
                }
                ShellEvent::Action(action) => {
                    if matches!(action, ShellAction::CloseWindow) {
                        if desktop_settings.close_to_tray() && tray.is_some() {
                            window.set_visible(false);
                            sync_webview_activity(&webview, &window);
                        } else {
                            *control_flow = ControlFlow::Exit;
                        }
                    } else {
                        handle_native_action(
                            action,
                            &webview,
                            &native_shell,
                            &window,
                            control_flow,
                        );
                        sync_webview_layout(&webview, &native_shell, &window);
                    }
                }
                ShellEvent::Avatar(bytes) => {
                    native_shell.set_avatar(bytes);
                }
                ShellEvent::Notifications(notifications) => {
                    native_shell.set_notifications(notifications);
                    if notifications_open_after_fetch {
                        notifications_open_after_fetch = false;
                        if let Some(result) = native_shell.open_notifications_menu() {
                            handle_native_menu(result, &webview, &native_shell);
                            sync_webview_layout(&webview, &native_shell, &window);
                        }
                    }
                }
            }
        }
        match event {
            Event::WindowEvent {
                event: WindowEvent::Resized(_),
                ..
            } =>
            {
                #[cfg(target_os = "windows")]
                if window.is_minimized() {
                    dismiss_web_popovers(&webview);
                    sync_webview_activity(&webview, &window);
                } else {
                    sync_webview_layout(&webview, &native_shell, &window);
                    sync_webview_activity(&webview, &window);
                }
            }
            Event::WindowEvent {
                event: WindowEvent::Focused(focused),
                ..
            } => {
                #[cfg(target_os = "windows")]
                {
                    if !focused {
                        dismiss_web_popovers(&webview);
                    }
                    sync_webview_activity(&webview, &window);
                }
            }
            Event::WindowEvent {
                event: WindowEvent::ScaleFactorChanged { .. },
                ..
            } => {
                #[cfg(target_os = "windows")]
                sync_webview_layout(&webview, &native_shell, &window);
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                #[cfg(target_os = "windows")]
                if desktop_settings.close_to_tray() && tray.is_some() {
                    window.set_visible(false);
                    sync_webview_activity(&webview, &window);
                } else {
                    *control_flow = ControlFlow::Exit;
                }
                #[cfg(not(target_os = "windows"))]
                {
                    *control_flow = ControlFlow::Exit;
                }
            }
            _ => {}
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
        let native = include_str!("native_shell.rs");
        assert!(native.contains("CreateWindowExW"));
        assert!(native.contains("DrawTextW"));
        assert!(native.contains("AtlasNativeShellMenu"));
        assert!(native.contains("unsafe extern \"system\" fn menu_window_proc"));
        assert!(native.contains("WM_RBUTTONUP_MSG"));
        assert!(native.contains("pub fn open_tab_menu"));
        assert!(!native.contains("TrackPopupMenu"));
        assert!(SHELL_STATE_SCRIPT.contains("/__atlas/shell-state"));
        assert!(!SHELL_STATE_SCRIPT.contains("createElement"));
        assert!(!SHELL_STATE_SCRIPT.contains("appendChild"));
        assert!(!SHELL_STATE_SCRIPT.contains("innerHTML"));
        assert!(!SHELL_STATE_SCRIPT.contains("setItem"));
        assert!(!SHELL_STATE_SCRIPT.contains("atlas-desktop-tabs"));
        assert!(!BRIDGE_INIT_SCRIPT.contains("atlas-desktop-tabs"));
        assert!(native.contains("HIT_SEARCH"));
        assert!(native.contains("HIT_NOTIFICATIONS"));
        assert!(native.contains("fn keyboard_shortcut"));
        assert!(native.contains("fn menu_should_dismiss"));
        assert!(native.contains("ANTIALIASED_QUALITY"));
        assert!(native.contains("fn open_language_menu"));
        assert!(native.contains("InvokePageAction"));
        assert!(SHELL_STATE_SCRIPT.contains("/__atlas/shell-shortcut"));
        assert!(SHELL_STATE_SCRIPT.contains("__atlasDismissWebPopovers"));
        assert!(SHELL_STATE_SCRIPT.contains("atlas-search-close"));
        assert!(SHELL_STATE_SCRIPT.contains("visibilitychange"));
        assert!(SHELL_STATE_SCRIPT.contains("atlas-language"));
        assert!(SHELL_STATE_SCRIPT.contains("username:"));
        assert!(SHELL_STATE_SCRIPT.contains("window.addEventListener(\"blur\""));
        assert!(SHELL_STATE_SCRIPT.contains("setInterval(report, 1000)"));
        assert!(SHELL_STATE_SCRIPT.contains("__atlasInvokePageAction"));
        assert!(SHELL_STATE_SCRIPT.contains(".top-page-actions button"));
        assert!(AVATAR_SCRIPT.contains("/__atlas/shell-avatar"));
        assert!(AVATAR_SCRIPT.contains("svg.ac-topbar-avatar"));
        assert!(AVATAR_SCRIPT.contains("setInterval(sync, 1500)"));
        assert!(SIDEBAR_SCRIPT.contains("atlas-native-sidebar"));
        assert!(SIDEBAR_SCRIPT.contains("grid-template-columns: minmax(0, 1fr)"));
        assert!(SIDEBAR_SCRIPT.contains(".ac-desktop-dock"));
        assert!(SIDEBAR_SCRIPT.contains(".ac-desktop-top-row"));
    }

    #[test]
    fn startup_never_uses_the_public_landing_as_its_destination() {
        assert_eq!(startup_path(true), "/dashboard");
        assert_eq!(startup_path(false), "/login");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn authenticated_landing_markers_are_redirected_to_the_dashboard() {
        let status = |path: &str, authenticated: bool| ShellStatus {
            path: path.to_owned(),
            theme: "dark".to_owned(),
            name: "Owner".to_owned(),
            role: "owner".to_owned(),
            username: "owner".to_owned(),
            lang: "fr".to_owned(),
            nav: Vec::new(),
            actions: Vec::new(),
            authenticated,
            prefs: Default::default(),
        };
        for path in ["/", "", "/welcome", "/home", "/landing", "/?promo=android"] {
            assert!(should_route_to_dashboard(&status(path, true)), "{path}");
            assert!(!should_route_to_dashboard(&status(path, false)), "{path}");
        }
        assert!(!should_route_to_dashboard(&status("/dashboard", true)));
        assert!(!should_route_to_dashboard(&status("/login", true)));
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

    #[cfg(target_os = "windows")]
    #[test]
    fn native_notifications_mirror_badges_and_keep_extra_alerts() {
        let badges = NavBadges {
            actions_pending: 1,
            products_low: 1,
            invoices_unpaid: 1,
            ..Default::default()
        };
        let alerts = vec![
            Alert {
                kind: "mobile_actions".to_owned(),
                label: "Duplicate covered alert".to_owned(),
                ..Default::default()
            },
            Alert {
                kind: "cheque_due".to_owned(),
                label: "Chèque à échéance".to_owned(),
                severity: Some("high".to_owned()),
                href: Some("/invoices".to_owned()),
                count: Some(1),
            },
        ];
        let snapshot = build_notifications(Some(badges), Some(alerts), true);
        assert_eq!(snapshot.total, 4);
        assert!(snapshot.available);
        assert_eq!(snapshot.items.len(), 4);
        assert_eq!(snapshot.items[0].title, "Actions mobile");
        assert_eq!(snapshot.items[0].subtitle, "1 demande en attente");
        assert_eq!(snapshot.items[1].title, "Stock bas");
        assert_eq!(snapshot.items[2].title, "Factures impayées");
        assert_eq!(snapshot.items[3].title, "Chèque à échéance");
        assert_eq!(snapshot.items[3].href.as_deref(), Some("/invoices"));
        assert_eq!(snapshot.items[3].tone, NotificationTone::Danger);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn native_notifications_have_up_to_date_and_retry_states() {
        let up_to_date = build_notifications(Some(NavBadges::default()), Some(Vec::new()), true);
        assert!(up_to_date.available);
        assert_eq!(up_to_date.total, 0);
        assert_eq!(up_to_date.items[0].title, "Tout est à jour");

        let unavailable = build_notifications(None, None, false);
        assert!(!unavailable.available);
        assert_eq!(unavailable.items[0].title, "Notifications indisponibles");
        assert!(unavailable.items[0].href.is_none());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_shell_has_dpi_svg_tooltips_and_tearoff_contracts() {
        let native = include_str!("native.rs");
        let shell = include_str!("native_shell.rs");
        let app_main = include_str!("../../app/src/main.rs");
        assert!(native.contains("SetProcessDpiAwarenessContext"));
        assert!(native.contains("DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2"));
        assert!(native.contains("spawn_detached_window"));
        assert!(native.contains("--detached-window"));
        assert!(native.contains("ATLAS_DETACHED_DEPTH"));
        assert!(app_main.contains("detached_window"));
        assert!(shell.contains("WM_DPICHANGED_AFTERPARENT_MSG"));
        assert!(shell.contains("show_pending_tooltip"));
        assert!(shell.contains("DetachTab(drag.source)"));
        assert!(shell.contains("atlas_icons::draw_icon"));
        assert!(shell.contains("ID_ACTIVE_DETACH_TAB"));
        assert!(shell.contains("ID_TAB_DETACH"));
        assert!(native.contains("--renderer-process-limit=1"));
        assert!(native.contains("--max-old-space-size=256"));
        assert!(native.contains("BackForwardCache"));
        assert!(!GPU_BROWSER_ARGS.contains("--enable-zero-copy"));
        assert!(browser_args(256).contains("--disk-cache-size=268435456"));
        assert!(native.contains("--disable-gpu-shader-disk-cache"));
        let dwrite = include_str!("dwrite_text.rs");
        assert!(dwrite.contains("DWriteCreateFactory"));
        assert!(dwrite.contains("D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE"));
        assert!(shell.contains("crate::dwrite_text::draw_text"));
    }
}

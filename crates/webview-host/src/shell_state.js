// Non-visual state reporter for the native Rust shell. It never creates DOM or
// touches credentials; the tab bar and menus are drawn by native_shell.rs.
(() => {
  let last = "";
  let lastPath = "";
  let pageActionEls = new Map();
  window.__atlasInvokePageAction = (id) => {
    try {
      const api = window.__atlasNativeShell;
      if (api && typeof api.invoke === "function") {
        Promise.resolve(api.invoke(id)).catch(() => {});
        return;
      }
      window.dispatchEvent(new CustomEvent("atlas-native-invoke", { detail: { id } }));
      const element = pageActionEls.get(id);
      if (element && !element.disabled) element.click();
    } catch { /* page action fallback is best effort */ }
  };
  const dismissWebPopovers = () => {
    try {
      window.dispatchEvent(new Event("atlas-search-close"));
      for (const selector of [".ac-topbar-menu-backdrop", ".ac-lang-backdrop"]) {
        const backdrop = document.querySelector(selector);
        if (backdrop instanceof HTMLElement && backdrop.offsetParent !== null) backdrop.click();
      }
      const modifiers = { bubbles: true, cancelable: true, clientX: 0, clientY: 0, button: 0 };
      document.dispatchEvent(new MouseEvent("mousedown", modifiers));
      window.dispatchEvent(new PointerEvent("pointerdown", {
        ...modifiers,
        pointerType: "mouse",
        isPrimary: true,
      }));
    } catch { /* web popover dismissal is best effort */ }
  };
  window.__atlasDismissWebPopovers = dismissWebPopovers;
  const readShellPrefs = () => {
    const fallback = { compactTabs: false, wheelCyclesTabs: true, newTab: "dashboard" };
    try {
      const raw = JSON.parse(localStorage.getItem("atlas-shell-preferences-v1") || "{}");
      return {
        compactTabs: raw?.compactTabs === true,
        wheelCyclesTabs: raw?.wheelCyclesTabs !== false,
        newTab: ["dashboard", "products", "settings"].includes(raw?.newTab) ? raw.newTab : fallback.newTab,
      };
    } catch { return fallback; }
  };
  // Desktop rail presentation until the web-core desktop-host rules win the
  // legacy sidebar specificity stack.
  const applyRailChrome = () => {
    try {
      for (const el of document.querySelectorAll(".ac-sidebar .logo, .ac-sidebar .sidebar-settings-nav")) {
        if (el.style.getPropertyValue("display") !== "none" || el.style.getPropertyPriority("display") !== "important") {
          el.style.setProperty("display", "none", "important");
        }
      }
      const rail = document.querySelector(".ac-sidebar");
      if (!rail) return;
      const centered = [
        ["top", "50%"],
        ["bottom", "auto"],
        ["height", "auto"],
        ["max-height", "calc(100vh - 96px)"],
        ["transform", "translateY(-50%)"],
        ["margin-top", "0"],
        ["margin-bottom", "0"],
      ];
      for (const [name, value] of centered) {
        if (rail.style.getPropertyValue(name) !== value || rail.style.getPropertyPriority(name) !== "important") {
          rail.style.setProperty(name, value, "important");
        }
      }
    } catch { /* rail-only chrome is best effort */ }
  };
  const report = () => {
    try {
      if (document.visibilityState === "hidden") return;
      const root = document.documentElement;
      applyRailChrome();
      const currentPath = location.pathname + location.search;
      if (lastPath && currentPath !== lastPath) dismissWebPopovers();
      lastPath = currentPath;
      const name = (localStorage.getItem("stock_display_name") || localStorage.getItem("stock_auth_user") || "").trim();
      const authenticated = !!document.querySelector(".ac-topbar-user-btn") || !!localStorage.getItem("stock_auth_user");
      const rawLang = (localStorage.getItem("atlas_lang") || root.getAttribute("lang") || root.dataset.lang || "fr").toLowerCase();
      const lang = ["fr", "en", "ar"].includes(rawLang) ? rawLang : "fr";
      const nav = [];
      const seenPaths = new Set();
      for (const link of document.querySelectorAll(".ac-sidebar nav a[href]")) {
        const path = link.getAttribute("href") || "";
        if (!path.startsWith("/") || path.startsWith("//") || seenPaths.has(path) || nav.length >= 24) continue;
        const label = (link.querySelector(".nav-label")?.textContent || link.getAttribute("aria-label") || link.textContent || "").trim().slice(0, 60);
        if (!label) continue;
        seenPaths.add(path);
        nav.push({ path, label });
      }
      const pageActions = [];
      const actionEls = new Map();
      for (const element of document.querySelectorAll(".top-page-actions button, .top-page-actions a")) {
        if (!(element instanceof HTMLElement) || element.offsetParent === null) continue;
        const label = (element.getAttribute("title") || element.getAttribute("aria-label") || element.textContent || "").replace(/\s+/g, " ").trim();
        if (!label || label === "…" || label === "...") continue;
        const slug = label.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 48) || "action";
        const id = `${currentPath}::${slug}::${pageActions.length}`;
        const primary = element.classList.contains("primary") || /(^|\s)primary(\s|$)|Ajouter|Créer|Nouveau|Nouvelle|Exécuter/i.test(`${element.className} ${label}`);
        actionEls.set(id, element);
        pageActions.push({ id, label: label.slice(0, 60), primary });
        if (pageActions.length >= 4) break;
      }
      pageActionEls = actionEls;
      const state = {
        path: currentPath,
        theme: root.getAttribute("data-theme") === "dark" ? "dark" : "light",
        name: name.slice(0, 120),
        role: (localStorage.getItem("stock_role") || "").trim().slice(0, 60),
        username: (localStorage.getItem("stock_auth_user") || "").trim().slice(0, 120),
        lang,
        nav,
        actions: pageActions,
        authenticated,
        prefs: readShellPrefs(),
      };
      const text = JSON.stringify(state);
      if (text === last) return;
      last = text;
      fetch("/__atlas/shell-state", {
        method: "POST",
        cache: "no-store",
        headers: { "Content-Type": "application/json" },
        body: text,
      }).catch(() => {});
    } catch { /* state reporter best effort */ }
  };
  report();
  window.addEventListener("popstate", report);
  window.addEventListener("hashchange", report);
  window.addEventListener("online", report);
  window.addEventListener("offline", report);
  window.addEventListener("atlas-profile-changed", report);
  window.addEventListener("atlas-shell-prefs-changed", report);
  window.addEventListener("atlas-language", report);
  window.addEventListener("blur", dismissWebPopovers);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") dismissWebPopovers();
    else report();
  });
  window.addEventListener("keydown", (event) => {
    const key = event.key;
    const lower = key.toLowerCase();
    let action = null;
    if (event.ctrlKey && !event.altKey) {
      if (lower === "k") action = "search";
      else if (lower === "r") action = "reload";
      else if (lower === "t") action = "new_tab";
      else if (lower === "w") action = "close_tab";
      else if (key === "," || event.code === "Comma") action = "settings";
      else if (key === "Tab") action = event.shiftKey ? "prev_tab" : "next_tab";
      else if (/^[1-9]$/.test(key)) action = "tab:" + key;
    } else if (event.altKey && !event.ctrlKey) {
      if (key === "ArrowLeft") action = "back";
      else if (key === "ArrowRight") action = "forward";
    } else if (key === "F5") {
      action = "reload";
    }
    if (!action) return;
    event.preventDefault();
    event.stopPropagation();
    fetch("/__atlas/shell-shortcut", {
      method: "POST",
      cache: "no-store",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(action),
      keepalive: true,
    }).catch(() => {});
  }, true);
  const reportTimer = window.setInterval(report, 1000);
  window.addEventListener("pagehide", () => window.clearInterval(reportTimer), { once: true });
  try {
    new MutationObserver(report).observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme"],
    });
  } catch { /* theme observer unavailable */ }
})();

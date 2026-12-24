// Non-visual state reporter for the native Rust shell. It never creates DOM or
// touches credentials; the tab bar and menus are drawn by native_shell.rs.
(() => {
  let last = "";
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
  const hideSidebarChrome = () => {
    try {
      for (const el of document.querySelectorAll(".ac-sidebar .logo, .ac-sidebar .sidebar-settings-nav")) {
        if (el.style.getPropertyValue("display") !== "none" || el.style.getPropertyPriority("display") !== "important") {
          el.style.setProperty("display", "none", "important");
        }
      }
      const rail = document.querySelector(".ac-sidebar");
      if (rail) {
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
      }
    } catch { /* rail-only chrome is best effort */ }
  };
  const report = () => {
    try {
      const root = document.documentElement;
      // The floating web top bar is intentionally restored below the native
      // Atlas chrome; keep the old single-topbar class off the document.
      root.classList.remove("atlas-native-shell");
      hideSidebarChrome();
      const name = (localStorage.getItem("stock_display_name") || localStorage.getItem("stock_auth_user") || "").trim();
      const authenticated = !!document.querySelector(".ac-topbar-user-btn") || !!localStorage.getItem("stock_auth_user");
      const state = {
        path: location.pathname + location.search,
        theme: root.getAttribute("data-theme") === "dark" ? "dark" : "light",
        name: name.slice(0, 120),
        role: (localStorage.getItem("stock_role") || "").trim().slice(0, 60),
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
  window.setInterval(report, 300);
  try {
    new MutationObserver(report).observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme"],
    });
  } catch { /* theme observer unavailable */ }
})();

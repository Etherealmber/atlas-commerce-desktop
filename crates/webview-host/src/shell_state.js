// Non-visual state reporter for the native Rust shell. It never creates DOM or
// touches credentials; the tab bar and menus are drawn by native_shell.rs.
(() => {
  let last = "";
  const report = () => {
    try {
      const root = document.documentElement;
      const name = (localStorage.getItem("stock_display_name") || localStorage.getItem("stock_auth_user") || "").trim();
      const authenticated = !!document.querySelector(".ac-topbar-user-btn") || !!localStorage.getItem("stock_auth_user");
      const state = {
        path: location.pathname + location.search,
        theme: root.getAttribute("data-theme") === "dark" ? "dark" : "light",
        name: name.slice(0, 120),
        role: (localStorage.getItem("stock_role") || "").trim().slice(0, 60),
        authenticated,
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
  window.setInterval(report, 300);
  try {
    new MutationObserver(report).observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme"],
    });
  } catch { /* theme observer unavailable */ }
})();

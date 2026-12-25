// Give the native Rust rail the full left edge: the web sidebar stays in the
// DOM for nav metadata only and must not reserve a second grid column.
(() => {
  try {
    const ensure = () => {
      const root = document.documentElement;
      if (!root) return;
      root.classList.add("atlas-native-sidebar");
      if (!document.head || document.getElementById("atlas-native-sidebar-style")) return;
      const style = document.createElement("style");
      style.id = "atlas-native-sidebar-style";
      style.textContent = `
html.atlas-native-sidebar body #root .layout,
html.atlas-native-sidebar body #root .layout.sidebar-collapsed:not(#native-layout-a):not(#native-layout-b) {
  --sidebar-w: 0px !important;
  grid-template-columns: minmax(0, 1fr) !important;
}
html.atlas-native-sidebar body #root .layout > aside.sidebar.ac-sidebar,
html.atlas-native-sidebar body #root .layout.sidebar-collapsed > aside.sidebar.ac-sidebar.is-collapsed:not(#rail-a):not(#rail-b) {
  display: none !important;
}
html.atlas-native-sidebar body #root .layout > .ac-main-column {
  grid-column: 1 !important;
}
html.atlas-native-sidebar body #root .mobile-nav-toggle {
  display: none !important;
}
html.atlas-native-sidebar body #root .ac-desktop-top-row:not(#native-topbar-a):not(#native-topbar-b),
html.atlas-native-sidebar body #root .ac-desktop-dock:not(#native-dock-a):not(#native-dock-b) {
  display: none !important;
}`;
      document.head.appendChild(style);
    };
    ensure();
    document.addEventListener("DOMContentLoaded", ensure);
    new MutationObserver(ensure).observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    });
  } catch { /* layout sync is best effort */ }
})();

// Short themed Atlas Commerce splash shown while the web core boots.
// It lives in the WebView viewport only: the native chrome stays interactive.
(() => {
  const OVERLAY_ID = "atlas-boot-screen";
  const started = Date.now();
  let dismissed = false;

  const mount = () => {
    if (dismissed || document.getElementById(OVERLAY_ID) || !document.body || !document.head) return;
    const mountedAt = Date.now();
    window.__atlasBootSplashMounted = true;
    const style = document.createElement("style");
    style.id = "atlas-boot-screen-style";
    style.textContent = `
      #atlas-boot-screen {
        position: fixed; inset: 0; z-index: 2147483646;
        display: flex; flex-direction: column; align-items: center; justify-content: center;
        gap: 14px; pointer-events: none;
        background: var(--atlas-bg-app, #f8fafc);
        color: var(--atlas-text-primary, #0f172a);
        font-family: var(--atlas-sans, "DM Sans", system-ui, sans-serif);
        transition: opacity .22s ease, visibility .22s ease;
      }
      html[data-theme="dark"] #atlas-boot-screen { background: #111113; color: #f4f4f5; }
      #atlas-boot-screen .atlas-boot-sun {
        width: 64px; height: 64px; display: block;
        animation: atlas-boot-spin 1.35s linear infinite;
        transform-origin: 50% 50%;
        will-change: transform;
      }
      #atlas-boot-screen .atlas-boot-sun svg { width: 100%; height: 100%; display: block; }
      #atlas-boot-screen .atlas-boot-name {
        font-size: 20px; line-height: 1.15; font-weight: 650; letter-spacing: -0.02em;
      }
      @keyframes atlas-boot-spin { to { transform: rotate(360deg); } }
      @media (prefers-reduced-motion: reduce) {
        #atlas-boot-screen .atlas-boot-sun { animation-duration: 3.2s; }
      }
    `;
    document.head.appendChild(style);

    const rays = Array.from({ length: 18 }, (_, index) => {
      const angle = (index * Math.PI * 2) / 18;
      const inner = index === 0 ? 0 : 64;
      const outer = index === 0 ? 122 : 112;
      const x1 = (126.5 + Math.cos(angle) * inner).toFixed(1);
      const y1 = (126.5 + Math.sin(angle) * inner).toFixed(1);
      const x2 = (126.5 + Math.cos(angle) * outer).toFixed(1);
      const y2 = (126.5 + Math.sin(angle) * outer).toFixed(1);
      return `<line x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}" />`;
    }).join("");

    const screen = document.createElement("div");
    screen.id = OVERLAY_ID;
    screen.setAttribute("role", "status");
    screen.setAttribute("aria-live", "polite");
    screen.setAttribute("aria-label", "Chargement d’Atlas Commerce");
    screen.innerHTML = `
      <div class="atlas-boot-sun" aria-hidden="true">
        <svg viewBox="0 0 253 253" fill="none" stroke="currentColor" stroke-width="11">
          ${rays}
        </svg>
      </div>
      <div class="atlas-boot-name">Atlas Commerce</div>
    `;
    document.body.appendChild(screen);

    const finish = () => {
      if (dismissed) return;
      dismissed = true;
      window.clearInterval(timer);
      screen.style.opacity = "0";
      screen.style.visibility = "hidden";
      window.setTimeout(() => {
        screen.remove();
        style.remove();
      }, 260);
    };
    const tick = () => {
      const root = document.getElementById("root");
      const ready = !!root && root.childElementCount > 0;
      const elapsed = Date.now() - mountedAt;
      if ((ready && elapsed >= 650) || Date.now() - started >= 6000) finish();
    };
    const timer = window.setInterval(tick, 80);
    tick();
  };

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", mount, { once: true });
  } else {
    mount();
  }
})();

# Desktop WebView status

On Windows and macOS the default packaged entry point is now the Wry WebView
shell when the installer/provisioned HTTPS server is configured. The
`atlas-commerce-desktop` binary delegates to the local `atlas://` shell, and the
verified bundle from merged web-core PR #361
(`44b34fbcc422d42fe2907a0736623f29aa05f560`) is committed at
`crates/webview-host/web-dist` and shipped beside the executable in the Windows
Inno/MSI installers and the macOS app bundle. `--egui`, deep-link handoff,
start-hidden, no HTTPS server, missing bundle or a WebView start error report an
explicit reason and use the existing egui/fastframe shell. Linux remains on the
compile-time gated egui 0.38/fastframe 0.20 fallback; the Linux
`atlas-commerce-webview-host` binary prints that fact and exits. The Linux
WebKitGTK helper for the isolated challenge window is not the application shell.

`atlas_core::web_dist` is a bounded resolver for a local Vite bundle. It
canonicalizes the root, serves `index.html` for client routes, returns real 404s
for missing assets, rejects traversal/encoded paths and the reserved IPC route,
sets MIME types and caps asset size. Its CSP is generated from each served
`index.html`: inline bootstrap script text is SHA-256-hashed into `script-src`
with no `'unsafe-inline'`, while `style-src` still needs inline style support.
`default-src 'self'`, `object-src 'none'`, `base-uri 'none'`, `frame-ancestors
'none'`, an explicit server origin in `connect-src` and only named font/network
exceptions are tested. The hashing has been exercised against the verified
GitHub bundle artifact for the pinned web commit.

The Wry shell (`crates/webview-host`) serves the bundle over `atlas://`, injects
`window.atlasDesktop`, and handles `POST /__atlas/ipc` on a dedicated Tokio
worker through a bounded channel. The UI loop only enqueues; requests have a
20-second timeout and shell shutdown cancels in-flight work with typed
`timeout`/`cancelled` errors. Slow-HTTP tests show a pending login does not delay
capabilities or session-status replies. `tests/auth_smoke.rs` mounts the real
bundle in a window on Windows CI and drives `window.atlasDesktop` through a
delayed login challenge, concurrent capabilities/session-status reads, OTP
verification, token-free authenticated session status and logout; the mock HTTP
server and in-memory vault are test-only and smoke stdout/stderr plus browser
storage are checked for credential/OTP leakage. `windows-webview-launch-smoke.ps1`
also checks that the packaged binary opens the visible WebView shell when an
HTTPS server is configured. Packaging uploads the host binary separately and
now includes web-dist in the Windows/macOS artifacts.

The pinned frontend does **not** call `window.atlasDesktop` yet, so the
production `Login.tsx` flow, `live_login_ipc` and real end-to-end production
login/OTP/session/logout are not claimed. The exact small frontend change is
twofold: in `web/atlas-commerce/src/pages/Login.tsx` the desktop branch of
password login and OTP verification must call
`window.atlasDesktop.login(username, password)` and
`window.atlasDesktop.verifyOtp(code)`, handle the `otp_required` error and
render the token-free `SessionState` instead of calling `afterToken` (which
persists `stock_auth_token` and expects `/api/auth/me` via bearer auth). In
addition, authenticated API calls must be routed through a Rust-managed token
proxy or equivalent session abstraction, because the bridge intentionally never
returns the raw token to JavaScript. Until those web-core changes are merged,
`IntegrationReadiness::CURRENT.web_dist_mounted` is true only for Windows/macOS
builds covered by the default-shell launch smoke, stays false on Linux, and
`live_login_ipc` remains false. See [DEVICE-OFFLINE-STATUS.md](DEVICE-OFFLINE-STATUS.md).

# Desktop WebView status

On Windows and macOS the default packaged entry point is the Wry WebView shell
when the installer/provisioned HTTPS server is configured. The
`atlas-commerce-desktop` binary delegates to the local `atlas://` shell. The
verified bundle is rebuilt from merged web-core PR #365 at
`2d13e5fa609a0f6c1b7c8ffd1c27d5dd34386c3a`, committed at
`crates/webview-host/web-dist`, and shipped beside the executable in the
Windows Inno/MSI installers and the macOS app bundle. `--egui`, deep-link
handoff, start-hidden, no HTTPS server, missing bundle or a WebView start error
report an explicit reason and use the existing egui/fastframe shell. Linux
remains on the compile-time gated egui 0.38/fastframe 0.20 fallback; the Linux
`atlas-commerce-webview-host` binary prints that fact and exits. The Linux
WebKitGTK helper for the isolated challenge window is not the application
shell.

`atlas_core::web_dist` is a bounded resolver for a local Vite bundle. It
canonicalizes the root, serves `index.html` for client routes, returns real 404s
for missing assets, rejects traversal/encoded paths and the reserved IPC/proxy
routes, sets MIME types and caps asset size. Its CSP is generated from each
served `index.html`: inline bootstrap script text is SHA-256-hashed into
`script-src` with no `'unsafe-inline'`, while `style-src` still needs inline
style support. `default-src 'self'`, `object-src 'none'`, `base-uri 'none'`,
`frame-ancestors 'none'`, an explicit server origin in `connect-src` and only
named font/network exceptions are tested. The hashing was exercised against
the freshly built merged bundle.

The Wry shell (`crates/webview-host`) serves the bundle over `atlas://`, injects
`window.atlasDesktop`, and handles `POST /__atlas/ipc` on a dedicated Tokio
worker. It also exposes `window.atlasDesktop.apiRequest` through
`POST /__atlas/api`, and forwards other same-origin `/api/*` fetches at the
custom-scheme layer. The UI loop only enqueues; requests have a 20-second
timeout and shell shutdown cancels in-flight work. Rust ignores the JS
Authorization header, injects the vault-backed token only inside Rust, strips
token fields from JSON responses, refuses direct proxy access to token-issuing
auth/demo endpoints, and bounds path/header/body sizes. Slow-HTTP tests show a
pending login does not delay capabilities or session-status replies. Streaming
SSE responses are refused explicitly (`501 desktop_streaming_unsupported`)
rather than buffered; the JSON wrapper rejects binary payloads (`415
desktop_binary_unsupported`) while direct `/api/*` preserves raw binary bytes.
Upstream error statuses pass through; oversized requests are rejected (413)
before upstream and oversized responses return `502 desktop_proxy_unavailable`.

Proxy transport failures flip the preload's `navigator.onLine` and emit real
`online`/`offline` events, activating the existing OfflineBanner and web
offline queue; the vault session remains readable and the next successful API
response restores online state. The smoke covers both failure/recovery paths.
The injected desktop chrome adds a browser-style tab strip, quick actions and
profile menu, plus a local "Atlas Desktop" card inside `/settings`. The card
calls the closed `POST /__atlas/settings` endpoint for update check, silent
install, auto-download, automatic silent updates and login-item autostart.
Smoke settings are disposable and network-disabled so no update is downloaded
or installed by tests. The PowerShell installer process adapter lives in
`scripts/windows-installer-engine.ps1`; packaging's Inno upgrade and mixed
MSI/Inno tests use it, while the native installers and runtime updater helper
stay unchanged. Rust `LocalStore` business data is still not mounted into the
Wry shell (web offline cache/queue is IndexedDB).

The wired web adapter (`desktopBridge.ts` plus `auth.ts`, `Login.tsx`, `api.ts`
and `App.tsx`) restores a token-free session from the host-injected bootstrap,
sends real Login form password/OTP steps through `window.atlasDesktop.login` /
`verifyOtp`, routes JSON API calls through `apiRequest`, and awaits bridge
logout before clearing local UI state. `stock_auth_token` is not written or
read in desktop mode.

`tests/auth_smoke.rs` mounts the real bundle on Windows and macOS CI, drives the
actual login form → OTP form → authenticated
Shell → account-menu logout → login screen, and uses a mock HTTP server plus an
in-memory vault. It asserts one bridge login, one OTP verification, a
real-token `/api/auth/me` through the proxy, a real-token server logout, zero
`stock_auth_token` storage writes, no password/OTP/sentinel in browser storage
or smoke output, and one vault save plus one removal. This is a mock-server
proof, not a production backend login claim. `windows-webview-launch-smoke.ps1`
also checks that the packaged binary opens the visible WebView shell when an
HTTPS server is configured. The smoke also checks proxy error-status forwarding,
binary direct bytes, the JSON binary/streaming guards, and oversized-request
rejection on both routes. Packaging includes web-dist in Windows/macOS
artifacts.

`IntegrationReadiness::CURRENT` sets both `web_dist_mounted` and
`live_login_ipc` true only on Windows/macOS builds covered by that real
frontend smoke; both stay false on Linux. Deep-link and start-hidden launches
remain an explicit logged egui fallback rather than a Wry implementation, with
dedicated `startup_handoff_tests` covering the fallback reasons and log lines.
Windows owner-only DACL enforcement remains the documented fail-closed typed
`Unsupported` path in `private_sqlite_file`; `LocalStore`'s credential-key
denylist is unchanged and remains only a limited accidental-misuse safeguard.
See [DEVICE-OFFLINE-STATUS.md](DEVICE-OFFLINE-STATUS.md).

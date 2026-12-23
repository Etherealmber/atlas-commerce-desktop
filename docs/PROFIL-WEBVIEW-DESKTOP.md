# Desktop WebView status

The default application still runs the egui/fastframe frontend. The web source is
pinned at `44b34fbcc422d42fe2907a0736623f29aa05f560`, the merged web-core PR #361
(demo-login retries and unified row actions). The Linux WebKitGTK helper for the
isolated challenge window remains; it is not the application shell.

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

The opt-in `atlas-commerce-webview-host` binary (Windows/macOS Wry) serves the
bundle over `atlas://`, injects `window.atlasDesktop`, and handles
`POST /__atlas/ipc` on a dedicated Tokio worker through a bounded channel. The
UI loop only enqueues; requests have a 20-second timeout and shell shutdown
cancels in-flight work with typed `timeout`/`cancelled` errors. Slow-HTTP tests
show a pending login does not delay capabilities or session-status replies. It
is not wired into the main packaged entry point and is not embedded in the
Windows/Linux installers. Packaging builds it, smoke-checks `--help` and uploads
it with the desktop binary as `packaging-*-binaries` artifacts.

Linux is an explicit compile-time gate: Wry's GTK/WebKit2GTK 4.1 backend is not
installed in the current CI and CodeQL Linux environments (the repository only
installs WebKitGTK 6.0 for the existing helper), so the Linux host binary prints
that it is unavailable and exits rather than silently falling back. The egui
fallback remains available there.

`desktop_ipc_contract` protocol v2 defines typed operations (capabilities, login,
OTP verification, session status, logout), a token-free session projection and
allowlisted errors. `atlas-webview-host` implements the stateful Rust side with
vault-backed session persistence and mock-HTTP tests. The pinned frontend does
not yet call `window.atlasDesktop`; no real frontend login/OTP round trip or
per-engine CSP behavior has been verified end to end.
`IntegrationReadiness::CURRENT` therefore keeps `web_dist_mounted` and
`live_login_ipc` false. See [DEVICE-OFFLINE-STATUS.md](DEVICE-OFFLINE-STATUS.md).

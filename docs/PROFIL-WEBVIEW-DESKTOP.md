# Desktop WebView status

The default application still runs the egui frontend. The web source stays
pinned at `web/atlas-commerce` (its main demo-login/UI-rules PR is not merged)
and has no tracked `dist/` directory. A Linux WebKitGTK helper for the isolated
challenge window remains; it is not the application shell.

This slice adds `atlas_core::web_dist`, a bounded resolver for a local Vite
bundle: it canonicalizes the root, serves `index.html` for client routes,
returns real 404s for missing assets, rejects traversal/encoded paths and the
reserved IPC route, sets MIME types, caps asset size and provides an explicit
CSP. Unit tests cover those rules. The opt-in
`atlas-commerce-webview-host` binary (Windows/macOS Wry) serves `dist/client`
over the `atlas://` custom scheme, injects `window.atlasDesktop`, and forwards
`POST /__atlas/ipc` to the typed Rust bridge. It is not wired into the main
packaged entry point, has no Linux host, and was not packaged or exercised
against a packaged release. Manual developer verification can point it at a
GitHub verified web artifact; no end-to-end production login is claimed.

`desktop_ipc_contract` protocol v2 now defines real typed operations
(capabilities, login, OTP verification, session status, logout), a
token-free session projection and allowlisted errors. `atlas-webview-host`
implements the stateful Rust side with OS-vault session persistence and
mock-HTTP tests; the pinned frontend does not yet call it.
`IntegrationReadiness::CURRENT` therefore keeps `web_dist_mounted` and
`live_login_ipc` false. See [DEVICE-OFFLINE-STATUS.md](DEVICE-OFFLINE-STATUS.md).

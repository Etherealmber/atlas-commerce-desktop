# Atlas Commerce Desktop

Windows desktop host for **Atlas Commerce** — stock, invoicing, cash, purchasing and
team management in a native Rust window with the Atlas web core rendered inside a
WebView2 shell.

![Atlas Commerce desktop shell with the native Rust sidebar](docs/screenshots/windows-shell-products.png)

## Windows preview

- **Version:** `0.1.0-alpha.1` (prerelease)
- **Platform:** Windows 10/11 x64 with WebView2
- **Web core:** `0.9.7-beta`, synced from the `Etherealmber/atlas-commerce` release
- **Shell:** Rust + Wry/WebView2, custom `atlas://` origin

### What is the desktop app?

| Area | What the desktop adds |
| --- | --- |
| Native chrome | Frameless top bar, tabs, window controls and a **Rust-owned sidebar** |
| Account | Native profile menu with avatar, role, language, clipboard, cookie preferences and confirmed logout |
| Notifications | Rust fetches `/api/nav-badges` and `/api/alerts` through the desktop proxy and paints the notification menu itself |
| Session safety | Login/OTP/logout run through the typed Rust bridge; the token stays in the OS credential vault and is never written to `localStorage` |
| Offline behavior | The Rust proxy reports connection loss, the web core shows its offline state and queued work is owned by the web core |
| Sync | Web-core release artifacts are consumed into the desktop bundle by the `consume-web-core` workflow |

The native sidebar is populated from the web core's visible navigation and stays
synchronized with tabs and routes. The web sidebar is hidden only under the native
shell marker so the browser experience remains unchanged.

### Login

<img src="docs/screenshots/windows-login-minimal.png" alt="Minimal native title bar on the Atlas login page" width="900" />

The login and other public auth screens keep a minimal native title bar: brand
mark, language globe and window controls. The language picker opens the native
language menu, so it is reachable without scrolling.

### Account menu

<img src="docs/screenshots/windows-account-menu.png" alt="Native Atlas account menu" width="320" />

The account menu mirrors the Atlas web account options. Logout asks for
confirmation before clearing the vault session.

## Build on Windows

Requirements:

- Windows 10/11 with the **WebView2 Runtime** installed
- Rust toolchain from `rust-toolchain.toml`
- Visual Studio Build Tools with the C++ desktop workload
- Git Bash or PowerShell for the helper scripts

```powershell
git clone https://github.com/Etherealmber/atlas-commerce-desktop.git
cd atlas-commerce-desktop
cargo check --workspace --all-targets
cargo run -p atlas-commerce-desktop
```

### Verification

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p atlas-webview-host
cargo test --workspace
cargo test --workspace --doc
```

The live auth smoke test is opt-in and uses an in-memory vault and a local fixture
server; no production account is required:

```powershell
$env:ATLAS_WEBVIEW_AUTH_SMOKE = '1'
cargo test -p atlas-webview-host --test auth_smoke -- --nocapture
```

Packaging and installer details live in [PACKAGING.md](PACKAGING.md). The Windows
installer supports x64 and ARM64; the release workflow publishes installers only
after the quality and test jobs pass.

## Web-core sync

The web UI is maintained in the separate
[`Etherealmber/atlas-commerce`](https://github.com/Etherealmber/atlas-commerce)
repository. Its release workflow publishes a durable `web-core-latest` asset
(`manifest.json`, `web-core-dist.zip`, checksums). The desktop repository consumes
that verified artifact through `.github/workflows/consume-web-core.yml`.

The checked-in `crates/webview-host/web-dist` directory is therefore a build
artifact, not web source. Do not hand-edit it. Browser fallbacks and the native
desktop contract are kept explicit in the web core; the desktop host never
transpiles JavaScript to Rust.

## Architecture

```text
Tao window
├── AtlasNativeShellTabs   native top bar (tabs, actions, profile, window controls)
├── AtlasNativeSidebar     native route rail, DPI-aware bounds and theme palette
└── Wry WebView2           Atlas web core at atlas://localhost
    ├── Rust typed IPC     login / OTP / session
    ├── Rust API proxy     /api/* with token injected only in Rust
    ├── avatar bridge      non-secret profile image to native badge
    └── sidebar bridge     native-rail layout + route metadata
```

Responsive native menus close on app deactivation. In-app popovers close on window
blur/minimize, route changes and visibility changes; Escape and outside click are
also handled. WebView2 theme and background follow the shell's Atlas light/dark
palette, and native border widths scale with the monitor DPI.

## Resource behavior

- Shell state polling runs at 1 s, pauses while hidden and reacts to route/theme/profile events.
- Avatar sync runs at 1.5 s and only rasterizes when the avatar changes.
- WebView2 is hidden and switched to low memory usage while minimized, tray-hidden or unfocused; it returns to normal usage when focused/restored.
- WebView2 GPU flags remain explicit for smooth rendering on Windows; see the host diagnostics when profiling on a specific GPU.

## Current limitations

- **Windows only.** Linux and macOS builds are not supported for this prerelease. The legacy egui/Linux and macOS host code paths are not release targets.
- The desktop build currently embeds the verified web-core release bundle. Fetching the bundle from GitHub at runtime is an architecture follow-up; it must not regress offline startup or signature/checksum verification.
- The native top bar surfaces route actions through the compatibility reader for `.top-page-actions`; the full `atlas-native-state`/`atlas-native-invoke` contract is still needed from the web core to remove DOM metadata extraction and expose conditional actions currently inside web menus.
- Full native port of every web Settings section remains tracked through the web-core contract; the current Settings page is the single authoritative surface and opens through the native sidebar.
- Local SQLite storage is an experimental device-only primitive; do not store credentials or production data in it. See [device-only status and threat model](docs/DEVICE-OFFLINE-STATUS.md).

## Security

Never store passwords, OTPs, tokens or vault keys in `localStorage` or the local
store. Production desktop sessions live only in the operating system credential
vault. Do not log credentials or raw tokens in diagnostics.

## License

See [LICENSE](LICENSE) and the provenance notes in
[crates/auth-core/UPSTREAM.md](crates/auth-core/UPSTREAM.md).

# Atlas Commerce Desktop

A Rust desktop client for Atlas Commerce on Windows, macOS and Linux. The
Windows and macOS builds run the Atlas web core in a Rust Wry WebView shell;
Linux keeps the egui fallback. The web core is maintained in its own repository
and delivered here as the compiled `crates/webview-host/web-dist` bundle.

## Current status

The local SQLite storage primitive is experimental, unencrypted and not wired
into the application. Offline CRUD, synchronization, database backup and the
embedded web interface are not implemented. UI parity with the web has not been
verified. See [device-only status and threat model](docs/DEVICE-OFFLINE-STATUS.md).
Existing session credentials continue to use the operating system credential
vault where supported; do not store secrets in the local SQLite database.

## Source checkout

```sh
git clone https://github.com/Etherealmber/atlas-commerce-desktop.git
cd atlas-commerce-desktop
```

The web UI is maintained in the separate `Etherealmber/atlas-commerce` web core
repository and delivered here as the compiled `crates/webview-host/web-dist`
bundle. Web source is not vendored in this repository.

## Build and verification

Install the pinned Rust toolchain in `rust-toolchain.toml` and the GUI system
dependencies for your platform. Linux builds require GTK/WebKitGTK, D-Bus,
Wayland and X11 development libraries. Then run:

```sh
cargo check --workspace --all-targets
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p atlas-core local_store
cargo run -p atlas-commerce-desktop
```

Packaging details are in [PACKAGING.md](PACKAGING.md). Build and screenshot
workflows do not establish end-to-end offline behavior or web visual parity.

## Security and data

Do not use the experimental local store for secrets or production data: it
currently has neither encryption nor enforced private file permissions.
Backups, restoration, key recovery and a server-side sync contract remain to be
designed and verified. Do not assume that a lost response means a write failed.

## License

See [LICENSE](LICENSE) and the provenance notes in
[crates/auth-core/UPSTREAM.md](crates/auth-core/UPSTREAM.md).

# Atlas Commerce Desktop

A Rust desktop client for Atlas Commerce on Windows, macOS and Linux. The
current application uses egui and connects to a configured Atlas server. The
web application is included as a pinned Git submodule for future integration; it
is not yet the running desktop interface.

## Current status

The local SQLite storage primitive is experimental, unencrypted and not wired
into the application. Offline CRUD, synchronization, database backup and the
embedded web interface are not implemented. UI parity with the web has not been
verified. See [device-only status and threat model](docs/DEVICE-OFFLINE-STATUS.md).
Existing session credentials continue to use the operating system credential
vault where supported; do not store secrets in the local SQLite database.

## Source checkout

```sh
git clone --recurse-submodules https://github.com/Etherealmber/atlas-commerce-desktop.git
cd atlas-commerce-desktop
# For an existing checkout:
git submodule update --init --recursive
```

The web repository is pinned at `web/atlas-commerce` to commit
`552de7acf7ca491c8cbc7f791afb03bcac668551`. It is a source reference, not a
bundled or audited offline frontend. No web assets are loaded by the desktop
from this submodule today.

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

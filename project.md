# Project overview

The desktop repository contains the Rust application and the compiled web core
bundle at `crates/webview-host/web-dist`. The web source lives in the separate
`Etherealmber/atlas-commerce` repository and is not vendored here. The local
SQLite module is an experimental, plaintext storage
primitive, not an operational offline mode.

See [README.md](README.md) for build commands and
[docs/DEVICE-OFFLINE-STATUS.md](docs/DEVICE-OFFLINE-STATUS.md) for the threat
model, integration boundaries and verification matrix.

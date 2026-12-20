# Project overview

The desktop repository contains the Rust application and the pinned web source
submodule at `web/atlas-commerce`. The desktop currently runs the egui client;
the web UI is not embedded. The local SQLite module is an experimental,
plaintext storage primitive, not an operational offline mode.

See [README.md](README.md) for build commands and
[docs/DEVICE-OFFLINE-STATUS.md](docs/DEVICE-OFFLINE-STATUS.md) for the threat
model, integration boundaries and verification matrix.

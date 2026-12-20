# Desktop rewrite status

The application currently runs the existing Rust/egui interface. The web source
is pinned as a submodule but is not packaged or embedded. Visual and behavioral
parity has not been established. Native authentication building blocks remain
partially integrated; do not assume every v3 flow or server capability is
available or deployed.

The SQLite foundation is experimental, plaintext and disconnected from the
application. Offline startup, domain CRUD, secure file handling, backup and
synchronization are not complete. See [DEVICE-OFFLINE-STATUS.md](DEVICE-OFFLINE-STATUS.md)
for the threat model and verification matrix.

Existing remote writes must not be automatically retried after an uncertain
outcome. Inventory transfer and cash-shift concurrency require server-side
atomicity and idempotency guarantees before they can be safely replayed.

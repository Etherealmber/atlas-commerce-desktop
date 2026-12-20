# Device-only transition: implementation status

The existing egui application remains the running application. The SQLite
primitive in `atlas_core::local_store` is not connected to app startup, CRUD,
IPC, vault, or a synchronization worker. It must not be treated as a finished
offline mode or used to claim web parity.

## Delivered foundation

- SQLite schema v1 is migrated in a transaction at open, not on reads.
  Unknown newer schemas are rejected. No example data is inserted.
- Record changes and append-only mutation journal entries commit atomically;
  expected revisions reject conflicting local edits. Deletions are tombstones.
- Journal entries have stable UUID keys and bounded ordered pagination. This
  does not imply that the remote service supports idempotency or replay.
- This database is **not encrypted**. It is not an encrypted vault and must not
  hold credentials. Before product use, implement file permissions, a threat
  model, secure backup/restore, and a key-management/encryption design. Existing
  OS credential-vault behavior is unchanged.

## Remaining integration and decisions

1. Pin and package the web source and its built assets, audit all external
   requests and offline dependencies, implement secure custom-scheme routing
   and a narrowly scoped typed IPC bridge for each supported platform. Preserve
   native authentication and prevent untrusted navigation from invoking IPC.
2. Define typed local domain models, validation and migrations for products,
   clients, invoices, settings, roles, and financial invariants. Connect CRUD
   and app startup, with no demo data by default. Avoid enabling unimplemented
   flows as if they were functional.
3. Establish a real sync contract: server-supported idempotency, durable
   change cursor, conflict semantics, authorization, rate limits and error
   handling. The journal is not yet an outbox state machine: acknowledgements,
   retries, backoff, conflicts and multi-account/server isolation are missing.
   Do not replay writes against existing endpoints without that contract.
4. Implement secure, consistent online/offline database backup and restore,
   including SQLite transaction consistency and encrypted credential exclusion.
5. Add connection and conflict controls to the actual web frontend and verify
   web asset provenance, both themes, DPI, accessibility and screenshots.

## End-to-end test matrix

| Scenario | Status | Required evidence |
| --- | --- | --- |
| Cold boot with network unavailable and no server | Not implemented | App launches; no network probes; usable empty workspace |
| Offline create/edit/delete: products, clients, invoices, settings | Not implemented | UI/API validation, atomic record + journal, financial invariants |
| Restart after edits/deletion | Partial primitive test only | Full app preserves all records, tombstones and journal |
| Reconnect and replay with backoff/idempotency | Not implemented | Server-backed contract tests, duplicate and crash/retry cases |
| Conflict detection and resolution | Local revision check only | Remote conflicts presented and resolved without silent data loss |
| Backup and restore | Not implemented | Consistent backup, restore into clean app, integrity and permissions checks |
| Embedded frontend offline, all platforms | Not implemented | Windows, macOS, Linux packaged cold boot and no external dependencies |
| UI parity in light/dark and scroll slices | Not measured | Reference-based screenshot and interaction comparisons |

## Verification commands

Run with the repository's pinned Rust toolchain and platform GUI dependencies:

```sh
cargo check --workspace --all-targets
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p atlas-core local_store
```

The platform matrix also needs the packaging and visual-fixtures workflows;
these commands alone do not validate WebView routing, real backend sync or UI
parity.

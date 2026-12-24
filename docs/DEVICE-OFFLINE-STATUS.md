# Device-only transition: implementation status

The existing egui application remains the running application. The SQLite
primitive in `atlas_core::local_store` is not connected to app startup, CRUD,
IPC, vault, or a synchronization worker. It must not be treated as a finished
offline mode or used to claim web parity.

## Delivered foundation

- SQLite schema v1 is migrated in a transaction at open, not on reads.
  Unknown newer schemas are rejected. No example data is inserted.
- A minimal typed product draft validates a nonempty name, nonnegative integer
  minor-unit price and uppercase three-letter currency. Typed create, read,
  update and tombstone operations use the local journal and revision checks;
  they are not wired to UI, server models, inventory, or complete domain validation.
- A minimal typed client draft supports the same local CRUD and tombstone
  operations with name validation. Contact details, account relationships,
  server mappings and complete domain validation are not implemented.
- An isolated, strictly typed display-preferences draft supports theme,
  language and reduced-motion fields with revision-checked writes and
  tombstones. It is not connected to live settings, roles, permissions or sync.
- Record changes and append-only mutation journal entries commit atomically;
  expected revisions reject conflicting local edits. Deletions are tombstones.
- Journal entries have stable UUID keys and bounded ordered pagination. This
  does not imply that the remote service supports idempotency or replay.
- This database is **not encrypted**. It is not an encrypted vault and must not
  hold credentials. Before product use, implement file permissions, a threat
  model, secure backup/restore, and a key-management/encryption design. Existing
  OS credential-vault behavior is unchanged.

## UI parity strategy

The target is the exact pinned `web/atlas-commerce` React + Vite `dist/` bundle
rendered in a Rust WebView shell, not a native rewrite of web buttons, settings,
tokens or menus. Rust provides the backend and typed IPC, vault, storage, sync
and OS integration. Local packaged assets, a restricted origin and CSP, and a
validated IPC boundary are prerequisites. This slice adds a bounded local
bundle resolver (`atlas_core::web_dist`) and promotes the Wry host to the
default packaged entry point on Windows and macOS when an HTTPS server is
configured. The `atlas-commerce-desktop` binary now delegates to the Wry shell
there; `--egui`, deep-link handoff, start-hidden, missing HTTPS server, missing
bundle or a WebView start failure all report an explicit reason and use the
egui/fastframe fallback instead. Linux stays egui at compile time: Wry's
GTK/WebKit2GTK 4.1 backend is not installed across the current CI and CodeQL
Linux setup, so the Linux host binary prints that fact and exits rather than
faking a WebView. The web submodule and the committed
`crates/webview-host/web-dist` resources are the verified bundle for merged
web-core PR #365 at `2d13e5fa609a0f6c1b7c8ffd1c27d5dd34386c3a`. Using the same
bundle is intended to preserve UI behavior, not evidence of 100% parity until
packaged platform behavior and interactions are measured. The existing egui
application remains the fallback.

`desktop_ipc_contract` protocol v2 defines typed capability, login, OTP,
session-status and logout requests plus a bounded response projection with an
allowlisted error vocabulary. No response carries a token, and request Debug
output redacts the password. Errors include explicit `timeout` and `cancelled`
classes. `atlas-webview-host` adds a stateful Rust bridge that calls the API
login endpoint, persists only a successful session in the OS vault, exposes
anonymous/authenticated state and clears both on logout. The custom-scheme
handler only copies request bodies and enqueues work on dedicated Tokio worker
threads; HTTP and vault calls never run on the WebView UI loop. Each request is
bounded by a 20-second timeout, is cancelled with a typed response when the
shell shuts down, and slow-login tests prove concurrent capabilities/session-
status responses remain timely. Unit tests use a local mock HTTP server and an
in-memory vault; the Linux OS-vault fixture exercises snapshot-key storage
through the real Secret Service. The Wry host serves local assets with a
per-index CSP whose `script-src` uses exact SHA-256 hashes of inline bootstrap
scripts and no `'unsafe-inline'`; `style-src` still permits inline style
attributes.

The merged web adapter (`src/lib/desktopBridge.ts` plus wiring in `auth.ts`,
`Login.tsx`, `api.ts` and `App.tsx`) restores a token-free desktop session from
the host bootstrap, calls `window.atlasDesktop.login` / `verifyOtp` from the
real Login screen, persists only non-secret profile fields, routes JSON API
requests through `window.atlasDesktop.apiRequest`, and awaits
`window.atlasDesktop.logout()` before clearing local UI state and navigating
to `/login`. `stock_auth_token` is never written in desktop mode; a legacy
web token is removed on startup. Other same-origin `/api/*` fetches are also
forwarded at the custom-scheme layer. Rust ignores any JS-supplied
Authorization header, injects the vault-held bearer token only inside Rust,
strips `token` / `access_token` / `refresh_token` fields from JSON responses,
and refuses direct proxy access to the token-issuing login, OTP, link, role
refresh, WebAuthn verification and demo-start endpoints. The proxy is limited
to `/api/` paths, an allowlist of request/response headers, 16 KiB paths,
32 MiB request bodies and 64 MiB response bodies. Streaming responses
(`text/event-stream`) are refused explicitly with
`501 desktop_streaming_unsupported` rather than buffered forever. The JSON
`apiRequest` wrapper rejects binary responses with
`415 desktop_binary_unsupported` (the direct `/api/*` route preserves raw binary
bytes exactly). Upstream error statuses pass through unchanged; oversized
requests are rejected with `413` before reaching upstream and oversized
responses become `502 desktop_proxy_unavailable`. The real-frontend smoke
now checks error-status forwarding, raw binary bytes via direct fetch, the
binary/streaming guards via `apiRequest`, and a 33 MiB request rejected on
both routes without reaching the mock server.

The preload also mirrors proxy transport failures (and timeout/cancel errors)
into `navigator.onLine` plus real `online`/`offline` events. That turns the
existing OfflineBanner and the web's `isOnline()` gate (including its queued
inventory operations) into working desktop offline indicators. A failed API
call returns `desktop_proxy_unavailable`, the next successful API call restores
online state, and the vault-backed session remains readable while offline.
The real-frontend smoke exercises failure and recovery through both
`apiRequest` and direct `/api/*`. The web frontend's local business cache and
offline queue remain IndexedDB-based; Rust `LocalStore` is still not mounted
into the Wry shell, so local SQLite business reads are not part of this proof.

Desktop-owned chrome is injected by `DESKTOP_CHROME_SCRIPT`: a compact top tab
strip with per-tab close, new-tab, home/settings/reload quick actions and
profile/account menus, replacing neither the web routes nor the token-free
session model. On `/settings` it adds an "Atlas Desktop" card backed by the
closed `POST /__atlas/settings` endpoint. The card supports update check,
silent install, auto-download, automatic silent updates, and login-item
autostart. Host settings reuse `atlas_core::Settings` (including the new
`update_auto_silent` opt-in), the signed/checksummed `fastframe-update`
pipeline and `fastframe-autostart`; smoke mode uses a disposable settings file
with network updates disabled, so tests exercise the state/toggles and never
download or install anything.

Windows installer test execution now goes through
`scripts/windows-installer-engine.ps1`: a PowerShell process adapter with
uniform silent Inno/MSI arguments, timeout and exit-code checks, and an
interactive terminal progress animation. Packaging's real Inno upgrade and
mixed MSI/Inno tests call it, and the engine self-test runs before them. The
shipped native installers and the runtime updater helper are unchanged.

The `--smoke-auth` integration test now drives the real rendered Login form:
it fills the username/password fields, waits for the OTP form, fills the code,
reaches the authenticated Shell, triggers the account-menu logout and confirms
the login screen reappears. It uses a mock HTTP server and an in-memory
`SessionVault`; the mock asserts one bridge login, one bridge OTP verification,
an authenticated `/api/auth/me` through the proxy and a real-token server
logout, with no sentinel marker crossing upstream. The smoke also monitors
`Storage.setItem` for `stock_auth_token` (zero writes), scans browser storage
for password/OTP/sentinel, checks Rust smoke stdout/stderr for raw token,
password and OTP, and checks the in-memory vault saw exactly one save and one
remove. It runs locally and passed on both the Windows and macOS CI runners.
This verifies the mock-server path only: no production
backend login, real production OTP delivery, signed release installer, or
per-engine CSP attack suite is claimed.

`IntegrationReadiness::CURRENT` sets both `web_dist_mounted` and
`live_login_ipc` true only for Windows/macOS builds, where the default packaged
launch and real mounted-frontend smoke are covered; both stay false on the
Linux compile-time gate. `private_sqlite_file` Windows ACL enforcement is still
the documented fail-closed typed `Unsupported` path (needs Win32 reparse-point,
token-SID, `SetEntriesInAclW` and protected-DACL handling reviewed on a Windows
runner); deep-link and start-hidden launches still use the explicit logged egui
fallback, with dedicated `startup_handoff_tests` covering the reason precedence
and log lines. The verified bundle is committed at `crates/webview-host/web-dist`
and the Windows Inno/MSI installers and macOS app bundle copy it beside the
executable; packaging uploads the host binary separately and keeps Linux on the
egui path.
## Storage threat model and encryption boundary

The current SQLite database contains plaintext business records and journal
snapshots, potentially including names, addresses, invoice details and stock
levels. It is unsuitable for production or shared machines. SQLite rollback
journals, temporary files, backups and filesystem snapshots may contain the
same information. Deleting a record or encrypting only the main file later
cannot reliably erase previous plaintext copies. Local OS administrators, other
processes running as the same user, malware, and unencrypted backups are outside
the protection offered by a file permission check alone.

Before exposing this store, require an app-owned private directory and
platform-specific verification of ownership, symlinks/reparse points and ACLs,
including the database and sidecars. Fail closed if protection cannot be
established; do not rely on a process-wide umask or a best-effort chmod. The
current `LocalStore::open` does **not** enforce those guarantees.

An isolated `private_sqlite_file` helper on Linux and macOS can exclusively
create empty, fixed-name files with mode 0600 relative to a caller-provided
directory handle after checking owner and mode 0700. It uses descriptor-relative
creation and refuses existing entries. On macOS it also rejects extended ACLs
on the directory and created file; Windows remains unsupported. The exact Win32
constraint is documented in `private_sqlite_file`: owner-only DACL work needs
`CreateFileW` reparse flags, `GetTokenInformation(TokenUser)`, an explicit
`SetEntriesInAclW` DACL with inheritance removed and
`SetSecurityInfo(PROTECTED_DACL_SECURITY_INFORMATION)`; no reviewed helper is
present and the Windows CI test asserts the typed `Unsupported` path. It does not
open or validate the directory path, is not used by `LocalStore`, and does not
control SQLite-created journal/WAL/shared-memory files. An isolated test checks
that pre-existing symlinks and hard links at each fixed name are rejected without
modifying their target; it does not test SQLite's creation or recovery lifecycle.
A Unix-only test harness now creates a private empty main file, checks that
sidecar names are absent, opens an isolated test store, and observes WAL, SHM
and rollback-journal files during transactions. It also rejects pre-existing
names and symlinks before opening. The test exclusively owns its temporary
folder: its path-based check/open sequence is raceable and is **not** a secure
startup mechanism or a VFS. It neither secures real sidecars nor verifies crash
recovery. Never precreate sidecars for a live SQLite database. This does not
satisfy cross-platform protection or make plaintext data safe.

A production encryption design must use authenticated encryption with keys
created on-device and wrapped by the existing OS credential vault, never stored
in SQLite, journal records, backup files, logs or IPC responses. Evaluate an
actively maintained encrypted SQLite implementation and its handling of WAL,
rollback journals, temporary files and backups on all three platforms before
choosing it. Define key rotation, recovery when the vault is unavailable,
account/server isolation, integrity verification and restore to a new device.
Do not silently fall back to plaintext, a hardcoded key, or an in-memory vault.
Encrypted backups need explicit user-controlled recovery material; credentials
and OS-vault entries remain excluded. The isolated envelope, a narrow OS-vault
snapshot-key slot, local rotation/re-encryption primitives and a rotation/
tamper/wrong-key/restore test exist below; automatic rotation scheduling,
recovery when the vault is unavailable, full-store encryption and application
wiring remain unimplemented.

`encrypted_snapshot` seals only the already allowlisted display-preferences
snapshot bytes in a bounded, versioned XChaCha20-Poly1305 envelope. The header
is authenticated, every seal generates a fresh 24-byte nonce, and the
`SnapshotKey` cannot be serialized, cloned or read through its fields and is
zeroized on drop. A Linux/macOS helper can exclusively create the fixed-name
`atlas-preferences.atlasenc` file with mode 0600 beside an already-open 0700
directory; it uses `openat(O_EXCL|O_NOFOLLOW)`, rejects existing paths and on
macOS rejects extended ACLs. Windows still returns `Unsupported`; no Windows
ACL enforcement exists. `vault::load_or_create_snapshot_key` now creates a
random 32-byte key and stores its hex form under a hashed slot label in the OS
credential vault; it returns an opaque, zeroizing `SnapshotKey`, verifies the
write by reading it back, and has matching rotate and remove operations
(`rotate_snapshot_key` rejects missing slots and overwrites the old value).
`reencrypt_preferences_snapshot` re-encrypts with a new key while zeroizing the
decrypted intermediate. The unit test covers rotation, tamper and wrong-key
rejection, old-key invalidation and a clean `LocalStore` snapshot import; an
isolated Linux Secret Service fixture covers the real vault slot lifecycle.
The slot write is not crash-atomic and concurrent first creation is not
atomic; callers must quiesce and persist the rotated envelope before treating
rotation as durable. The helper is not wired to the app, `LocalStore`, a
rotation scheduler, account/server key isolation, a backup lifecycle or
restore.
`SnapshotKey::from_bytes` remains a low-level/test constructor and must not be
used as a production key-management substitute. The generic plaintext store
and unencrypted preferences export/importer are unchanged.

`encrypted_store_boundary` defines an opaque future vault-key interface and an
unsupported backend that fails without opening files or requesting keys. It is
not an encryption implementation or vault integration. The existing generic
plaintext `LocalStore::put` rejects a small denylist of credential-shaped JSON
object keys and record kinds, recursively including nested arrays and objects.
This is only an accidental-misuse guard: free-text values, IDs, encoded data,
unknown keys and records or journals already on disk can still contain secrets.
It does **not enforce credential exclusion**. Denylist rejections return the
same generic `StoreError::InvalidRecord` used for malformed records; no rejected
content is included in that error. The typed IPC bridge accepts login/OTP
credentials only in its in-memory request path for the configured API call and
never dispatches to `LocalStore`; responses are token-free projections.
Keep the store disconnected; no new encrypted-store interface accepts
credential payloads, and credentials must remain in the OS vault.

### Proposed file and backup boundary (partial groundwork only)

- Open the storage directory through platform APIs without following symlinks
  or reparse points, verify ownership and access controls, and keep a trusted
  directory handle for file operations. On Unix require an owner-only directory
  and securely create owner-only files; on Windows apply and verify an explicit
  user-restricted DACL. Reject unsafe existing paths and fail closed. Design
  for filesystem races, hard links, inherited permissions and filesystem types
  that cannot enforce the required policy. Test under permissive umasks and
  inherited ACLs, not only default developer configurations.
- Include SQLite database, rollback journal, WAL, shared-memory and temporary
  files in the protection model. Confirm actual SQLite and VFS behavior on all
  supported platforms; securing just the primary file is insufficient. Do not
  change the process-wide umask in a multi-threaded application.
- Use a transaction-consistent SQLite snapshot (e.g. the backup API) rather
  than copying a live database file. Create the snapshot in a protected staging
  location, verify it, flush it, and publish it atomically without overwriting
  an unrelated file. Failures must leave the original store unchanged and not
  leave readable temporary copies. Define behavior when writes or the app stop
  at every stage; test concurrent writes and interrupted operations.
- Treat every restore as untrusted: open read-only in an isolated protected
  location, enforce resource and version limits, validate the schema and typed
  records, and check SQLite integrity before promoting it into a closed, clean
  workspace. Restore must be atomic and recoverable on failure; do not replace
  an open live database or copy vault entries. Verify journal ordering and
  conflicts separately; structural integrity is not authenticity.
- The current generic `put` accepts JSON after a narrow field-name denylist and
  cannot prove credential exclusion. Backup must not be enabled until a safe, explicit export schema
  and credential-exclusion policy cover all reachable records and journal
  snapshots, including deleted records, unknown fields and historical data.
  Neither encryption nor a successful integrity check guarantees exclusion.
- Test permission enforcement, snapshot consistency, tampering, malformed and
  future-version inputs, clean-app restore and credential exclusion on Windows,
  macOS and Linux. No production guarantee follows from a single platform.

`LocalStore::check_integrity` runs SQLite's `integrity_check(1)` and has a
constraint-corruption test. It does not validate provenance, schema safety,
permissions, confidentiality or contents.

An isolated `export_display_preferences_snapshot` reconstructs only strictly
typed theme, language and reduced-motion values in a fresh in-memory database,
uses SQLite's online backup API to snapshot that database, checks integrity,
and returns unencrypted bytes. It never copies the original database pages,
free-text records, account records, vault entries or journal. Tests open these
bytes in a separate in-memory connection. The matching isolated importer
accepts only the exact version-1 schema, integrity-checks it, validates the
allowed row and reconstructs a new in-memory store; it does not authenticate
input or preserve arbitrary input pages. Deleted or unused bytes in a hostile
input are not proven absent, but are never copied to the new store. This is
not a clean-app restore or an export of inventory, clients, invoices, or pending changes. Generic JSON and
historical journal data cannot yet be proven credential-free, so a full backup
remains prohibited. No file is written or app UI connected by this primitive.

### SQLite sidecar and Windows implementation plan

1. Create/open an application-owned private directory using descriptor/handle-
   based operations and verify all path components, ownership, filesystem
   support and ACLs before opening SQLite. Keep the verified directory handle
   alive. `LocalStore::open` currently does none of this; keep it isolated.
2. Audit SQLite's chosen VFS on Linux, macOS and Windows. Implement or select
   a VFS that creates the main DB, rollback journal, WAL, shared-memory files,
   temp files and backups relative to the verified directory with exclusive,
   no-follow semantics, restrictive permissions and correct SQLite locking.
   Verify actual OS-created file ownership, modes and ACLs; do not precreate
   SQLite-managed sidecars or assume they inherit the main file's protection.
3. On Windows, create files with an explicit protected DACL limited to the
   intended user, reject reparse-point and hard-link substitution, verify the
   owner and effective access, and test inherited ACEs, existing files and race
   cases. The existing Windows helper remains `Unsupported`; no ACLs are
   currently applied or verified. Rust's standard library alone does not expose
   the needed protected-DACL, owner/SID, reparse-safe creation and effective
   access checks. A reviewed Win32 binding and Windows-specific implementation
   and tests for inherited ACEs, owner, substitution, hard links and access are
   needed; merely setting a Windows file attribute is not an ACL substitute.
4. Test WAL, rollback, checkpoint, concurrent access and crash recovery on
   each supported OS under permissive umask/inherited ACLs and during directory
   substitution attempts. Reject unsupported filesystems. Only after those
   checks, a secure export destination, encryption and recovery design may the
   helper be considered for integration; never fall back silently to plaintext.

## Security scan investigation

CI run `50667964462` reported `RUSTSEC-2026-0459` in bundled
`libsqlite3-sys 0.36.0` (fixed in 0.39.0). The full OSV log was recovered
from the `vulnerability diagnostics` check-run output on commit `fa397e0`;
artifact download was not required. `rusqlite` has been upgraded to 0.41.1,
which declares `libsqlite3-sys 0.39.0`. CI run `50695043545` passed the OSV
scan, quality checks and tests on Windows, macOS and Linux; this is not a blanket
exemption for other advisories.

## Remaining integration and decisions

1. Pin and package the web source and its built assets, audit all external
   requests and offline dependencies, implement secure custom-scheme routing
   and a narrowly scoped typed IPC bridge for each supported platform. Preserve
   native authentication and prevent untrusted navigation from invoking IPC.
2. Complete typed local domain models, validation and migrations for products,
   clients, invoices, settings, roles, and financial invariants. Connect CRUD
   and app startup, with no demo data by default. Avoid enabling unimplemented
   flows as if they were functional.
3. Establish a real sync contract: server-supported idempotency, durable
   change cursor, conflict semantics, authorization, rate limits and error
   handling. An isolated in-memory `disconnected_outbox` model exercises pending,
   sending, retry backoff and terminal failure transitions; it is not wired to
   the journal, persisted, recovered after restart, or connected to a worker or
   server. Acknowledgements, actual retries, conflicts and multi-account/server
   isolation remain missing. Do not replay writes against existing endpoints
   without that contract.
4. Implement secure, consistent online/offline database backup and restore,
   including SQLite transaction consistency and encrypted credential exclusion.
5. Add connection and conflict controls to the actual web frontend and verify
   web asset provenance, both themes, DPI, accessibility and screenshots.

## Update discovery and installer boundary

The GitHub fallback in `crates/ui/src/update.rs` uses the pure selection rules
in `atlas_core::update_feed`. Tags are parsed as strict SemVer after stripping
one leading `v`/`V`; invalid tags are ignored. Stable discovery (the persisted
default) ignores drafts, GitHub `prerelease` entries and tags with a SemVer
prerelease suffix. Pre-release discovery considers both stable and pre-release
entries and chooses the highest valid SemVer tag. The selected `update.json`
version must match that tag. The listing is bounded, ETag caching stays
per-channel, rate-limit windows are persisted, and offline or HTTP failures
are shown without blocking startup. The Worker/CDN1 manifest path is separate
and CDN1 installation remains unavailable.

Discovery is not installation. fastframe 0.20.0 only permits installing a
prerelease when the running build is itself a prerelease. A stable build can
discover a prerelease via the Pre-release channel, but fastframe cannot install
it automatically: the UI states this and requires a manual download from
GitHub Releases. No stable-to-prerelease automatic install is claimed. The
real installer, signature/checksum verification and an end-to-end update still
require platform verification.

## End-to-end test matrix

| Scenario | Status | Required evidence |
| --- | --- | --- |
| Cold boot with network unavailable and no server | Not implemented | App launches; no network probes; usable empty workspace |
| Offline create/edit/delete: products, clients, invoices, settings | Not implemented | UI/API validation, atomic record + journal, financial invariants |
| Restart after edits/deletion | Partial primitive tests passed in CI `50695043545` | Full app must preserve all records, tombstones and journal |
| Reconnect and replay with backoff/idempotency | Not implemented | Server-backed contract tests, duplicate and crash/retry cases |
| Conflict detection and resolution | Local revision check only | Remote conflicts presented and resolved without silent data loss |
| Backup and restore | Preferences-only in-memory primitive passed in CI `51004679660` on Linux, macOS and Windows; isolated sealed-envelope and Unix private-file primitives are unit-tested; full backup/restore and Windows ACLs still not implemented | Consistent full backup into clean app, key management, integrity and permissions checks |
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

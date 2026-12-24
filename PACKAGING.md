# Packaging and releases

The desktop application is built for Windows, macOS and Linux. Packaging inputs
are in `packaging/` and `native-packages.yaml`; CI validates the configuration
without publishing a release. The compiled web core bundle at
`crates/webview-host/web-dist` is included in desktop packages; web source is
not vendored here.

`.github/workflows/release.yml` defines the release process. Its production
channel accepts stable `vX.Y.Z` versions and promotes published releases to
latest. Before any release, review the workflow, current workspace version,
notes, signing configuration, artifacts and platform-specific smoke tests.
Do not assume that an RC-style tag will be accepted, that a signature exists,
or that CI artifacts are published releases. No release has been created by
this migration work.

The Windows installer supports x64 and ARM64. macOS signing and notarization
and real-device verification depend on release credentials and the operator's
configuration. Linux packaging includes system dependencies as specified by
the packaging workflow. Update-signing requirements are documented in
[assets/README.md](assets/README.md).

The visual-fixtures workflow may commit fictional screenshots to the PR branch;
these are test evidence, not released binaries. Offline mode, secure database
backup and web UI parity remain unimplemented or unverified; see
[docs/DEVICE-OFFLINE-STATUS.md](docs/DEVICE-OFFLINE-STATUS.md).

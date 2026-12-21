# Desktop UI status

The current desktop interface uses Rust, egui and fastframe. The pinned web
repository is a reference, not an embedded frontend. Shell, dashboard,
products, agent and settings contain partial work; accessibility, behavior and
visual fidelity require further testing.

The report in [PARITE-WEB.md](PARITE-WEB.md) distinguishes measured results
from missing evidence. Passing screenshot generation does not establish parity.
The native v3 authentication building blocks are not a complete wired login
flow; validate server capabilities and deployment before relying on them.

See [DEVICE-OFFLINE-STATUS.md](DEVICE-OFFLINE-STATUS.md) for the security
boundary and incomplete offline transition.

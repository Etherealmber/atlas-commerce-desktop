# Desktop WebView status

The application currently runs the egui frontend. The web source is pinned at
`web/atlas-commerce` but is not bundled or served by the desktop. A Linux
WebKitGTK helper exists in the repository; this does not establish a working,
secure cross-platform embedded web shell.

Before enabling an embedded frontend, audit its assets and external requests,
use a trusted custom origin and restrictive CSP, scope typed IPC to the trusted
origin, block untrusted navigation from invoking native commands, and retain
native authentication and the egui fallback. No such integration or offline
parity is claimed. See [DEVICE-OFFLINE-STATUS.md](DEVICE-OFFLINE-STATUS.md).

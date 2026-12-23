# Multiple Windows installations

Older MSI installations and the per-user Inno installer can coexist. Their
installation identities differ; updating one does not automatically remove the
other. Before uninstalling anything, back up data and identify each installed
version and its uninstall entry in Windows Settings. Use the appropriate
uninstaller and verify the remaining installation afterward.

Do not delete application data, credentials or server configuration merely to
remove a duplicate. Test installers from CI are not production releases. See
[PACKAGING.md](../PACKAGING.md) for packaging and release boundaries.

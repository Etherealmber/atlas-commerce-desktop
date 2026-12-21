# Update signing assets

`assets/update-public-key.hex`, when configured for release signing, contains
only the public verification key. The matching private signing key belongs in
the release secret store, never in the repository. Check
`.github/workflows/release.yml` and the update implementation for the current
configuration and verification behavior before publishing.

A checksum is not proof of an independently signed release. Do not claim a
signature or signing identity unless the actual release artifacts and
verification have been checked.

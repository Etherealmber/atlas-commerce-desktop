# Connection testing

Use a test account and an HTTPS server without production data. Do not disable
anti-abuse controls, OTP, TLS validation or origin checks to make a test pass.
Never include passwords, OTPs, session tokens or private keys in reports.

The existing desktop application remains the egui fallback. Native v3
transport and state-machine building blocks do not establish that password,
OTP, QR or passkey flows are wired or deployed. Verify the actual app build,
server capability response and deployment before each manual test; document
unsupported or failing flows rather than assuming success.

On each target OS, verify cold launch, account selection, vault availability,
login and cancellation, session expiry and sign-out. A green offline fixture
is not evidence of a live authentication test. Preserve existing installations
and test with a disposable account.

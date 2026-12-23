//! Local WebView host command. Windows and macOS package this shell as the
//! default entry point; Linux remains compile-time gated and uses egui.

#[cfg(any(target_os = "windows", target_os = "macos"))]
struct SmokeVault {
    state: std::sync::Mutex<SmokeVaultState>,
    expected_token: String,
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
#[derive(Default)]
struct SmokeVaultState {
    session: Option<atlas_core::SessionRecord>,
    saves: usize,
    removes: usize,
    token_matches: bool,
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl SmokeVault {
    fn new(expected_token: String) -> Self {
        Self {
            state: std::sync::Mutex::new(SmokeVaultState::default()),
            expected_token,
        }
    }

    fn completed_round_trip(&self) -> bool {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.session.is_none() && state.saves == 1 && state.removes == 1 && state.token_matches
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl atlas_webview_host::bridge::SessionVault for SmokeVault {
    fn load(
        &self,
        _server: &str,
    ) -> Result<Option<atlas_core::SessionRecord>, atlas_core::vault::VaultError> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .session
            .clone())
    }

    fn save(
        &self,
        session: &atlas_core::SessionRecord,
    ) -> Result<(), atlas_core::vault::VaultError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.saves += 1;
        state.token_matches = session.token == self.expected_token;
        state.session = Some(session.clone());
        Ok(())
    }

    fn remove(
        &self,
        session: &atlas_core::SessionRecord,
    ) -> Result<(), atlas_core::vault::VaultError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state
            .session
            .as_ref()
            .is_some_and(|stored| stored.token == session.token)
        {
            state.session = None;
            state.removes += 1;
        }
        Ok(())
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn main() {
    use std::path::PathBuf;

    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments
        .iter()
        .any(|argument| argument == "--help" || argument == "-h")
    {
        println!(
            "usage: atlas-commerce-webview-host --dist <dir> --server <https-url> --fingerprint <id> [--smoke-test] [--smoke-auth]\nLocal WebView shell for the pinned Atlas Commerce web bundle; used by the default Windows/macOS desktop entry point."
        );
        return;
    }
    if arguments.iter().any(|argument| argument == "--version") {
        println!(env!("CARGO_PKG_VERSION"));
        return;
    }
    let mut dist: Option<PathBuf> = None;
    let mut server: Option<String> = None;
    let mut fingerprint: Option<String> = None;
    let mut smoke_test = false;
    let mut smoke_auth = false;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--dist" => {
                dist = arguments.get(index + 1).map(PathBuf::from);
                index += 2;
            }
            "--server" => {
                server = arguments.get(index + 1).cloned();
                index += 2;
            }
            "--fingerprint" => {
                fingerprint = arguments.get(index + 1).cloned();
                index += 2;
            }
            "--smoke-test" => {
                smoke_test = true;
                index += 1;
            }
            "--smoke-auth" => {
                smoke_test = true;
                smoke_auth = true;
                index += 1;
            }
            _ => {
                eprintln!(
                    "usage: atlas-commerce-webview-host --dist <dir> --server <https-url> --fingerprint <id> [--smoke-test] [--smoke-auth]"
                );
                std::process::exit(2);
            }
        }
    }
    let (Some(dist), Some(server), Some(fingerprint)) = (dist, server, fingerprint) else {
        eprintln!("--dist, --server and --fingerprint are required");
        std::process::exit(2);
    };
    let loopback_smoke = smoke_auth && server.starts_with("http://127.0.0.1:");
    if !server.starts_with("https://") && !loopback_smoke {
        eprintln!("--server must be an https:// origin");
        std::process::exit(2);
    }
    if smoke_auth {
        let read_env = |name: &str| match std::env::var(name) {
            Ok(value) if !value.is_empty() => value,
            _ => {
                eprintln!("authenticated smoke requires runtime-only test credentials");
                std::process::exit(2);
            }
        };
        let username = read_env("ATLAS_SMOKE_USERNAME");
        let password = read_env("ATLAS_SMOKE_PASSWORD");
        let otp = read_env("ATLAS_SMOKE_OTP");
        let expected_token = read_env("ATLAS_SMOKE_TOKEN");
        let vault = std::sync::Arc::new(SmokeVault::new(expected_token));
        let bridge = match atlas_webview_host::bridge::DesktopBridge::with_vault(
            &server,
            &fingerprint,
            vault.clone(),
        ) {
            Ok(bridge) => std::sync::Arc::new(bridge),
            Err(error) => {
                eprintln!("webview auth smoke bridge unavailable: {error}");
                std::process::exit(1);
            }
        };
        let script = atlas_webview_host::native::smoke_auth_script(&username, &password, &otp);
        if let Err(error) =
            atlas_webview_host::native::run_with_bridge(&dist, &server, bridge, true, Some(&script))
        {
            eprintln!("webview auth smoke failed: {error}");
            std::process::exit(1);
        }
        if !vault.completed_round_trip() {
            eprintln!("webview auth smoke did not confirm vault save and logout cleanup");
            std::process::exit(1);
        }
        return;
    }
    if let Err(error) = atlas_webview_host::native::run(&dist, &server, &fingerprint, smoke_test) {
        eprintln!("webview host unavailable: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn main() {
    if std::env::args()
        .skip(1)
        .any(|argument| argument == "--help" || argument == "-h" || argument == "--version")
    {
        println!(
            "atlas-commerce-webview-host {}: Linux is an explicit compile-time gate in this slice; use the egui fallback.",
            env!("CARGO_PKG_VERSION")
        );
        return;
    }
    eprintln!(
        "atlas-commerce-webview-host is only compiled on Windows and macOS in this slice; use the egui fallback on this platform"
    );
    std::process::exit(2);
}

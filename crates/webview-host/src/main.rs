//! Local WebView host command. This is an opt-in shell in this slice; the
//! existing egui application remains available as the fallback.

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn main() {
    use std::path::PathBuf;

    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut dist: Option<PathBuf> = None;
    let mut server: Option<String> = None;
    let mut fingerprint: Option<String> = None;
    let mut smoke_test = false;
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
            _ => {
                eprintln!(
                    "usage: atlas-commerce-webview-host --dist <dir> --server <https-url> --fingerprint <id> [--smoke-test]"
                );
                std::process::exit(2);
            }
        }
    }
    let (Some(dist), Some(server), Some(fingerprint)) = (dist, server, fingerprint) else {
        eprintln!("--dist, --server and --fingerprint are required");
        std::process::exit(2);
    };
    if !server.starts_with("https://") {
        eprintln!("--server must be an https:// origin");
        std::process::exit(2);
    }
    if let Err(error) = atlas_webview_host::native::run(&dist, &server, &fingerprint, smoke_test) {
        eprintln!("webview host unavailable: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn main() {
    eprintln!(
        "atlas-commerce-webview-host is only compiled on Windows and macOS in this slice; use the egui fallback on this platform"
    );
    std::process::exit(2);
}

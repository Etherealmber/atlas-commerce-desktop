//! Bounded local serving rules for the pinned `web/atlas-commerce` Vite bundle.
//!
//! This module only maps request paths to files beneath a verified directory.
//! It does not create a WebView, register a custom scheme or authenticate a
//! caller; those remain host responsibilities.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use sha2::{Digest, Sha256};

/// JSON IPC endpoint reserved by the host on the same custom scheme as the app.
pub const IPC_PATH: &str = "/__atlas/ipc";
/// JSON request/response wrapper for the Rust-managed authenticated API proxy.
pub const API_PROXY_PATH: &str = "/__atlas/api";
/// Upper bound for one local asset response. The production bundle's current
/// largest entry is well below this limit.
pub const MAX_WEB_ASSET_BYTES: u64 = 64 * 1024 * 1024;

/// SHA-256 hashes the inline bootstrap scripts found in the served index
/// document. `script-src` never includes `'unsafe-inline'`. Style attributes
/// still need `'unsafe-inline'` in `style-src`; script execution uses hashes.
///
/// The bundle loads Google Fonts and talks to its configured HTTPS server, so
/// only those specific origins are allowed. CSP effectiveness inside each
/// WebView engine still requires platform tests.
///
/// # Errors
/// The index is not valid UTF-8.
pub fn content_security_policy(
    index_html: &[u8],
    server_url: Option<&str>,
) -> Result<String, WebBundleError> {
    let html = std::str::from_utf8(index_html).map_err(|_| WebBundleError::Unreadable)?;
    let mut script_src = String::from("'self' 'wasm-unsafe-eval'");
    for hash in inline_script_hashes(html) {
        script_src.push(' ');
        script_src.push_str(&hash);
    }
    let mut connect_src = String::from("'self'");
    if let Some(origin) = server_url.and_then(https_origin) {
        connect_src.push(' ');
        connect_src.push_str(&origin);
    }
    connect_src.push_str(" https://challenges.cloudflare.com");
    Ok(format!(
        "default-src 'self'; script-src {script_src}; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; font-src 'self' data: https://fonts.gstatic.com; img-src 'self' data: blob:; connect-src {connect_src}; media-src 'self' blob:; worker-src 'self' blob:; manifest-src 'self'; frame-src https://challenges.cloudflare.com; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    ))
}

fn https_origin(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

fn inline_script_hashes(index_html: &str) -> Vec<String> {
    let lower = index_html.to_ascii_lowercase();
    let bytes = index_html.as_bytes();
    let mut hashes = Vec::new();
    let mut cursor = 0;
    while let Some(found) = lower[cursor..].find("<script") {
        let start = cursor + found;
        let after = start + "<script".len();
        if after >= bytes.len() {
            break;
        }
        if !(bytes[after].is_ascii_whitespace() || bytes[after] == b'>') {
            cursor = after;
            continue;
        }
        let Some(open_end_rel) = lower[after..].find('>') else {
            break;
        };
        let open_end = after + open_end_rel;
        let open_tag = &lower[start..=open_end];
        let Some(close_rel) = lower[open_end + 1..].find("</script") else {
            break;
        };
        let close_start = open_end + 1 + close_rel;
        let content = &index_html[open_end + 1..close_start];
        let external = open_tag[7..open_tag.len().saturating_sub(1)]
            .split_ascii_whitespace()
            .any(|part| part == "src" || part.starts_with("src="));
        if !external && !content.is_empty() {
            let digest = Sha256::digest(content.as_bytes());
            hashes.push(format!(
                "'sha256-{}'",
                base64::engine::general_purpose::STANDARD.encode(digest)
            ));
        }
        let Some(close_end_rel) = lower[close_start..].find('>') else {
            break;
        };
        cursor = close_start + close_end_rel + 1;
    }
    hashes.sort();
    hashes.dedup();
    hashes
}

/// Stable asset failures. No path or server content is included in an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WebBundleError {
    #[error("web bundle root is unavailable")]
    RootUnavailable,
    #[error("web bundle index.html is missing")]
    IndexMissing,
    #[error("web bundle path is not allowed")]
    UnsafePath,
    #[error("web bundle asset is too large")]
    TooLarge,
    #[error("web bundle asset is unreadable")]
    Unreadable,
}

/// A validated file read from the local bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAsset {
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
    /// HTML needs an explicit CSP/nosniff response; other assets inherit the
    /// policy carried by the document response.
    pub is_html: bool,
}

/// Canonical root of a local web bundle.
#[derive(Debug, Clone)]
pub struct WebBundle {
    root: PathBuf,
}

impl WebBundle {
    /// Open a production bundle directory. The GitHub verified artifact stores
    /// the Vite app in `dist/client`; a plain Vite `dist` directory also works.
    ///
    /// # Errors
    /// The root or its `index.html` is missing, unreadable or not a regular file.
    pub fn open(root: &Path) -> Result<Self, WebBundleError> {
        let root = std::fs::canonicalize(root).map_err(|_| WebBundleError::RootUnavailable)?;
        if !root.is_dir() {
            return Err(WebBundleError::RootUnavailable);
        }
        let root = if root.join("index.html").is_file() {
            root
        } else {
            let client = std::fs::canonicalize(root.join("client"))
                .map_err(|_| WebBundleError::IndexMissing)?;
            if !client.is_dir() || !client.join("index.html").is_file() {
                return Err(WebBundleError::IndexMissing);
            }
            client
        };
        let index = std::fs::canonicalize(root.join("index.html"))
            .map_err(|_| WebBundleError::IndexMissing)?;
        if !index.starts_with(&root) || !index.is_file() {
            return Err(WebBundleError::UnsafePath);
        }
        Ok(Self { root })
    }

    /// Canonical directory being served.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Build the CSP for this bundle's exact index document, allowing the
    /// selected HTTPS server as a connection origin when it is valid.
    ///
    /// # Errors
    /// The index file cannot be read or is not valid UTF-8.
    pub fn content_security_policy(
        &self,
        server_url: Option<&str>,
    ) -> Result<String, WebBundleError> {
        let index =
            std::fs::read(self.root.join("index.html")).map_err(|_| WebBundleError::Unreadable)?;
        content_security_policy(&index, server_url)
    }

    /// Resolve one request path.
    ///
    /// `/` and extension-less client routes fall back to `index.html`. Missing
    /// files with an extension return `Ok(None)` (a real 404), never the SPA
    /// document. The IPC endpoint and traversal-shaped paths are refused.
    ///
    /// # Errors
    /// A path escapes the bundle, the IPC endpoint is requested as a file, or
    /// reading a valid candidate exceeds the bounded asset limit or fails.
    pub fn get(&self, request_path: &str) -> Result<Option<WebAsset>, WebBundleError> {
        let raw = request_path.split(['?', '#']).next().unwrap_or_default();
        if !raw.starts_with('/')
            || raw.contains('\\')
            || raw.contains('\0')
            || raw.contains('%')
            || raw.contains(':')
            || raw == IPC_PATH
            || raw.starts_with("/__atlas/")
        {
            return Err(WebBundleError::UnsafePath);
        }
        let mut parts = Vec::new();
        for part in raw.split('/') {
            match part {
                "" | "." => {}
                ".." => return Err(WebBundleError::UnsafePath),
                part => parts.push(part),
            }
        }
        if parts.is_empty() {
            return self
                .read_asset(&self.root.join("index.html"), true)
                .map(Some);
        }
        let relative = parts.join("/");
        let candidate = self.root.join(&relative);
        match std::fs::symlink_metadata(&candidate) {
            Ok(_) => {
                let canonical =
                    std::fs::canonicalize(&candidate).map_err(|_| WebBundleError::Unreadable)?;
                if !canonical.starts_with(&self.root) {
                    return Err(WebBundleError::UnsafePath);
                }
                if canonical.is_file() {
                    return self
                        .read_asset(&canonical, relative.ends_with(".html"))
                        .map(Some);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(WebBundleError::Unreadable),
        }
        // Unknown API-like or asset paths stay 404. Extension-less routes are
        // React Router history routes and receive the shell document.
        if parts.last().is_some_and(|name| name.contains('.')) {
            return Ok(None);
        }
        self.read_asset(&self.root.join("index.html"), true)
            .map(Some)
    }

    fn read_asset(&self, path: &Path, is_html: bool) -> Result<WebAsset, WebBundleError> {
        let metadata = std::fs::metadata(path).map_err(|_| WebBundleError::Unreadable)?;
        if !metadata.is_file() {
            return Err(WebBundleError::Unreadable);
        }
        if metadata.len() > MAX_WEB_ASSET_BYTES {
            return Err(WebBundleError::TooLarge);
        }
        let bytes = std::fs::read(path).map_err(|_| WebBundleError::Unreadable)?;
        if bytes.len() as u64 > MAX_WEB_ASSET_BYTES {
            return Err(WebBundleError::TooLarge);
        }
        Ok(WebAsset {
            bytes,
            content_type: content_type_for(path),
            is_html,
        })
    }
}

/// MIME type used when answering a WebView custom-protocol request.
#[must_use]
pub fn content_type_for(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "webmanifest" => "application/json; charset=utf-8",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle_fixture(client_subdir: bool) -> PathBuf {
        let root = std::env::temp_dir().join(format!("atlas-web-dist-{}", uuid::Uuid::new_v4()));
        let bundle = if client_subdir {
            root.join("client")
        } else {
            root.clone()
        };
        std::fs::create_dir_all(bundle.join("assets")).unwrap();
        std::fs::write(
            bundle.join("index.html"),
            "<!doctype html><script src=\"/assets/app.js\"></script>",
        )
        .unwrap();
        std::fs::write(bundle.join("assets/app.js"), "console.log('atlas')").unwrap();
        std::fs::write(bundle.join("assets/module.wasm"), [0, 97, 115, 109]).unwrap();
        root
    }

    #[test]
    fn serves_index_assets_spa_routes_and_real_404s() {
        for client_subdir in [false, true] {
            let root = bundle_fixture(client_subdir);
            let bundle = WebBundle::open(&root).unwrap();
            let index = bundle.get("/").unwrap().unwrap();
            assert!(index.is_html);
            assert!(index.bytes.starts_with(b"<!doctype html>"));
            let script = bundle.get("/assets/app.js?cache=1").unwrap().unwrap();
            assert_eq!(script.content_type, "text/javascript; charset=utf-8");
            let wasm = bundle.get("/assets/module.wasm").unwrap().unwrap();
            assert_eq!(wasm.content_type, "application/wasm");
            let route = bundle.get("/settings").unwrap().unwrap();
            assert!(route.is_html);
            assert!(bundle.get("/assets/missing.js").unwrap().is_none());
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn refuses_traversal_reserved_ipc_and_ambiguous_paths() {
        let root = bundle_fixture(false);
        let bundle = WebBundle::open(&root).unwrap();
        for path in [
            "/../secret",
            "/assets/../../secret",
            "/assets/%2e%2e/secret",
            "/assets\\app.js",
            "C:/Windows/win.ini",
            "/__atlas/ipc",
            "/__atlas/other",
            "relative.js",
        ] {
            assert_eq!(bundle.get(path), Err(WebBundleError::UnsafePath), "{path}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refuses_missing_or_oversized_bundles() {
        assert_eq!(
            WebBundle::open(Path::new("this-directory-does-not-exist")).unwrap_err(),
            WebBundleError::RootUnavailable
        );
        let root = std::env::temp_dir().join(format!("atlas-empty-dist-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(
            WebBundle::open(&root).unwrap_err(),
            WebBundleError::IndexMissing
        );
        let file = root.join("index.html");
        std::fs::write(&file, b"index").unwrap();
        let bundle = WebBundle::open(&root).unwrap();
        std::fs::write(
            root.join("big.bin"),
            vec![0u8; (MAX_WEB_ASSET_BYTES as usize) + 1],
        )
        .unwrap();
        assert_eq!(
            bundle.get("/big.bin").unwrap_err(),
            WebBundleError::TooLarge
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn content_types_are_explicit() {
        assert_eq!(
            content_type_for(Path::new("a.js")),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type_for(Path::new("a.wasm")), "application/wasm");
        assert_eq!(
            content_type_for(Path::new("a.unknown")),
            "application/octet-stream"
        );
    }

    #[test]
    fn csp_hashes_inline_scripts_and_tightens_every_origin_directive() {
        use base64::Engine as _;

        let html = br#"<html><script>window.a = 1;</script><script src="/assets/app.js"></script><script type="module">console.log('two')</script></html>"#;
        let csp = content_security_policy(html, Some("https://stock.example/api")).unwrap();
        let script_src = csp
            .split(';')
            .map(str::trim)
            .find(|directive| directive.starts_with("script-src "))
            .unwrap();
        assert!(!script_src.contains("'unsafe-inline'"));
        assert!(script_src.contains("'wasm-unsafe-eval'"));
        assert!(script_src.contains("'self'"));
        assert_eq!(script_src.matches("'sha256-").count(), 2);
        for inline in [
            b"window.a = 1;".as_slice(),
            b"console.log('two')".as_slice(),
        ] {
            let digest = Sha256::digest(inline);
            let expected = format!(
                "'sha256-{}'",
                base64::engine::general_purpose::STANDARD.encode(digest)
            );
            assert!(
                script_src.contains(&expected),
                "missing hash for {expected}"
            );
        }
        assert!(csp.contains("default-src 'self'"));
        assert!(csp.contains("object-src 'none'"));
        assert!(csp.contains("base-uri 'none'"));
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(csp.contains(
            "connect-src 'self' https://stock.example https://challenges.cloudflare.com"
        ));
        assert!(!csp.contains("connect-src 'self' https:;"));
        assert!(!csp.contains("script-src 'self' https:"));
        assert!(!csp.contains("script-src 'self' 'unsafe-inline'"));
        let insecure = content_security_policy(html, Some("http://evil.example")).unwrap();
        assert!(insecure.contains("connect-src 'self' https://challenges.cloudflare.com"));
    }

    #[test]
    fn production_index_when_supplied_uses_hashes_not_unsafe_inline_scripts() {
        let Ok(root) = std::env::var("ATLAS_WEB_DIST") else {
            return;
        };
        let bundle = WebBundle::open(Path::new(&root)).unwrap();
        let csp = bundle
            .content_security_policy(Some("https://stock.afmarbre.com"))
            .unwrap();
        let script_src = csp
            .split(';')
            .map(str::trim)
            .find(|directive| directive.starts_with("script-src "))
            .unwrap();
        assert!(!script_src.contains("'unsafe-inline'"));
        assert!(script_src.contains("'sha256-"));
        assert!(csp.contains("base-uri 'none'"));
    }
}

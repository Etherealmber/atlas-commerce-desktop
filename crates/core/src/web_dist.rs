//! Bounded local serving rules for the pinned `web/atlas-commerce` Vite bundle.
//!
//! This module only maps request paths to files beneath a verified directory.
//! It does not create a WebView, register a custom scheme or authenticate a
//! caller; those remain host responsibilities.

use std::path::{Path, PathBuf};

/// JSON IPC endpoint reserved by the host on the same custom scheme as the app.
pub const IPC_PATH: &str = "/__atlas/ipc";
/// Upper bound for one local asset response. The production bundle's current
/// largest entry is well below this limit.
pub const MAX_WEB_ASSET_BYTES: u64 = 64 * 1024 * 1024;

/// Content-Security-Policy for the local application origin.
///
/// The bundle currently loads Google Fonts and talks to its configured HTTPS
/// server, so those origins are allowed explicitly. Scripts remain same-origin
/// apart from WebAssembly evaluation; no remote script origin is permitted.
/// The production index currently contains inline bootstrap scripts, so
/// `'unsafe-inline'` is required for scripts in this slice; removing it needs
/// reviewed hashes/nonces in the frontend build. CSP effectiveness inside each
/// WebView engine still requires platform tests.
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; font-src 'self' data: https://fonts.gstatic.com; img-src 'self' data: blob:; connect-src 'self' https:; media-src 'self' blob:; worker-src 'self' blob:; frame-src https://challenges.cloudflare.com; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";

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
    fn content_types_and_csp_are_explicit() {
        assert_eq!(
            content_type_for(Path::new("a.js")),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type_for(Path::new("a.wasm")), "application/wasm");
        assert_eq!(
            content_type_for(Path::new("a.unknown")),
            "application/octet-stream"
        );
        assert!(CONTENT_SECURITY_POLICY.contains("default-src 'self'"));
        assert!(CONTENT_SECURITY_POLICY.contains("script-src 'self'"));
        assert!(CONTENT_SECURITY_POLICY.contains("object-src 'none'"));
        assert!(!CONTENT_SECURITY_POLICY.contains("script-src 'self' https:"));
    }
}

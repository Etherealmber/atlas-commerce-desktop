//! Host-side slice for mounting the local Vite bundle in a native WebView.
//!
//! The asset resolver lives in `atlas_core::web_dist`; this crate adds the
//! typed login/session bridge and the Windows/macOS Wry shell. Linux still uses
//! the existing WebKitGTK helper and egui fallback in this slice.

use std::path::{Path, PathBuf};

/// Directory shipped beside the packaged executable on Windows and inside the
/// macOS app bundle (`Contents/MacOS/web-dist`).
pub const BUNDLED_WEB_DIST_DIR: &str = "web-dist";

fn has_index(directory: &Path) -> bool {
    directory.join("index.html").is_file()
}

/// Locate the verified pinned bundle for the default shell.
///
/// Resolution order: explicit developer/test override (`ATLAS_WEB_DIST`), the
/// packaged sibling directory (and the macOS Resources fallback), then the
/// build-time crate directory for an uninstalled developer build.
///
/// # Errors
/// No candidate contains an `index.html`.
pub fn bundled_web_dist_dir() -> Result<PathBuf, &'static str> {
    let mut candidates = Vec::new();
    if let Some(explicit) = std::env::var_os("ATLAS_WEB_DIST") {
        candidates.push(PathBuf::from(explicit));
    }
    if let Ok(executable) = std::env::current_exe()
        && let Some(directory) = executable.parent()
    {
        candidates.push(directory.join(BUNDLED_WEB_DIST_DIR));
        if let Some(contents) = directory.parent() {
            candidates.push(contents.join("Resources").join(BUNDLED_WEB_DIST_DIR));
        }
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join(BUNDLED_WEB_DIST_DIR));
    candidates
        .into_iter()
        .find(|candidate| has_index(candidate))
        .ok_or("bundled web-dist directory with index.html was not found")
}

pub mod bridge;

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub mod desktop_settings;

#[cfg(target_os = "windows")]
pub mod atlas_icons;
#[cfg(target_os = "windows")]
pub mod dwrite_text;
#[cfg(target_os = "windows")]
pub mod native_shell;

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub mod native;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_bundle_has_the_verified_production_index() {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join(BUNDLED_WEB_DIST_DIR);
        assert!(has_index(&directory));
        let bundle = atlas_core::web_dist::WebBundle::open(&directory).unwrap();
        let index = bundle.get("/").unwrap().unwrap();
        assert!(index.is_html);
        let text = String::from_utf8(index.bytes).unwrap();
        assert!(text.contains("Atlas Commerce") || text.contains("root"));
    }
}

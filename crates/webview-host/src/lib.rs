//! Host-side slice for mounting the local Vite bundle in a native WebView.
//!
//! The asset resolver lives in `atlas_core::web_dist`; this crate adds the
//! typed login/session bridge and the Windows/macOS Wry shell. Linux still uses
//! the existing WebKitGTK helper and egui fallback in this slice.

pub mod bridge;

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub mod native;

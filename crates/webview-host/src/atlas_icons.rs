//! Exact Atlas icon paths, rendered with resvg/tiny-skia at the physical DPI
//! size and cached as premultiplied 32-bit DIBs for GDI AlphaBlend.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HGDIOBJ, RGBQUAD,
    SelectObject,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AtlasIcon {
    Dashboard,
    Products,
    Clients,
    Employees,
    Attendance,
    Quotes,
    QuickSale,
    Invoices,
    Reimbursements,
    Receipts,
    Vendors,
    Bills,
    Balance,
    CashShifts,
    Payroll,
    Reports,
    InventoryOps,
    Settings,
    Back,
    Forward,
    Home,
    Search,
    Notifications,
    Sun,
    Moon,
    Reload,
    Overflow,
    Refresh,
    Minimize,
    Maximize,
    Close,
}

#[derive(Clone, Copy)]
pub struct IconSpec {
    pub paths: &'static [&'static str],
    pub filled: bool,
    pub stroke_width: f32,
}

pub fn sidebar_icon(path: &str) -> AtlasIcon {
    let path = path.split('?').next().unwrap_or(path).trim_end_matches('/');
    match path {
        "" | "/" | "/dashboard" => AtlasIcon::Dashboard,
        "/inventory-ops" => AtlasIcon::InventoryOps,
        "/products" | "/stock" | "/inventory" => AtlasIcon::Products,
        "/clients" => AtlasIcon::Clients,
        "/employees" => AtlasIcon::Employees,
        "/attendance" => AtlasIcon::Attendance,
        "/quotes" => AtlasIcon::Quotes,
        "/quick-sale" | "/sales" | "/orders" => AtlasIcon::QuickSale,
        "/invoices" => AtlasIcon::Invoices,
        "/reimbursements" => AtlasIcon::Reimbursements,
        "/receipts" => AtlasIcon::Receipts,
        "/vendors" | "/suppliers" => AtlasIcon::Vendors,
        "/bills" => AtlasIcon::Bills,
        "/balance" => AtlasIcon::Balance,
        "/cash-shifts" => AtlasIcon::CashShifts,
        "/payroll" => AtlasIcon::Payroll,
        "/reports" => AtlasIcon::Reports,
        "/settings" => AtlasIcon::Settings,
        _ => AtlasIcon::Dashboard,
    }
}

pub fn spec(icon: AtlasIcon) -> IconSpec {
    let spec = |paths: &'static [&'static str]| IconSpec {
        paths,
        filled: false,
        stroke_width: 1.85,
    };
    let filled = |paths: &'static [&'static str]| IconSpec {
        paths,
        filled: true,
        stroke_width: 0.0,
    };
    match icon {
        AtlasIcon::Dashboard | AtlasIcon::Home => {
            spec(&["M4 10.5L12 4l8 6.5V20a1 1 0 0 1-1 1h-5v-6H10v6H5a1 1 0 0 1-1-1v-9.5z"])
        }
        AtlasIcon::Products => spec(&["M21 8l-9-5-9 5v8l9 5 9-5V8zM3 8l9 5 9-5M12 13v8"]),
        AtlasIcon::Clients => spec(&[
            "M17 18a2 2 0 0 0-2-2H9a2 2 0 0 0-2 2",
            "M12 14a4 4 0 1 0 0-8 4 4 0 0 0 0 8z",
            "M16 2v4",
            "M14 4h4",
        ]),
        AtlasIcon::Employees => spec(&[
            "M16 20V5a2 2 0 0 0-2-2h-4a2 2 0 0 0-2 2v15",
            "M2 10h20v8a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-8z",
            "M6 10V8a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v2",
        ]),
        AtlasIcon::Attendance => spec(&["M12 6v6l4 2M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z"]),
        AtlasIcon::Quotes => spec(&[
            "M8 4H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V6a2 2 0 0 0-2-2h-2M9 2h6a1 1 0 0 1 1 1v2a1 1 0 0 1-1 1H9a1 1 0 0 1-1-1V3a1 1 0 0 1 1-1zM8 11h8M8 15h6",
        ]),
        AtlasIcon::QuickSale => spec(&[
            "M3 4h2l2.2 10.2a2 2 0 0 0 2 1.6h7.6a2 2 0 0 0 2-1.6L20 7H7M9 19a1.5 1.5 0 1 0 0.01 0M17 19a1.5 1.5 0 1 0 0.01 0",
        ]),
        AtlasIcon::Invoices => spec(&[
            "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6M8 13h8M8 17h8",
        ]),
        AtlasIcon::Reimbursements => spec(&["M3 12a9 9 0 1 0 9-9M3 4v5h5M12 8v4l3 2"]),
        AtlasIcon::Receipts => {
            spec(&["M6 3h12v18l-2-1.5L14 21l-2-1.5L10 21l-2-1.5L6 21V3zM9 8h6M9 12h6"])
        }
        AtlasIcon::Vendors => spec(&["M3 21h18M5 21V7l7-4 7 4v14M9 21v-6h6v6"]),
        AtlasIcon::Bills => spec(&[
            "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6M12 18v-6M9 15h6",
        ]),
        AtlasIcon::Balance => spec(&["M12 2v20M17 5H9.5a3.5 3.5 0 0 0 0 7h5a3.5 3.5 0 0 1 0 7H6"]),
        AtlasIcon::CashShifts => spec(&[
            "M3 10h18v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-9z",
            "M6 10V5a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v5",
            "M7 15h4",
            "M15 15h2",
        ]),
        AtlasIcon::Payroll => spec(&[
            "M2 6h20v12H2z",
            "M12 10a2 2 0 1 0 0 4 2 2 0 0 0 0-4z",
            "M6 12h.01",
            "M18 12h.01",
        ]),
        AtlasIcon::Reports => spec(&["M3 3v18h18M7 14l4-4 3 3 5-6"]),
        AtlasIcon::InventoryOps => spec(&["M8 3L4 7l4 4", "M4 7h16", "M16 21l4-4-4-4", "M20 17H4"]),
        AtlasIcon::Settings => spec(&[
            "M12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7zM19.4 12a7.4 7.4 0 0 0-.12-1.3l2.1-1.6-2-3.5-2.45 1a7.4 7.4 0 0 0-2.2-1.3L14.3 2.6h-4l-.43 2.7a7.4 7.4 0 0 0-2.2 1.3l-2.45-1-2 3.5 2.1 1.6a7.4 7.4 0 0 0 0 2.6l-2.1 1.6 2 3.5 2.45-1a7.4 7.4 0 0 0 2.2 1.3l.43 2.7h4l.43-2.7a7.4 7.4 0 0 0 2.2-1.3l2.45 1 2-3.5-2.1-1.6c.08-.43.12-.86.12-1.3z",
        ]),
        AtlasIcon::Back => spec(&["M19 12H5M12 19l-7-7 7-7"]),
        AtlasIcon::Forward => spec(&["M5 12h14M12 5l7 7-7 7"]),
        AtlasIcon::Search => spec(&["M18 11a7 7 0 1 1-14 0 7 7 0 0 1 14 0z", "m20 20-3.5-3.5"]),
        AtlasIcon::Notifications => {
            spec(&["M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9M10.3 21a1.94 1.94 0 0 0 3.4 0"])
        }
        AtlasIcon::Sun => spec(&[
            "M16.2 12a4.2 4.2 0 1 1-8.4 0 4.2 4.2 0 0 1 8.4 0zM12 2.5v2.2M12 19.3v2.2M4.2 4.2l1.6 1.6M18.2 18.2l1.6 1.6M2.5 12h2.2M19.3 12h2.2M4.2 19.8l1.6-1.6M18.2 5.8l1.6-1.6",
        ]),
        AtlasIcon::Moon => spec(&["M21 14.5A8.5 8.5 0 1 1 9.5 3 7 7 0 0 0 21 14.5z"]),
        AtlasIcon::Reload => spec(&[
            "M23 4v6h-6M1 20v-6h6M3.51 9a9 9 0 0 1 14.85-3.36L23 10M1 14l4.64 4.36A9 9 0 0 0 20.49 15",
        ]),
        AtlasIcon::Overflow => IconSpec {
            paths: &["M5 12h.01M12 12h.01M19 12h.01"],
            filled: false,
            stroke_width: 2.6,
        },
        AtlasIcon::Refresh => filled(&[
            "M17.65 6.35A7.958 7.958 0 0 0 12 4V1L7 6l5 5V7c3.31 0 6 2.69 6 6s-2.69 6-6 6-6-2.69-6-6H4c0 4.42 3.58 8 8 8s8-3.58 8-8c0-2.21-.9-4.2-2.35-5.65z",
        ]),
        AtlasIcon::Minimize => IconSpec {
            paths: &["M5 12h14"],
            filled: false,
            stroke_width: 1.7,
        },
        AtlasIcon::Maximize => IconSpec {
            paths: &["M6 6h12v12H6z"],
            filled: false,
            stroke_width: 1.7,
        },
        AtlasIcon::Close => IconSpec {
            paths: &["M6 6l12 12M18 6L6 18"],
            filled: false,
            stroke_width: 1.7,
        },
    }
}

struct CachedIcon {
    hbitmap: isize,
    size: i32,
    color: u32,
    last_used: u64,
}

// GDI HBITMAPs are only consumed on the main UI thread; the cache is guarded.
unsafe impl Send for CachedIcon {}

#[derive(Default)]
struct IconCacheState {
    entries: HashMap<(AtlasIcon, i32, u32), CachedIcon>,
    clock: u64,
}

type IconCache = Mutex<IconCacheState>;
const ICON_CACHE_CAPACITY: usize = 96;

fn cache() -> &'static IconCache {
    static CACHE: OnceLock<IconCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(IconCacheState::default()))
}

fn svg_source(icon: AtlasIcon, size: i32, color_rgb: u32) -> String {
    let icon_spec = spec(icon);
    let color = format!(
        "#{:02x}{:02x}{:02x}",
        (color_rgb >> 16) & 0xff,
        (color_rgb >> 8) & 0xff,
        color_rgb & 0xff
    );
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 24 24" fill="none" stroke="{color}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round">"#,
        icon_spec.stroke_width
    );
    for path in icon_spec.paths {
        if icon_spec.filled {
            svg.push_str(&format!(r#"<path fill="{color}" d="{path}"/>"#));
        } else {
            svg.push_str(&format!(r#"<path d="{path}"/>"#));
        }
    }
    svg.push_str("</svg>");
    svg
}

unsafe fn render_bitmap(icon: AtlasIcon, size: i32, color_rgb: u32) -> Option<isize> {
    let svg = svg_source(icon, size, color_rgb);
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size as u32, size as u32)?;
    let scale = size as f32 / 24.0;
    let mut target = pixmap.as_mut();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut target,
    );
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        bmiColors: [RGBQUAD::default()],
    };
    let mut bits = std::ptr::null_mut();
    let dib = unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
    if bits.is_null() {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(dib.0));
        }
        return None;
    }
    let pixels = pixmap.data();
    let target = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), pixels.len()) };
    for (dst, src) in target.chunks_exact_mut(4).zip(pixels.chunks_exact(4)) {
        // tiny-skia returns premultiplied RGBA; AlphaBlend wants premultiplied BGRA.
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = src[3];
    }
    Some(dib.0 as isize)
}

unsafe fn bitmap_for(icon: AtlasIcon, size: i32, color_rgb: u32) -> Option<CachedIcon> {
    let key = (icon, size.max(1), color_rgb);
    if let Ok(mut cache) = cache().lock() {
        cache.clock = cache.clock.wrapping_add(1);
        let tick = cache.clock;
        if let Some(entry) = cache.entries.get_mut(&key) {
            entry.last_used = tick;
            return Some(CachedIcon {
                hbitmap: entry.hbitmap,
                size: entry.size,
                color: entry.color,
                last_used: tick,
            });
        }
    }
    let hbitmap = unsafe { render_bitmap(icon, key.1, color_rgb) }?;
    if let Ok(mut cache) = cache().lock() {
        cache.clock = cache.clock.wrapping_add(1);
        let tick = cache.clock;
        if let Some(existing) = cache.entries.get(&key) {
            // Another paint populated the same key while we rendered.
            let _ = unsafe { DeleteObject(HGDIOBJ(hbitmap as *mut _)) };
            return Some(CachedIcon {
                hbitmap: existing.hbitmap,
                size: existing.size,
                color: existing.color,
                last_used: tick,
            });
        }
        while cache.entries.len() >= ICON_CACHE_CAPACITY
            && let Some(oldest) = cache
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| *key)
            && let Some(evicted) = cache.entries.remove(&oldest)
        {
            let _ = unsafe { DeleteObject(HGDIOBJ(evicted.hbitmap as *mut _)) };
        }
        let entry = CachedIcon {
            hbitmap,
            size: key.1,
            color: color_rgb,
            last_used: tick,
        };
        cache.entries.insert(key, entry);
        return Some(CachedIcon {
            hbitmap,
            size: key.1,
            color: color_rgb,
            last_used: tick,
        });
    }
    Some(CachedIcon {
        hbitmap,
        size: key.1,
        color: color_rgb,
        last_used: 0,
    })
}

/// Draws a cached SVG raster onto a GDI device context using AlphaBlend.
///
/// # Safety
/// `hdc` must be a valid GDI device context owned by the calling UI thread.
pub unsafe fn draw_icon(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    icon: AtlasIcon,
    rect: &RECT,
    color_rgb: u32,
    size_px: i32,
) {
    let size = size_px.max(8);
    let Some(entry) = (unsafe { bitmap_for(icon, size, color_rgb) }) else {
        return;
    };
    let left = rect.left + (rect.right - rect.left - entry.size) / 2;
    let top = rect.top + (rect.bottom - rect.top - entry.size) / 2;
    let memory = unsafe { CreateCompatibleDC(None) };
    let old = unsafe { SelectObject(memory, HGDIOBJ(entry.hbitmap as *mut _)) };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let _ = unsafe {
        AlphaBlend(
            hdc, left, top, entry.size, entry.size, memory, 0, 0, entry.size, entry.size, blend,
        )
    };
    unsafe {
        let _ = SelectObject(memory, old);
        let _ = DeleteDC(memory);
    }
}

pub fn clear_cache() {
    if let Ok(mut cache) = cache().lock() {
        cache.clock = 0;
        for (_, entry) in cache.entries.drain() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(entry.hbitmap as *mut _));
            }
        }
    }
}

/// Drop cached icon surfaces that do not match the current physical DPI sizes.
pub fn retain_sizes(allowed: &[i32]) {
    if let Ok(mut cache) = cache().lock() {
        let stale: Vec<_> = cache
            .entries
            .keys()
            .filter(|(_, size, _)| !allowed.contains(size))
            .copied()
            .collect();
        for key in stale {
            if let Some(entry) = cache.entries.remove(&key) {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(entry.hbitmap as *mut _));
                }
            }
        }
    }
}

#[cfg(test)]
fn cache_len() -> usize {
    cache().lock().map(|cache| cache.entries.len()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sidebar_route_has_a_nonempty_svg_icon() {
        for path in [
            "/dashboard",
            "/products",
            "/clients",
            "/employees",
            "/attendance",
            "/quotes",
            "/quick-sale",
            "/invoices",
            "/reimbursements",
            "/receipts",
            "/vendors",
            "/bills",
            "/balance",
            "/cash-shifts",
            "/payroll",
            "/reports",
            "/inventory-ops",
            "/settings",
        ] {
            let icon = sidebar_icon(path);
            assert!(!spec(icon).paths.is_empty(), "{path}");
        }
    }

    #[test]
    fn svg_rasterizes_crisp_at_fractional_dpi_sizes() {
        for icon in [
            AtlasIcon::Dashboard,
            AtlasIcon::Products,
            AtlasIcon::Refresh,
        ] {
            for size in [16, 20, 24, 30, 36, 48] {
                let svg = svg_source(icon, size, 0x0f172a);
                let tree =
                    resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
                let mut pixmap = tiny_skia::Pixmap::new(size as u32, size as u32).unwrap();
                let scale = size as f32 / 24.0;
                let mut target = pixmap.as_mut();
                resvg::render(
                    &tree,
                    tiny_skia::Transform::from_scale(scale, scale),
                    &mut target,
                );
                assert!(pixmap.data().chunks_exact(4).any(|pixel| pixel[3] > 0));
            }
        }
    }

    #[test]
    fn icon_cache_is_bounded_lru_and_prunes_old_dpi_sizes() {
        unsafe {
            clear_cache();
            for index in 0..(ICON_CACHE_CAPACITY + 12) {
                let _ = bitmap_for(AtlasIcon::Dashboard, 16, 0x100000 + index as u32);
            }
            assert_eq!(cache_len(), ICON_CACHE_CAPACITY);
            let oldest_evicted = cache()
                .lock()
                .map(|cache| {
                    !cache
                        .entries
                        .contains_key(&(AtlasIcon::Dashboard, 16, 0x100000))
                })
                .unwrap_or(false);
            assert!(oldest_evicted);
            let _ = bitmap_for(AtlasIcon::Products, 24, 0x0f172a);
            retain_sizes(&[24]);
            let only_current = cache()
                .lock()
                .map(|cache| {
                    cache.entries.len() == 1
                        && cache
                            .entries
                            .contains_key(&(AtlasIcon::Products, 24, 0x0f172a))
                })
                .unwrap_or(false);
            assert!(only_current);
            clear_cache();
            assert_eq!(cache_len(), 0);
        }
    }
}

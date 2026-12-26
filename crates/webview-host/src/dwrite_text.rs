//! DirectWrite/Direct2D text for opaque GDI surfaces.
//! Keeps atlas SVG icons/rendering in resvg/tiny-skia while replacing GDI
//! DrawTextW for Latin UI text with ClearType DirectWrite layouts.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE, D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC;
use windows::core::w;

struct Engine {
    dwrite: IDWriteFactory,
    target: ID2D1DCRenderTarget,
    formats: HashMap<(i32, i32, bool, bool), IDWriteTextFormat>,
}

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
}

fn engine_init() -> Option<Engine> {
    let factory: ID2D1Factory =
        unsafe { D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
            .ok()?;
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_IGNORE,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    };
    let target = unsafe { factory.CreateDCRenderTarget(&props) }.ok()?;
    let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.ok()?;
    Some(Engine {
        dwrite,
        target,
        formats: HashMap::new(),
    })
}

pub struct TextStyle {
    pub size_px: f32,
    pub weight: i32,
    pub center: bool,
    pub ellipsis: bool,
}

/// Draw DirectWrite text directly into an existing HDC (opaque background).
/// Returns false on any initialization failure so the caller can fall back to
/// GDI rather than dropping the glyphs.
///
/// # Safety
/// `hdc` must be a valid GDI device context owned by the calling UI thread,
/// and its surface must already contain an opaque background.
pub unsafe fn draw_text(
    hdc: HDC,
    text: &str,
    rect: &RECT,
    color: COLORREF,
    style: TextStyle,
) -> bool {
    if text.is_empty() || rect.right <= rect.left || rect.bottom <= rect.top {
        return true;
    }
    ENGINE.with(|cell| {
        let mut guard = cell.borrow_mut();
        if guard.is_none() {
            *guard = engine_init();
        }
        let Some(engine) = guard.as_mut() else {
            return false;
        };
        let key = (
            (style.size_px * 4.0).round() as i32,
            style.weight,
            style.center,
            style.ellipsis,
        );
        if !engine.formats.contains_key(&key) {
            let Ok(format) = (unsafe {
                engine.dwrite.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT(style.weight),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    style.size_px,
                    w!("en-us"),
                )
            }) else {
                return false;
            };
            let _ = unsafe { format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP) };
            let _ = unsafe {
                format.SetTextAlignment(if style.center {
                    DWRITE_TEXT_ALIGNMENT_CENTER
                } else {
                    DWRITE_TEXT_ALIGNMENT_LEADING
                })
            };
            let _ = unsafe { format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER) };
            if style.ellipsis {
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                if let Ok(sign) = unsafe { engine.dwrite.CreateEllipsisTrimmingSign(&format) } {
                    let _ = unsafe { format.SetTrimming(&trimming, Some(&sign)) };
                }
            }
            engine.formats.insert(key, format);
        }
        let Some(format) = engine.formats.get(&key) else {
            return false;
        };
        // COLORREF is 0x00BBGGRR: red is the low byte. D2D consumes RGB,
        // not BGRA byte order.
        let red = color.0 & 0xff;
        let green = (color.0 >> 8) & 0xff;
        let blue = (color.0 >> 16) & 0xff;
        let text_color = D2D1_COLOR_F {
            r: red as f32 / 255.0,
            g: green as f32 / 255.0,
            b: blue as f32 / 255.0,
            a: 1.0,
        };
        let bind_rect = RECT {
            left: 0,
            top: 0,
            right: rect.right.max(1),
            bottom: rect.bottom.max(1),
        };
        // D2D coordinates are relative to the bound DC origin. The GDI
        // memory bitmap always starts at (0,0), so the text rectangle maps
        // directly into D2D pixels at physical DPI.
        let layout = D2D_RECT_F {
            left: rect.left as f32,
            top: rect.top as f32,
            right: rect.right as f32,
            bottom: rect.bottom as f32,
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            if engine.target.BindDC(hdc, &bind_rect).is_err() {
                return false;
            }
            engine
                .target
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
            engine.target.BeginDraw();
            let Ok(brush) = engine.target.CreateSolidColorBrush(&text_color, None) else {
                let _ = engine.target.EndDraw(None, None);
                return false;
            };
            engine.target.DrawText(
                &wide,
                format,
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            engine.target.EndDraw(None, None).is_ok()
        }
    })
}

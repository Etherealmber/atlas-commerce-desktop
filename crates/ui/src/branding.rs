//! Brand artwork painted from pre-processed alpha masks.
//!
//! The supplied brand PNGs (white artwork on black, and the inverse) are
//! reduced to raw 8-bit coverage masks under `assets/branding/`: each file is
//! a little-endian `u32` width, a little-endian `u32` height, then one
//! coverage byte per pixel. A mask carries no colour, so the same texture is
//! tinted near-black in light mode and paper white in dark mode through mesh vertex colours.
//!
//! Keeping the artwork as coverage masks avoids a runtime image decoder: the
//! masks are embedded with `include_bytes!` and uploaded to the GPU once per
//! egui context, cached in context temp memory.

use egui::{
    Color32, ColorImage, Pos2, Rect, Sense, Shape, TextureHandle, TextureOptions, Ui, Vec2,
};

use crate::theme::Palette;

/// Coverage mask of the sunburst symbol alone, square (256 px).
const MARK_MASK: &[u8] = include_bytes!("../assets/branding/atlas-mark.mask");
/// Coverage mask of the full lockup (sunburst + the “Atlas” wordmark),
/// 768 × 248 px.
const WORDMARK_MASK: &[u8] = include_bytes!("../assets/branding/atlas-wordmark.mask");

const CACHE_ID: &str = "atlas-brand-textures";

/// GPU textures for the two brand masks, created once per egui context.
#[derive(Default, Clone)]
struct BrandTextures {
    mark: Option<TextureHandle>,
    wordmark: Option<TextureHandle>,
}

fn which(cache: &mut BrandTextures, wordmark: bool) -> &mut Option<TextureHandle> {
    if wordmark {
        &mut cache.wordmark
    } else {
        &mut cache.mark
    }
}

/// Decodes a coverage mask (`u32` width, `u32` height, then coverage bytes)
/// into a white RGBA image whose alpha channel is the coverage.
fn coverage_image(bytes: &[u8]) -> ColorImage {
    let width = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let height = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let mask = &bytes[8..];
    debug_assert_eq!(mask.len(), width * height, "brand mask size mismatch");
    let pixels = mask
        .iter()
        .map(|&coverage| Color32::from_rgba_unmultiplied(255, 255, 255, coverage))
        .collect();
    ColorImage::new([width, height], pixels)
}

/// Returns a cloned (cheap, `Arc`-backed) texture handle for a mask,
/// uploading it on first use.
fn texture(ui: &Ui, wordmark: bool) -> TextureHandle {
    let bytes = if wordmark { WORDMARK_MASK } else { MARK_MASK };
    let name = if wordmark {
        "atlas-wordmark"
    } else {
        "atlas-mark"
    };
    let ctx = ui.ctx();
    let cached = ctx.data_mut(|data| {
        let cache = data.get_temp_mut_or_default::<BrandTextures>(egui::Id::unique(CACHE_ID));
        which(cache, wordmark).clone()
    });
    if let Some(texture) = cached {
        return texture;
    }

    // Context::data_mut holds egui's context lock. load_texture also reads
    // that same context, so loading inside the closure deadlocks the first
    // frame (the splash paints this mark before the window appears).
    let loaded = ctx.load_texture(name, coverage_image(bytes), TextureOptions::LINEAR);
    ctx.data_mut(|data| {
        let cache = data.get_temp_mut_or_default::<BrandTextures>(egui::Id::unique(CACHE_ID));
        which(cache, wordmark).get_or_insert(loaded).clone()
    })
}

/// Paints a tinted texture over `rect`, mapping the whole texture onto it.
fn paint_tinted(ui: &Ui, rect: Rect, texture: &TextureHandle, tint: Color32) {
    let mut mesh = egui::epaint::Mesh::with_texture(texture.id());
    mesh.vertices = vec![
        egui::epaint::Vertex {
            pos: rect.left_top(),
            uv: Pos2::new(0.0, 0.0),
            color: tint,
        },
        egui::epaint::Vertex {
            pos: rect.right_top(),
            uv: Pos2::new(1.0, 0.0),
            color: tint,
        },
        egui::epaint::Vertex {
            pos: rect.left_bottom(),
            uv: Pos2::new(0.0, 1.0),
            color: tint,
        },
        egui::epaint::Vertex {
            pos: rect.right_bottom(),
            uv: Pos2::new(1.0, 1.0),
            color: tint,
        },
    ];
    mesh.indices = vec![0, 1, 2, 2, 1, 3];
    ui.painter().add(Shape::Mesh(mesh.into()));
}

fn brand_color(palette: &Palette) -> Color32 {
    if palette.dark {
        Color32::from_rgb(250, 250, 250)
    } else {
        Color32::from_rgb(10, 10, 10)
    }
}

/// The square sunburst symbol, `size` pixels wide, in the palette accent
/// (paper white in dark mode, near-black in light mode).
pub fn mark(ui: &mut Ui, palette: &Palette, size: f32) {
    let texture = texture(ui, false);
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_tinted(ui, rect, &texture, brand_color(palette));
}

/// Paint the brand mark in a fixed color on a known background, such as a QR code.
pub(crate) fn mark_tinted(ui: &Ui, rect: Rect, color: Color32) {
    let texture = texture(ui, false);
    paint_tinted(ui, rect, &texture, color);
}

/// The full horizontal lockup (sunburst + “Atlas”) at a given height; the
/// width follows the mask aspect ratio. Tinted for the active theme.
pub fn lockup(ui: &mut Ui, palette: &Palette, height: f32) {
    let texture = texture(ui, true);
    let [tex_w, tex_h] = texture.resolution();
    let width = height * tex_w as f32 / tex_h as f32;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    paint_tinted(ui, rect, &texture, brand_color(palette));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opaque_pixels(image: &ColorImage) -> usize {
        image
            .pixels()
            .iter()
            .filter(|pixel| pixel.a() > 200)
            .count()
    }

    #[test]
    fn brand_color_follows_mode_not_system_accent() {
        assert_eq!(
            brand_color(&Palette::dark()),
            Color32::from_rgb(250, 250, 250)
        );
        let mut light = Palette::light();
        light.accent = Color32::BLUE;
        assert_eq!(brand_color(&light), Color32::from_rgb(10, 10, 10));
    }

    #[test]
    fn first_brand_frame_does_not_reenter_the_context_lock() {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ctx = egui::Context::default();
            let mut ids = None;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mark = texture(ui, false).id();
                    let mark_again = texture(ui, false).id();
                    let wordmark = texture(ui, true).id();
                    let wordmark_again = texture(ui, true).id();
                    ids = Some((mark, mark_again, wordmark, wordmark_again));
                });
            });
            output.textures_delta.set.clear();
            output.textures_delta.free.clear();
            sender.send(ids).unwrap();
        });
        let ids = receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the first brand frame must not deadlock")
            .expect("the brand textures must be created");
        assert_eq!(ids.0, ids.1);
        assert_eq!(ids.2, ids.3);
        assert_ne!(ids.0, ids.2);
    }

    #[test]
    fn masks_decode_with_their_committed_geometry() {
        let mark = coverage_image(MARK_MASK);
        assert_eq!(mark.resolution(), [256, 256]);
        let wordmark = coverage_image(WORDMARK_MASK);
        assert_eq!(wordmark.resolution(), [768, 248]);
        // Both masks carry real artwork while keeping most pixels empty.
        assert!(opaque_pixels(&mark) > 1_000);
        assert!(opaque_pixels(&mark) < mark.resolution()[0] * mark.resolution()[1] / 2);
        assert!(opaque_pixels(&wordmark) > 1_000);
        // The sunburst is an open ring: a point well inside its inner
        // radius stays transparent. The exact centre is not asserted: the
        // 3 o'clock dash's rounded cap reaches close to it in the artwork.
        let interior = mark.pixels()[128 * 256 + 114];
        assert_eq!(interior.to_tuple(), (0, 0, 0, 0));
        // A fully opaque texel keeps its white source colour; the tint is
        // applied later through the mesh vertex colour. Anti-aliased texels
        // are premultiplied by Color32, so only the alpha-255 case is exact.
        let opaque = mark.pixels().iter().find(|pixel| pixel.a() == 255).unwrap();
        assert_eq!((opaque.r(), opaque.g(), opaque.b()), (255, 255, 255));
    }
}

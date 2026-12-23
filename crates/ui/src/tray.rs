//! System tray: keeps the app running with the window closed and offers
//! Show / Quick stats / Quit. French labels are rebuilt when the language
//! changes via [`TrayHandle::set_labels`].

use fastframe_tray::{Config, Event, MenuItem, Tray};

use crate::i18n::Locale;
use crate::t;

/// Commands the tray sends to the UI thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    Show,
    QuickStats,
    Quit,
}

/// Menu item ids; stable strings the tray keeps referencing.
const ID_SHOW: &str = "show";
const ID_STATS: &str = "stats";
const ID_QUIT: &str = "quit";

/// Owns the fastframe tray and translates its events into commands.
pub struct TrayHandle {
    tray: Tray,
}

impl TrayHandle {
    /// Spawns the tray icon. Returns `None` on platforms/sessions without a
    /// tray host, which the app treats as "close quits". The fastframe tray
    /// keeps its own event channel; [`Self::drain`] reads it on the UI
    /// thread, so the handle must live inside the app, not a worker thread.
    #[must_use]
    pub fn spawn(locale: Locale, wake: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        let config = config_for(locale);
        Some(Self {
            tray: Tray::spawn(config, wake)?,
        })
    }

    /// Whether a panel or notification area currently shows the item.
    #[must_use]
    pub fn is_shown(&self) -> bool {
        self.tray.is_shown()
    }

    /// Creates the macOS menu-bar item while no window exists yet (a hidden
    /// start at login). No-op on the other platforms.
    pub fn create_item(&mut self) {
        self.tray.create_item();
    }

    /// (Re)attaches the macOS status item once a window exists. No-op
    /// elsewhere.
    pub fn attach(&mut self) {
        self.tray.attach();
    }

    /// Drains events that arrived since the last frame.
    pub fn drain(&mut self) -> Vec<TrayCommand> {
        self.tray
            .events()
            .into_iter()
            .filter_map(|event| match event {
                Event::Show | Event::Toggle => Some(TrayCommand::Show),
                Event::Menu(ID_SHOW) => Some(TrayCommand::Show),
                Event::Menu(ID_STATS) => Some(TrayCommand::QuickStats),
                Event::Menu(ID_QUIT) => Some(TrayCommand::Quit),
                Event::Menu(_) => None,
                _ => None,
            })
            .collect()
    }

    /// Refreshes the menu labels after a language change.
    pub fn set_labels(&mut self, locale: Locale) {
        self.tray
            .set_label(ID_SHOW, t!(locale, "Show window").into_owned());
        self.tray
            .set_label(ID_STATS, t!(locale, "Quick stats").into_owned());
        self.tray
            .set_label(ID_QUIT, t!(locale, "Quit").into_owned());
        self.tray
            .set_tooltip(t!(locale, "Atlas Commerce Desktop").into_owned());
    }

    /// Enables or disables the quick-stats entry (no session = no stats).
    pub fn set_stats_enabled(&mut self, enabled: bool) {
        self.tray.set_enabled(ID_STATS, enabled);
    }
}

fn config_for(locale: Locale) -> Config {
    Config {
        id: "atlas-commerce-desktop",
        title: t!(locale, "Atlas Commerce Desktop").into_owned(),
        icon: draw_icon,
        template_icon: Some(draw_icon),
        themed_icon: true,
        menu: vec![
            MenuItem::action(ID_SHOW, t!(locale, "Show window").into_owned()),
            MenuItem::action(ID_STATS, t!(locale, "Quick stats").into_owned()),
            MenuItem::Separator,
            MenuItem::action(ID_QUIT, t!(locale, "Quit").into_owned()),
        ],
    }
}

/// Startup icon for window managers, before the app theme is known.
#[must_use]
pub fn window_icon() -> egui::IconData {
    window_icon_for_theme(false)
}

/// Window icon with a contrasting backing, so it stays visible on both light
/// and dark taskbars even when the OS taskbar differs from the app theme.
#[must_use]
pub fn window_icon_for_theme(dark: bool) -> egui::IconData {
    const SIZE: usize = 256;
    const MARK: usize = 180;
    const OFFSET: usize = (SIZE - MARK) / 2;
    let mark = draw_icon(MARK);
    let foreground: u8 = if dark { 250 } else { 10 };
    let background: u8 = if dark { 24 } else { 250 };
    let mut rgba = vec![0; SIZE * SIZE * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 + 0.5 - SIZE as f32 / 2.0;
            let dy = y as f32 + 0.5 - SIZE as f32 / 2.0;
            let coverage = (119.0 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            let alpha =
                if (OFFSET..OFFSET + MARK).contains(&x) && (OFFSET..OFFSET + MARK).contains(&y) {
                    mark[((y - OFFSET) * MARK + x - OFFSET) * 4 + 3]
                } else {
                    0
                };
            let mix = u16::from(alpha);
            let value =
                ((u16::from(foreground) * mix + u16::from(background) * (255 - mix)) / 255) as u8;
            let pixel = &mut rgba[(y * SIZE + x) * 4..][..4];
            pixel.copy_from_slice(&[value, value, value, (coverage * 255.0) as u8]);
        }
    }
    egui::IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    }
}

/// Draws the monochrome brand mark from its embedded coverage mask
/// (`assets/branding/atlas-mark.mask`: `u32` width, `u32` height, then one
/// coverage byte per pixel), area-averaged down to the requested size. The
/// tray framework repaints the silhouette white or black to match the panel
/// (see fastframe-tray's `IconColour`), so every pixel stays neutral
/// `#fafafa` with only its alpha carrying the shape.
#[must_use]
pub fn draw_icon(size: usize) -> Vec<u8> {
    let bytes = include_bytes!("../assets/branding/atlas-mark.mask");
    let mask_width = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let mask_height = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let mask = &bytes[8..];
    debug_assert_eq!(mask.len(), mask_width * mask_height);

    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        // Map each destination pixel onto its source rectangle, so a 256 px
        // mask stays anti-aliased at the tray's 32/36/64 px sizes.
        let src_y0 = y * mask_height / size;
        let src_y1 = ((y + 1) * mask_height / size).max(src_y0 + 1);
        for x in 0..size {
            let src_x0 = x * mask_width / size;
            let src_x1 = ((x + 1) * mask_width / size).max(src_x0 + 1);
            let mut total = 0u32;
            let mut count = 0u32;
            for src_y in src_y0..src_y1 {
                let row = src_y * mask_width;
                for src_x in src_x0..src_x1 {
                    total += u32::from(mask[row + src_x]);
                    count += 1;
                }
            }
            let index = (y * size + x) * 4;
            // Neutral white: IconColour::White keeps it, Black inverts it.
            rgba[index] = 0xfa;
            rgba[index + 1] = 0xfa;
            rgba[index + 2] = 0xfa;
            rgba[index + 3] = (total / count) as u8;
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    #[test]
    fn window_icons_remain_visible_and_follow_theme() {
        let light = super::window_icon_for_theme(false);
        let dark = super::window_icon_for_theme(true);
        assert_eq!(light.rgba[3], 0);
        assert_eq!(dark.rgba[3], 0);
        let light_pixels = light.rgba.as_chunks::<4>().0;
        let dark_pixels = dark.rgba.as_chunks::<4>().0;
        assert!(light_pixels.iter().any(|p| p[3] == 255 && p[0] == 10));
        assert!(dark_pixels.iter().any(|p| p[3] == 255 && p[0] == 250));
        assert_eq!(light_pixels[128 * 256 + 128][3], 255);
    }

    #[test]
    fn draw_icon_keeps_the_tile_silhouette_only() {
        let size = 64_usize;
        let rgba = super::draw_icon(size);
        assert_eq!(rgba.len(), size * size * 4);
        // Outside the rounded tile the mask is fully transparent.
        assert_eq!(rgba[3], 0);
        // The sunburst carries opaque, neutral-white pixels, and every red
        // channel is either the paper white or the zeroed transparent fill.
        let pixels = rgba.as_chunks::<4>().0;
        assert!(pixels.iter().any(|pixel| pixel[3] > 200));
        assert!(pixels.iter().all(|pixel| pixel[0] == 0xfa || pixel[0] == 0));
    }
}

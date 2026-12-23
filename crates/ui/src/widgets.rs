//! Small reusable components: pills, cards, dialogs, buttons and banners.
//! They translate the web app's directives (compact pills, right-aligned
//! dialog actions, one zinc palette) into egui.

use egui::{Color32, RichText, Sense, Stroke, TextWrapMode, UiBuilder};

use crate::icons::Icon;
use crate::theme::Palette;

/// Layouts used by the web's page-specific loading placeholders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageSkeleton {
    Dashboard,
    Products,
    Kpis3List,
    Kpis4List,
    TableOnly,
    Balance,
    Reports,
    InventoryOps,
    Payroll,
    CashShifts,
    Attendance,
    Actions,
    Settings,
    About,
    Changelog,
    AgentThread,
}

/// Draw a structural, text-free loading state. Each block is clipped to its
/// own bounds and the moving highlight is entirely disabled for
/// reduced-motion users. `time` is egui's monotonic frame time in seconds.
pub fn draw_page_skeleton(
    ui: &mut egui::Ui,
    palette: &Palette,
    variant: PageSkeleton,
    time: f64,
    reduced_motion: bool,
) {
    if !reduced_motion {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(80));
    }
    let width = ui.available_width().max(0.0);
    let metrics: usize = match variant {
        PageSkeleton::Dashboard
        | PageSkeleton::Kpis4List
        | PageSkeleton::CashShifts
        | PageSkeleton::Payroll
        | PageSkeleton::Balance => 4,
        PageSkeleton::Kpis3List | PageSkeleton::Attendance | PageSkeleton::InventoryOps => 3,
        _ => 0,
    };
    if metrics > 0 {
        let columns = if width >= 700.0 {
            metrics
        } else if width >= 360.0 {
            2
        } else {
            1
        };
        let rows = metrics.div_ceil(columns);
        for row in 0..rows {
            let count = (metrics - row * columns).min(columns);
            ui.columns(columns, |items| {
                for column in items.iter_mut().take(count) {
                    skeleton_block(column, palette, 92.0, time, reduced_motion, true);
                }
            });
            ui.add_space(10.0);
        }
    }
    match variant {
        PageSkeleton::Dashboard => {
            let (chart, _) = ui.allocate_exact_size(egui::vec2(width, 190.0), Sense::hover());
            paint_skeleton_block(ui, palette, chart, time, reduced_motion, false);
            let inner_width = (chart.width() - 32.0).max(0.0);
            for (index, ratio) in [0.32, 0.55, 0.43, 0.7, 0.58, 0.8].into_iter().enumerate() {
                let bar = egui::Rect::from_min_size(
                    egui::pos2(
                        chart.left() + 16.0 + index as f32 * inner_width / 6.0,
                        chart.bottom() - 20.0 - 130.0 * ratio,
                    ),
                    egui::vec2(inner_width / 12.0, 130.0 * ratio),
                );
                ui.painter()
                    .rect_filled(bar, 4.0, palette.secondary.gamma_multiply(0.22));
            }
            ui.add_space(10.0);
            skeleton_rows(ui, palette, 3, 58.0, time, reduced_motion);
        }
        PageSkeleton::Products => product_list_skeleton(ui, palette, reduced_motion),
        PageSkeleton::AgentThread => {
            for index in 0..3 {
                let row_width = width * if index % 2 == 0 { 0.86 } else { 0.68 };
                let (row, _) = ui.allocate_exact_size(egui::vec2(width, 66.0), Sense::hover());
                let x = if index % 2 == 0 {
                    row.left()
                } else {
                    row.right() - row_width
                };
                let rect = egui::Rect::from_min_size(
                    egui::pos2(x, row.top()),
                    egui::vec2(row_width, 58.0),
                );
                paint_skeleton_block(ui, palette, rect, time, reduced_motion, true);
            }
        }
        PageSkeleton::Settings => skeleton_rows(ui, palette, 5, 74.0, time, reduced_motion),
        PageSkeleton::About | PageSkeleton::Changelog => {
            skeleton_rows(ui, palette, 4, 96.0, time, reduced_motion)
        }
        PageSkeleton::Reports => skeleton_rows(ui, palette, 4, 100.0, time, reduced_motion),
        PageSkeleton::Actions => skeleton_rows(ui, palette, 5, 76.0, time, reduced_motion),
        PageSkeleton::InventoryOps => skeleton_rows(ui, palette, 4, 80.0, time, reduced_motion),
        PageSkeleton::Balance
        | PageSkeleton::Payroll
        | PageSkeleton::CashShifts
        | PageSkeleton::Attendance
        | PageSkeleton::Kpis3List
        | PageSkeleton::Kpis4List
        | PageSkeleton::TableOnly => {
            skeleton_rows(ui, palette, 5, 58.0, time, reduced_motion);
        }
    }
}

fn skeleton_rows(
    ui: &mut egui::Ui,
    palette: &Palette,
    rows: usize,
    height: f32,
    time: f64,
    reduced_motion: bool,
) {
    for _ in 0..rows {
        skeleton_block(ui, palette, height, time, reduced_motion, true);
        ui.add_space(6.0);
    }
}

fn skeleton_block(
    ui: &mut egui::Ui,
    palette: &Palette,
    height: f32,
    time: f64,
    reduced_motion: bool,
    lines: bool,
) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().max(0.0), height),
        Sense::hover(),
    );
    paint_skeleton_block(ui, palette, rect, time, reduced_motion, lines);
}

fn paint_skeleton_block(
    ui: &egui::Ui,
    palette: &Palette,
    rect: egui::Rect,
    time: f64,
    reduced_motion: bool,
    lines: bool,
) {
    ui.painter().rect_filled(rect, 14.0, palette.surface_active);
    if lines {
        let w = (rect.width() - 32.0).max(0.0);
        for (y, fraction) in [(15.0, 0.48), (33.0, 0.30)] {
            let line = egui::Rect::from_min_size(
                rect.min + egui::vec2(16.0_f32.min(rect.width()), y),
                egui::vec2((w * fraction).min(180.0), 8.0),
            );
            ui.painter()
                .rect_filled(line, 4.0, palette.secondary.gamma_multiply(0.22));
        }
    }
    if !reduced_motion && rect.width() > 0.0 && time.is_finite() {
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let sweep_width = (rect.width() * 0.25).clamp(30.0, 120.0);
        let travel = rect.width() + sweep_width * 2.0;
        let center = rect.left() - sweep_width + (time as f32 * 100.0).rem_euclid(travel);
        for i in 0..12 {
            let position = (i as f32 + 0.5) / 12.0;
            let alpha = ((1.0 - (position * 2.0 - 1.0).abs())
                * if palette.dark { 12.0 } else { 20.0 }) as u8;
            let stripe = egui::Rect::from_min_size(
                egui::pos2(
                    center - sweep_width / 2.0 + position * sweep_width,
                    rect.top(),
                ),
                egui::vec2(sweep_width / 12.0 + 1.0, rect.height()),
            );
            painter.rect_filled(stripe, 0.0, Color32::from_white_alpha(alpha));
        }
    }
}

/// A loading placeholder for product rows, with a thumbnail, identity and
/// action shapes matching the catalogue instead of generic text-only rows.
pub fn product_list_skeleton(ui: &mut egui::Ui, palette: &Palette, reduced_motion: bool) {
    if !reduced_motion {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(80));
    }
    let time = ui.input(|input| input.time);
    let ink = palette.secondary.gamma_multiply(0.24);
    let width = ui.available_width().max(0.0);
    for _ in 0..5 {
        let height = if width >= 1120.0 { 72.0 } else { 112.0 };
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
        paint_skeleton_block(ui, palette, rect, time, reduced_motion, false);
        let painter = ui.painter();
        painter.rect_filled(
            egui::Rect::from_min_size(rect.min + egui::vec2(16.0, 16.0), egui::vec2(36.0, 36.0)),
            8.0,
            ink,
        );
        let text_width = (width - 88.0).clamp(0.0, 220.0);
        for (offset, ratio) in [(21.0, 1.0), (40.0, 0.6)] {
            painter.rect_filled(
                egui::Rect::from_min_size(
                    rect.min + egui::vec2(64.0, offset),
                    egui::vec2(text_width * ratio, 8.0),
                ),
                4.0,
                ink,
            );
        }
        if width > 220.0 {
            let y = if height > 72.0 {
                rect.bottom() - 26.0
            } else {
                rect.center().y - 6.0
            };
            let x = if height > 72.0 {
                rect.left() + 16.0
            } else {
                rect.right() - 150.0
            };
            painter.rect_filled(
                egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(110.0, 12.0)),
                6.0,
                ink,
            );
        }
        ui.add_space(8.0);
    }
}

/// Draws content inside a fixed rectangle without moving the parent's
/// cursor: overlays, toasts and the custom title bar live outside the flow.
pub fn overlay_at<R>(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
    content(&mut child)
}

/// Paints the modal scrim and reports whether the click landed on the scrim
/// itself (outside the dialog rect): the web pattern where an outside click
/// cancels the wizard and resets its form. Call it *before* the dialog
/// overlay so the dialog's own widgets win overlapping interactions. Both
/// the initial press and the release outside the dialog count, mirroring
/// the command palette's backdrop handling.
pub fn scrim_clicked(
    ui: &mut egui::Ui,
    screen: egui::Rect,
    dialog: egui::Rect,
    id: egui::Id,
) -> bool {
    let response = ui.interact(screen, id, egui::Sense::click());
    let pressed_outside = ui.ctx().input(|input| {
        input.pointer.any_pressed()
            && input
                .pointer
                .interact_pos()
                .is_some_and(|pos| !dialog.contains(pos))
    });
    let released_outside = response.clicked()
        && ui
            .input(|input| input.pointer.latest_pos())
            .is_some_and(|pos| !dialog.contains(pos));
    ui.painter()
        .rect_filled(screen, 0.0, egui::Color32::from_black_alpha(140));
    pressed_outside || released_outside
}

/// Runs `content` with text wrapping switched off. Action clusters on card
/// rows (price + button columns) keep their natural width this way instead
/// of being squeezed to a single character per line by a neighbouring label
/// that is allowed to wrap.
pub fn no_wrap_scope<R>(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope(|ui| {
        // The fork's Style carries `wrap_mode` (no legacy `wrap: bool`).
        ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
        content(ui)
    })
    .inner
}

/// A compact status pill such as the web app's stock badges.
pub fn pill(ui: &mut egui::Ui, text: impl AsRef<str>, fill: Color32, text_color: Color32) {
    // A frame in a centered horizontal row can inherit the row's entire
    // available height. Allocate the badge from its measured text instead.
    let galley = ui.painter().layout_no_wrap(
        text.as_ref().to_owned(),
        crate::fonts::semibold(12.0),
        text_color,
    );
    let size = galley.size() + egui::vec2(20.0, 6.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, 999.0, fill);
    ui.painter().rect_stroke(
        rect,
        999.0,
        Stroke::new(1.0, text_color.gamma_multiply(0.25)),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.min + egui::vec2(10.0, 3.0), galley, text_color);
}

/// Draws a small square icon tinted for the current palette.
pub fn icon(ui: &mut egui::Ui, which: Icon, tint: Color32, size: f32) {
    ui.add(which.image(tint, size));
}

// Kept as re-exports so all screens share the centralized button system.
pub use crate::buttons::{danger_button, primary_button, secondary_button};

/// A surface card with the palette's outline.
pub fn card(palette: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(crate::theme::RADIUS_CARD as f32)
        .inner_margin(egui::Margin::same(16))
}

/// Consistent update metadata for the dialog and Settings. Checksums are
/// metadata only: displaying one does not imply the binary has been verified.
pub fn update_metadata(
    ui: &mut egui::Ui,
    release: Option<&atlas_core::desktop_update::DesktopRelease>,
    palette: &Palette,
    locale: crate::i18n::Locale,
) {
    if let Some(release) = release {
        ui.label(
            RichText::new(format!(
                "CDN1 · {}",
                atlas_core::desktop_update::format_installer_size(release.size_bytes)
            ))
            .color(palette.secondary),
        );
        let short: String = release.sha256.chars().take(16).collect();
        ui.label(RichText::new(format!("SHA-256 : {short}…")).color(palette.secondary))
            .on_hover_text(&release.sha256);
        ui.label(
            RichText::new(crate::t!(locale, "CDN installation is not available yet."))
                .color(palette.warning),
        );
    } else {
        ui.label(
            RichText::new(crate::t!(
                locale,
                "GitHub · Size and SHA-256 are not provided by this manifest."
            ))
            .color(palette.secondary),
        );
    }
}

/// A floating menu card with a crisp border rather than a blurred halo.
pub fn pop_card(palette: &Palette) -> egui::Frame {
    card(palette)
}

/// A banner showing a verbatim worker error (or a local message).
pub fn error_banner(ui: &mut egui::Ui, message: impl AsRef<str>, palette: &Palette) {
    egui::Frame::NONE
        .fill(palette.finance_danger_soft)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(crate::theme::RADIUS_CONTROL as f32)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                icon(ui, Icon::CircleAlert, palette.danger, 18.0);
                ui.label(
                    RichText::new(message.as_ref())
                        .color(palette.text)
                        .size(13.5),
                );
            });
        });
}

/// A neutral information banner.
pub fn info_banner(ui: &mut egui::Ui, message: impl AsRef<str>, palette: &Palette) {
    egui::Frame::NONE
        .fill(palette.finance_info_soft)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(crate::theme::RADIUS_CONTROL as f32)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                icon(ui, Icon::Info, palette.accent, 18.0);
                ui.label(
                    RichText::new(message.as_ref())
                        .color(palette.text)
                        .size(13.5),
                );
            });
        });
}

/// A page title: DM Sans Bold 19 px, the web/Android `titleLarge` token.
pub fn page_title(ui: &mut egui::Ui, title: impl AsRef<str>, palette: &Palette) {
    ui.heading(
        RichText::new(title.as_ref())
            .color(palette.text)
            .font(crate::fonts::bold(19.0)),
    );
}

/// A labelled single-line field.
pub fn labelled_field(
    ui: &mut egui::Ui,
    label: impl AsRef<str>,
    value: &mut String,
    palette: &Palette,
    masked: bool,
) {
    ui.vertical(|ui| {
        ui.label(
            RichText::new(label.as_ref())
                .color(palette.secondary)
                .font(crate::fonts::medium(12.0)),
        );
        let edit = egui::TextEdit::singleline(value)
            .margin(egui::Margin::symmetric(14, 8))
            .clip_text(true);
        let edit = if masked { edit.password(true) } else { edit };
        // 44 px tall inputs: the parity spec's minimum interactive target.
        ui.add_sized(
            [ui.available_width(), crate::theme::TARGET_MIN_HEIGHT],
            edit,
        );
    });
}

/// A single-line search/filter input pre-sized to the 44 px interactive
/// target with the shared 14 px horizontal padding. The fork's TextEdit has
/// no `desired_height`, so the height is enforced through `add_sized`; the
/// call site only chooses the width and keeps any Enter-key handling.
pub fn search_field(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: impl Into<egui::WidgetText>,
    width: f32,
) -> egui::Response {
    let edit = egui::TextEdit::singleline(value)
        .hint_text(hint)
        .margin(egui::Margin::symmetric(14, 8))
        .clip_text(true);
    ui.add_sized([width, crate::theme::TARGET_MIN_HEIGHT], edit)
}

/// Right-aligned dialog action row (the web app always right-aligns them).
pub fn dialog_actions(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add_space(4.0);
        // Buttons keep their natural one-line width even in a narrow dialog.
        no_wrap_scope(ui, content);
    });
}

/// A modal-ish centered frame used by every dialog.
pub fn dialog_frame(palette: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(palette.overlay)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(crate::theme::RADIUS_LARGE as f32)
        .inner_margin(egui::Margin::same(22))
}

/// Renders in-app release notes line by line — bullets, headings and blank
/// lines — inside a bounded scroll area, instead of one long wrapping label.
pub fn release_notes(ui: &mut egui::Ui, notes: &str, palette: &Palette, max_height: f32) {
    egui::ScrollArea::vertical()
        .max_height(max_height)
        .id_salt(("release-notes", notes.len()))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for raw in notes.lines() {
                let line = raw.trim();
                if line.is_empty() {
                    ui.add_space(6.0);
                    continue;
                }
                // A heading only when the run of '#' is followed by a space
                // (or ends the line), so "#123 fix" stays ordinary text.
                let hashes = line.len() - line.trim_start_matches('#').len();
                let title = &line[hashes..];
                if hashes > 0 && (title.is_empty() || title.starts_with(' ')) {
                    ui.label(
                        RichText::new(title.trim())
                            .color(palette.text)
                            .strong()
                            .size(13.5),
                    );
                    continue;
                }
                if let Some(rest) = line
                    .strip_prefix("- ")
                    .or_else(|| line.strip_prefix("* "))
                    .or_else(|| line.strip_prefix('•'))
                {
                    // Wrapped row: long commit-style bullets stay inside the
                    // scroll area instead of overflowing past its right edge.
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(RichText::new("•").color(palette.accent));
                        ui.label(
                            RichText::new(rest.trim())
                                .color(palette.secondary)
                                .size(13.0),
                        );
                    });
                } else {
                    ui.label(RichText::new(line).color(palette.secondary).size(13.0));
                }
            }
        });
}

/// An empty-state block (icon + title + hint).
pub fn empty_state(
    ui: &mut egui::Ui,
    which: Icon,
    title: impl AsRef<str>,
    hint: impl AsRef<str>,
    palette: &Palette,
) {
    ui.vertical_centered(|ui| {
        ui.add_space(28.0);
        icon(ui, which, palette.dim, 40.0);
        ui.add_space(10.0);
        // Both strings must wrap in narrow panes (especially the agent
        // drawer); forcing one line can paint across adjacent panels.
        ui.add(
            egui::Label::new(
                RichText::new(title.as_ref())
                    .color(palette.secondary)
                    .strong(),
            )
            .wrap(),
        );
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(hint.as_ref()).color(palette.dim).size(13.0)).wrap());
    });
}

/// A clickable row (used by lists and menus).
pub fn row_button(ui: &mut egui::Ui, palette: &Palette, height: f32) -> egui::Response {
    let response = ui.allocate_response(egui::vec2(ui.available_width(), height), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(response.rect, 8.0, palette.surface_hover);
    }
    response
}

/// A circular, dark icon button in the Spotifast/Android style. The disk is
/// 44 px, the parity spec's minimum interactive target, and is dimmed when
/// disabled. Used by the shell's top bar (back/forward, bell…).
pub fn icon_circle_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    which: Icon,
    enabled: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::Vec2::splat(crate::theme::TARGET_MIN_HEIGHT),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let fill = if enabled && response.hovered() {
        palette.surface_hover
    } else {
        palette.surface
    };
    let face = rect.shrink(3.0);
    ui.painter().rect_filled(face, 255.0, fill);
    ui.painter().rect_stroke(
        face,
        255.0,
        Stroke::new(1.0, palette.outline),
        egui::StrokeKind::Inside,
    );
    let tint = if !enabled {
        palette.dim
    } else if response.hovered() {
        palette.text
    } else {
        palette.secondary
    };
    overlay_at(
        ui,
        egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(20.0)),
        |ui| icon(ui, which, tint, 19.0),
    );
    response
}

/// A profile picture: the user's remote avatar image clipped to a circle via
/// a triangle-fan mesh, with the monochrome initials disk painted while the
/// photo is still loading, on a fetch/decode error, or when no URL exists.
/// The HTTP texture is cached by the egui_extras loader across frames.
pub fn avatar(
    ui: &mut egui::Ui,
    url: Option<&str>,
    initial: &str,
    size: f32,
    fill: egui::Color32,
    text_color: egui::Color32,
    ring: egui::Color32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), Sense::click());
    let texture = url
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| {
            match ui.ctx().try_load_texture(
                value,
                egui::TextureOptions::LINEAR,
                egui::load::SizeHint::default(),
            ) {
                Ok(egui::load::TexturePoll::Ready { texture }) => Some(texture),
                Ok(egui::load::TexturePoll::Pending { .. }) | Err(_) => None,
            }
        });
    match texture {
        Some(texture) => paint_circle_photo(ui.painter(), rect, texture.id, ring),
        None => {
            ui.painter().circle_filled(rect.center(), size / 2.0, fill);
            let galley = ui.painter().layout_no_wrap(
                initial.to_owned(),
                egui::FontId::proportional(size * 0.42),
                text_color,
            );
            ui.painter().galley(
                egui::pos2(
                    rect.center().x - galley.size().x / 2.0,
                    rect.center().y - galley.size().y / 2.0,
                ),
                galley,
                text_color,
            );
            ui.painter()
                .circle_stroke(rect.center(), size / 2.0, egui::Stroke::new(1.0, ring));
        }
    }
    response
}

/// Draws a texture inside a circle using an indexed triangle fan so no
/// square corners escape the avatar slot, then a hairline ring so a bright
/// photo never blends into a bright surface.
fn paint_circle_photo(
    painter: &egui::Painter,
    rect: egui::Rect,
    texture_id: egui::TextureId,
    ring: egui::Color32,
) {
    const SEGMENTS: usize = 48;
    let center = rect.center();
    let radius = rect.width() / 2.0;
    let to_uv = |point: egui::Pos2| {
        egui::Pos2::new(
            (point.x - rect.left()) / rect.width(),
            (point.y - rect.top()) / rect.height(),
        )
    };
    let mut vertices = vec![egui::epaint::Vertex {
        pos: center,
        uv: to_uv(center),
        color: egui::Color32::WHITE,
    }];
    for index in 0..=SEGMENTS {
        let angle = index as f32 * std::f32::consts::TAU / SEGMENTS as f32;
        let point = egui::pos2(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        );
        vertices.push(egui::epaint::Vertex {
            pos: point,
            uv: to_uv(point),
            color: egui::Color32::WHITE,
        });
    }
    let mut indices = Vec::with_capacity(SEGMENTS * 3);
    for index in 1..=SEGMENTS as u32 {
        indices.extend_from_slice(&[0, index, index + 1]);
    }
    let mut mesh = egui::epaint::Mesh::with_texture(texture_id);
    mesh.indices = indices;
    mesh.vertices = vertices;
    painter.add(egui::Shape::Mesh(mesh.into()));
    painter.circle_stroke(center, radius, egui::Stroke::new(1.0, ring));
}

/// A high-contrast switch. Returns the click response;
/// the caller owns the bool.
pub fn switch(
    ui: &mut egui::Ui,
    value: &mut bool,
    palette: &Palette,
    reduced_motion: bool,
) -> egui::Response {
    // The track keeps the web's 42×24 visual, centred inside a 44 px hit
    // area so the toggle meets the minimum interactive-target rule.
    const TRACK_WIDTH: f32 = 42.0;
    const TRACK_HEIGHT: f32 = 24.0;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(crate::theme::TARGET_MIN_HEIGHT, 44.0),
        Sense::click(),
    );
    if response.clicked() {
        *value = !*value;
    }
    let track_rect =
        egui::Rect::from_center_size(rect.center(), egui::vec2(TRACK_WIDTH, TRACK_HEIGHT));
    let t = if reduced_motion {
        if *value { 1.0 } else { 0.0 }
    } else {
        ui.ctx().animate_bool_with_time_and_easing(
            response.id,
            *value,
            crate::motion::duration(crate::motion::FAST, false),
            crate::motion::standard,
        )
    };
    let track_off = palette.surface_active;
    let track = track_off.lerp_to_gamma(Color32::from_rgb(16, 185, 129), t);
    ui.painter()
        .rect_filled(track_rect, TRACK_HEIGHT / 2.0, track);
    let knob_radius = TRACK_HEIGHT / 2.0 - 3.0;
    let x = track_rect.left() + knob_radius + 3.0 + t * (TRACK_WIDTH - 2.0 * (knob_radius + 3.0));
    let knob_center = egui::pos2(x, track_rect.center().y);
    ui.painter().circle_filled(
        knob_center,
        knob_radius,
        if *value { Color32::WHITE } else { palette.text },
    );
    if *value && t > 0.9 {
        let stroke = Stroke::new(1.5, Color32::from_rgb(5, 120, 87));
        ui.painter().line_segment(
            [
                knob_center + egui::vec2(-3.5, 0.0),
                knob_center + egui::vec2(-1.0, 2.5),
            ],
            stroke,
        );
        ui.painter().line_segment(
            [
                knob_center + egui::vec2(-1.0, 2.5),
                knob_center + egui::vec2(4.0, -2.5),
            ],
            stroke,
        );
    }
    response
}

/// A SemiBold 16 px section header above a settings card (`titleMedium`).
pub fn section_header(ui: &mut egui::Ui, palette: &Palette, title: impl AsRef<str>) {
    ui.add_space(6.0);
    ui.label(
        RichText::new(title.as_ref())
            .color(palette.text)
            .font(crate::fonts::semibold(16.0)),
    );
    ui.add_space(8.0);
}

/// A settings row: bold title (+ optional dim description) on the left, a
/// custom control on the right.
pub fn setting_row<R>(
    ui: &mut egui::Ui,
    palette: &Palette,
    title: impl AsRef<str>,
    description: Option<&str>,
    control: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let label_width = (ui.available_width() * 0.54).max(120.0);
    let inner = ui
        .horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(label_width);
                ui.add_space(2.0);
                ui.label(
                    RichText::new(title.as_ref())
                        .color(palette.text)
                        .size(13.5)
                        .strong(),
                );
                if let Some(description) = description {
                    ui.add_space(2.0);
                    ui.label(RichText::new(description).color(palette.dim).size(11.5));
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control)
        })
        .inner;
    inner.inner
}

/// A title/description row with a switch on the right. Returns
/// whether the value changed this frame.
pub fn switch_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    title: impl AsRef<str>,
    description: Option<&str>,
    value: &mut bool,
    reduced_motion: bool,
) -> bool {
    let before = *value;
    setting_row(ui, palette, title, description, |ui| {
        switch(ui, value, palette, reduced_motion)
    });
    *value != before
}

/// Segmented pill selector (language, theme, channel, scopes…). `selected`
/// is `None` when no choice exists yet (e.g. a required scope with no
/// preselected default); the clicked value is returned.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    palette: &Palette,
    options: &[(&str, T)],
    selected: Option<T>,
) -> Option<T> {
    let mut picked = None;
    ui.horizontal(|ui| {
        for (label, value) in options {
            let is_selected = selected == Some(*value);
            let button = egui::Button::new(
                RichText::new(*label)
                    .color(if is_selected {
                        palette.on_accent
                    } else {
                        palette.text
                    })
                    .size(12.5),
            )
            .wrap_mode(TextWrapMode::Extend)
            .min_size(egui::vec2(0.0, crate::theme::TARGET_MIN_HEIGHT))
            .fill(if is_selected {
                palette.accent
            } else {
                palette.surface
            })
            .stroke(Stroke::new(1.0, palette.outline))
            .corner_radius(999.0);
            if ui.add(button).clicked() {
                picked = Some(*value);
            }
        }
    });
    picked
}

/// A floating action button (Android FAB) anchored to the window's bottom
/// right: 56 px accent disk, scale-in entrance and hover lift.
pub fn fab(
    ctx: &egui::Context,
    palette: &Palette,
    which: Icon,
    id_salt: impl std::hash::Hash + Copy + std::fmt::Debug,
    tooltip: &str,
    reduced_motion: bool,
) -> egui::Response {
    let id = egui::Id::unique(("atlas-fab", id_salt));
    // 220 ms scale-in on the shared standard curve (web motion `.22s`).
    let entrance = ctx.animate_bool_with_time_and_easing(
        egui::Id::unique(("atlas-fab-in", id_salt)),
        true,
        crate::motion::duration(crate::motion::FAST, reduced_motion),
        crate::motion::standard,
    );
    egui::Area::new(id)
        .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-24.0, -24.0))
        .order(egui::Order::Foreground)
        .interactable(true)
        .show(ctx, |ui| {
            let full = 56.0;
            let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(full), Sense::click());
            let hover = ctx.animate_bool_with_time_and_easing(
                egui::Id::unique(("atlas-fab-hover", id_salt)),
                response.hovered(),
                crate::motion::duration(crate::motion::FAST, reduced_motion),
                crate::motion::standard,
            );
            // Web press feedback: scale down to .96 while the pointer is
            // held, otherwise the hover lift to 1.06 applies. Reduced
            // motion keeps the disk at its rest size throughout.
            let press = if reduced_motion {
                1.0
            } else if response.is_pointer_button_down_on() {
                crate::motion::PRESS_SCALE
            } else {
                1.0 + 0.06 * hover
            };
            let scale = entrance * press;
            let size = full * scale;
            let center = rect.center();
            let draw_rect = egui::Rect::from_center_size(center, egui::Vec2::splat(size));
            // Soft shadow, then the accent disk.
            ui.painter().circle_filled(
                draw_rect.center() + egui::vec2(0.0, 2.0 * scale),
                size / 2.0,
                palette.shadow,
            );
            ui.painter()
                .circle_filled(draw_rect.center(), size / 2.0, palette.accent);
            overlay_at(
                ui,
                egui::Rect::from_center_size(center, egui::Vec2::splat(26.0)),
                |ui| icon(ui, which, palette.on_accent, 24.0),
            );
            // Register the hit target after the icon child: the child must
            // not swallow clicks in the centre of the floating button.
            ui.interact(rect, id.with("click"), Sense::click())
                .on_hover_text(tooltip)
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::CentralPanel;

    /// Headless frame: egui's `Context` runs without a backend, which is all
    /// these layout regressions need (no window, no renderer, no network).
    /// The fork names the entry point `run_ui` and does not return the
    /// closure's value, so the probe writes into a captured variable.
    fn run_headless<R: Default>(probe: impl FnOnce(&mut egui::Ui) -> R) -> R {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::fonts::definitions());
        let mut result = R::default();
        // run_ui takes an FnMut, so the FnOnce probe rides in an Option and
        // runs on the single headless frame.
        let mut probe = Some(probe);
        // This egui fork names the headless entry point `run_ui`.
        let mut output = ctx.run_ui(egui::RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(72.0, 220.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        if let Some(probe) = probe.take() {
                            result = probe(ui);
                        }
                    },
                );
            });
        });
        // The fork panics when a FullOutput with unapplied font/texture
        // deltas is dropped; headless layout tests never render them.
        output.textures_delta.set.clear();
        output.textures_delta.free.clear();
        result
    }

    #[test]
    fn skeleton_variants_lay_out_at_narrow_width_without_motion() {
        for variant in [
            PageSkeleton::Dashboard,
            PageSkeleton::Products,
            PageSkeleton::Kpis3List,
            PageSkeleton::Kpis4List,
            PageSkeleton::TableOnly,
            PageSkeleton::Balance,
            PageSkeleton::Reports,
            PageSkeleton::InventoryOps,
            PageSkeleton::Payroll,
            PageSkeleton::CashShifts,
            PageSkeleton::Attendance,
            PageSkeleton::Actions,
            PageSkeleton::Settings,
            PageSkeleton::About,
            PageSkeleton::Changelog,
            PageSkeleton::AgentThread,
        ] {
            let height: f32 = run_headless(|ui| {
                let start = ui.cursor().top();
                draw_page_skeleton(ui, &Palette::dark(), variant, 1.0, true);
                ui.cursor().top() - start
            });
            assert!(height > 0.0, "{variant:?} must reserve visible space");
        }
    }

    #[test]
    fn status_pill_stays_compact_in_a_tall_horizontal_row() {
        let height = run_headless(|ui| {
            ui.horizontal(|ui| {
                pill(
                    ui,
                    "51 unités",
                    egui::Color32::DARK_GREEN,
                    egui::Color32::WHITE,
                );
            })
            .response
            .rect
            .height()
        });
        assert!(height < 50.0, "pill unexpectedly filled row: {height}");
    }

    #[test]
    fn avatar_png_is_decoded_by_the_installed_image_loader() {
        use base64::Engine as _;
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        let bytes = base64::engine::general_purpose::STANDARD.decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg=="
        ).unwrap();
        let uri = "bytes://test-avatar.png";
        ctx.include_bytes(uri, bytes);
        // The native loader decodes on a background thread.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match ctx.try_load_image(uri, egui::load::SizeHint::default()) {
                Ok(egui::load::ImagePoll::Ready { .. }) => break,
                Ok(egui::load::ImagePoll::Pending { .. })
                    if std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Ok(egui::load::ImagePoll::Pending { .. }) => panic!("Avatar decoding timed out"),
                Err(error) => panic!("Avatar decoding failed: {error:?}"),
            }
        }
    }

    #[test]
    fn buttons_extend_instead_of_collapsing_in_narrow_rows() {
        // Each measurement gets its own headless frame: an overflowing
        // control must never widen the shared Ui seen by the other probe.
        // Both modes are set explicitly because this fork defaults to Extend.
        let (extended_width, extended_height) = run_headless(|ui| {
            let rect = ui
                .add(
                    egui::Button::new(RichText::new("Ajuster le stock"))
                        .wrap_mode(TextWrapMode::Extend),
                )
                .rect;
            (rect.width(), rect.height())
        });
        let wrapped_height: f32 = run_headless(|ui| {
            ui.add_sized(
                [72.0, 0.0],
                egui::Button::new(RichText::new("Ajuster le stock")).wrap_mode(TextWrapMode::Wrap),
            )
            .rect
            .height()
        });
        // The extending button keeps its natural one-line width and overflows
        // the starved column instead of stacking one word per line.
        assert!(
            extended_width > 72.0,
            "Extend buttons must keep their natural width, got {extended_width}"
        );
        assert!(
            wrapped_height > extended_height + 4.0,
            "the Wrap control must collapse to several lines, the Extend one stay single-line"
        );
    }

    #[test]
    fn no_wrap_scope_keeps_chrome_labels_on_one_line() {
        // Two independent headless frames, each starting at the same 72 pt
        // constraint, so neither label's layout can influence the other.
        let scoped_height = run_headless(|ui| {
            no_wrap_scope(ui, |ui| ui.label("Bons de livraison"))
                .rect
                .height()
        });
        let wrapped_height = run_headless(|ui| {
            ui.scope(|ui| {
                ui.style_mut().wrap_mode = Some(TextWrapMode::Wrap);
                ui.set_width(72.0);
                ui.label("Bons de livraison").rect.height()
            })
            .inner
        });
        assert!(
            scoped_height < wrapped_height,
            "no-wrap label must be shorter than an explicitly wrapped one"
        );
    }

    #[test]
    fn primary_button_sizes_to_its_text() {
        let width = run_headless(|ui| {
            // Drive the exact widget the dialogs and wizards use.
            let before = ui.min_rect().width();
            let _ = primary_button(ui, "Supprimer le produit", &Palette::dark(), true);
            ui.min_rect().width() - before
        });
        assert!(
            width > 120.0,
            "the full label must be measured, got {width}"
        );
    }
}

//! Shared design system: color tokens, typography and the handful of widgets
//! every page is built from (cards, buttons, chips, stat tiles, notices, the
//! navigation item, the dual-handle range slider, modals and toasts).
//!
//! Pages never hardcode colors or frame styles; they ask this module, so the
//! whole app reads as one system and a tweak here changes it everywhere.

use eframe::egui::{self, Color32, RichText, Stroke};
use std::time::{Duration, Instant};

// ── Color tokens ────────────────────────────────────────────────────────────

/// Window background behind the pages.
pub const BG: Color32 = Color32::from_rgb(0x12, 0x13, 0x16);
/// Navigation rail and status bar.
pub const RAIL: Color32 = Color32::from_rgb(0x17, 0x18, 0x1c);
/// Cards.
pub const SURFACE: Color32 = Color32::from_rgb(0x1d, 0x1e, 0x23);
/// Inputs, tiles and rows nested inside cards.
pub const SURFACE_2: Color32 = Color32::from_rgb(0x25, 0x26, 0x2c);
pub const SURFACE_HOVER: Color32 = Color32::from_rgb(0x2e, 0x2f, 0x36);
pub const BORDER: Color32 = Color32::from_rgb(0x30, 0x31, 0x38);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x45, 0x46, 0x4e);
pub const TEXT: Color32 = Color32::from_rgb(0xec, 0xe8, 0xe1);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0xa9, 0xa3, 0x9b);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(0x7a, 0x75, 0x6e);
/// osu!-pink accent: primary actions, selection, focus.
pub const ACCENT: Color32 = Color32::from_rgb(0xe0, 0x8e, 0xae);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0x3d, 0x2a, 0x34);
/// Text drawn on top of an ACCENT fill.
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x1c, 0x12, 0x17);
pub const SUCCESS: Color32 = Color32::from_rgb(0x84, 0xc2, 0x93);
pub const SUCCESS_SOFT: Color32 = Color32::from_rgb(0x1e, 0x2e, 0x23);
pub const WARNING: Color32 = Color32::from_rgb(0xe0, 0xae, 0x5f);
pub const WARNING_SOFT: Color32 = Color32::from_rgb(0x33, 0x2a, 0x1b);
pub const DANGER: Color32 = Color32::from_rgb(0xe2, 0x76, 0x7f);
pub const DANGER_SOFT: Color32 = Color32::from_rgb(0x36, 0x1f, 0x23);
pub const DANGER_FILL: Color32 = Color32::from_rgb(0xa8, 0x3c, 0x48);
pub const INFO: Color32 = Color32::from_rgb(0x8f, 0xb4, 0xe0);
pub const INFO_SOFT: Color32 = Color32::from_rgb(0x1e, 0x27, 0x33);

pub const RADIUS: f32 = 8.0;
pub const CARD_RADIUS: f32 = 10.0;
/// Vertical gap between cards on a page.
pub const GAP: f32 = 12.0;

// ── Icons (glyphs verified to exist in egui's bundled fonts) ──────────────

pub mod icon {
    pub const LIBRARY: &str = "🎵";
    pub const COLLECTIONS: &str = "📚";
    pub const FIX: &str = "🔧";
    pub const SHRINK: &str = "📦";
    pub const BACKGROUNDS: &str = "🖼";
    pub const SKINS: &str = "🎨";
    pub const CHECK: &str = "✔";
    pub const CROSS: &str = "✖";
    pub const WARN: &str = "⚠";
    pub const INFO: &str = "ℹ";
    pub const SEARCH: &str = "🔍";
    pub const FOLDER: &str = "📂";
    pub const PLAY: &str = "▶";
    pub const PAUSE: &str = "⏸";
    pub const STOP: &str = "⏹";
    pub const REFRESH: &str = "🔄";
    pub const UNDO: &str = "↺";
    pub const ADD: &str = "➕";
    pub const DOWN: &str = "⏷";
    pub const MORE: &str = "☰";
    pub const MUSIC: &str = "🎵";
    pub const GEAR: &str = "⚙";
}

// ── Theme ──────────────────────────────────────────────────────────────────

pub fn apply_theme(ctx: &egui::Context) {
    use egui::{FontFamily, FontId, TextStyle};

    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (
            TextStyle::Heading,
            FontId::new(20.0, FontFamily::Proportional),
        ),
        (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(13.5, FontFamily::Proportional),
        ),
        (
            TextStyle::Small,
            FontId::new(11.5, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(12.5, FontFamily::Monospace),
        ),
    ]
    .into();

    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 5.0);
    style.spacing.interact_size = egui::vec2(40.0, 28.0);
    style.spacing.icon_width = 16.0;
    style.spacing.icon_spacing = 6.0;

    let mut visuals = egui::Visuals::dark();
    // No override: explicit colors (muted labels, hint text, colored
    // buttons) must keep working, so the base text color comes from the
    // widget strokes below instead.
    visuals.override_text_color = None;
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = SURFACE_2;
    visuals.faint_bg_color = SURFACE_2;
    visuals.code_bg_color = SURFACE_2;
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = ACCENT_SOFT;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = DANGER;
    visuals.window_rounding = egui::Rounding::same(12.0);
    visuals.menu_rounding = egui::Rounding::same(RADIUS);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.window_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 8.0),
        blur: 24.0,
        spread: 0.0,
        color: Color32::from_black_alpha(120),
    };
    visuals.popup_shadow = visuals.window_shadow;
    visuals.slider_trailing_fill = true;

    let rounding = egui::Rounding::same(RADIUS - 2.0);
    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = SURFACE;
    widgets.noninteractive.weak_bg_fill = SURFACE;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    widgets.noninteractive.rounding = rounding;
    widgets.inactive.bg_fill = SURFACE_2;
    widgets.inactive.weak_bg_fill = SURFACE_2;
    widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    widgets.inactive.rounding = rounding;
    widgets.hovered.bg_fill = SURFACE_HOVER;
    widgets.hovered.weak_bg_fill = SURFACE_HOVER;
    widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    widgets.hovered.fg_stroke = Stroke::new(1.5_f32, TEXT);
    widgets.hovered.rounding = rounding;
    widgets.hovered.expansion = 0.0;
    widgets.active.bg_fill = ACCENT_SOFT;
    widgets.active.weak_bg_fill = ACCENT_SOFT;
    widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    widgets.active.fg_stroke = Stroke::new(1.5_f32, TEXT);
    widgets.active.rounding = rounding;
    widgets.active.expansion = 0.0;
    widgets.open = widgets.active;
    style.visuals = visuals;
    ctx.set_style(style);
}

// ── Text helpers ───────────────────────────────────────────────────────────

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).color(TEXT_MUTED)
}

pub fn faint(text: impl Into<String>) -> RichText {
    RichText::new(text).color(TEXT_FAINT)
}

/// Wrapping secondary text, the default for descriptions and hints.
pub fn hint(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.add(egui::Label::new(muted(text)).wrap(true));
}

/// Small uppercase group label (navigation sections, form groups).
pub fn overline(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text.to_uppercase())
            .size(10.5)
            .color(TEXT_FAINT)
            .strong(),
    );
}

// ── Buttons ────────────────────────────────────────────────────────────────

/// The one emphasized action of a card or page.
pub fn primary(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).strong().color(ON_ACCENT))
        .fill(ACCENT)
        .stroke(Stroke::NONE)
}

/// Irreversible actions (deleting files or collections).
pub fn danger(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
        .fill(DANGER_FILL)
        .stroke(Stroke::NONE)
}

/// A destructive action that still needs a confirmation: outlined, so it
/// never competes with the primary action next to it.
pub fn danger_outline(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).color(DANGER))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::new(1.0_f32, DANGER_FILL))
}

/// Text-only button for low-emphasis actions ("Change folder", "Clear").
pub fn link(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(ACCENT)).frame(false))
}

/// Text-only button in the muted color, for tertiary actions.
pub fn quiet(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    ui.add(egui::Button::new(muted(text)).frame(false))
}

// ── Containers ─────────────────────────────────────────────────────────────

pub fn card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .rounding(CARD_RADIUS)
        .inner_margin(egui::Margin::same(16.0))
}

/// A full-width card.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    card_frame()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Inset container inside a card: lists, previews, tiles.
pub fn inset_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(SURFACE_2)
        .rounding(RADIUS)
        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
}

/// Title row of a card, with an optional step number ("1", "2" …) so
/// multi-step pages read top to bottom as a sequence.
pub fn card_title(ui: &mut egui::Ui, step: Option<u8>, title: &str, subtitle: &str) {
    ui.horizontal(|ui| {
        if let Some(step) = step {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 11.0, ACCENT_SOFT);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                step.to_string(),
                egui::FontId::proportional(12.0),
                ACCENT,
            );
        }
        ui.label(RichText::new(title).size(16.0).strong());
    });
    if !subtitle.is_empty() {
        hint(ui, subtitle);
    }
    ui.add_space(4.0);
}

/// Page title + one-line description. Page-level actions go in `actions`,
/// right-aligned on the same row.
pub fn page_header(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    actions: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(title).size(22.0).strong());
            ui.label(muted(subtitle));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
    });
    ui.add_space(GAP);
}

// ── Small widgets ──────────────────────────────────────────────────────────

/// A pill. Returns `true` when its remove cross was clicked.
pub fn chip(ui: &mut egui::Ui, text: &str, removable: bool) -> bool {
    let mut removed = false;
    egui::Frame::none()
        .fill(ACCENT_SOFT)
        .rounding(12.0)
        .inner_margin(egui::Margin {
            left: 9.0,
            right: if removable { 4.0 } else { 9.0 },
            top: 2.0,
            bottom: 2.0,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(text).size(12.0).color(TEXT));
                if removable
                    && ui
                        .add(
                            egui::Button::new(RichText::new(icon::CROSS).size(9.0).color(ACCENT))
                                .frame(false)
                                .min_size(egui::vec2(16.0, 16.0)),
                        )
                        .on_hover_text("Remove this filter")
                        .clicked()
                {
                    removed = true;
                }
            });
        });
    removed
}

/// Small count pill, painted at the right edge of `rect`.
pub fn paint_badge(painter: &egui::Painter, right_center: egui::Pos2, text: &str, color: Color32) {
    let galley = painter.layout_no_wrap(text.to_owned(), egui::FontId::proportional(11.0), color);
    let size = egui::vec2((galley.size().x + 12.0).max(20.0), 18.0);
    let rect = egui::Rect::from_min_size(
        egui::pos2(right_center.x - size.x, right_center.y - size.y / 2.0),
        size,
    );
    painter.rect_filled(rect, 9.0, color.gamma_multiply(0.18));
    painter.galley(rect.center() - galley.size() / 2.0, galley, color);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Success,
    Warning,
}

impl Tone {
    pub fn color(self) -> Color32 {
        match self {
            Self::Neutral => TEXT,
            Self::Success => SUCCESS,
            Self::Warning => WARNING,
        }
    }
}

/// A row of equal-width stat tiles: big value, small label.
pub fn stat_row(ui: &mut egui::Ui, stats: &[(&str, String, Tone)]) {
    if stats.is_empty() {
        return;
    }
    let gap = 8.0;
    let count = stats.len() as f32;
    // Tiles always share the row exactly; narrow tiles get tighter padding
    // and smaller numbers instead of overflowing the column.
    let width = ((ui.available_width() - gap * (count - 1.0)) / count).max(36.0);
    let compact = width < 100.0;
    let pad_x = if compact { 8.0 } else { 12.0 };
    let value_size = if compact { 15.0 } else { 18.0 };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (label, value, tone) in stats {
            inset_frame()
                .inner_margin(egui::Margin::symmetric(pad_x, 10.0))
                .show(ui, |ui| {
                    let inner = width - pad_x * 2.0;
                    ui.set_width(inner);
                    ui.vertical(|ui| {
                        ui.set_max_width(inner);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(
                            egui::Label::new(
                                RichText::new(value)
                                    .size(value_size)
                                    .strong()
                                    .color(tone.color()),
                            )
                            .truncate(true),
                        );
                        ui.add(
                            egui::Label::new(RichText::new(*label).size(11.5).color(TEXT_MUTED))
                                .truncate(true),
                        );
                    });
                });
        }
    });
}

/// Label/value pair for detail grids.
pub fn kv(ui: &mut egui::Ui, key: &str, value: impl std::fmt::Display) {
    ui.label(faint(key));
    ui.label(value.to_string());
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Success,
    Warning,
    Error,
}

/// Inline banner. Returns `true` when its dismiss cross was clicked.
pub fn notice(ui: &mut egui::Ui, kind: NoticeKind, text: &str, dismissible: bool) -> bool {
    let (fill, color, glyph) = match kind {
        NoticeKind::Info => (INFO_SOFT, INFO, icon::INFO),
        NoticeKind::Success => (SUCCESS_SOFT, SUCCESS, icon::CHECK),
        NoticeKind::Warning => (WARNING_SOFT, WARNING, icon::WARN),
        NoticeKind::Error => (DANGER_SOFT, DANGER, icon::WARN),
    };
    let mut dismissed = false;
    egui::Frame::none()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.35)))
        .rounding(RADIUS)
        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(glyph).color(color));
                if dismissible {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(icon::CROSS).size(10.0).color(color),
                                )
                                .frame(false),
                            )
                            .on_hover_text("Dismiss")
                            .clicked()
                        {
                            dismissed = true;
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                            ui.add(egui::Label::new(RichText::new(text).color(TEXT)).wrap(true));
                        });
                    });
                } else {
                    ui.add(egui::Label::new(RichText::new(text).color(TEXT)).wrap(true));
                }
            });
        });
    dismissed
}

/// Centered "nothing here yet" block with an optional call to action.
/// Returns `true` when the action was clicked.
pub fn empty_state(
    ui: &mut egui::Ui,
    glyph: &str,
    title: &str,
    body: &str,
    action: Option<&str>,
) -> bool {
    let mut clicked = false;
    ui.vertical_centered(|ui| {
        ui.add_space(24.0);
        ui.label(RichText::new(glyph).size(32.0).color(TEXT_FAINT));
        ui.add_space(4.0);
        ui.label(RichText::new(title).size(17.0).strong());
        ui.add(egui::Label::new(muted(body)).wrap(true));
        if let Some(action) = action {
            ui.add_space(6.0);
            clicked = ui.add(primary(action)).clicked();
        }
        ui.add_space(24.0);
    });
    clicked
}

/// Progress bar in the accent color.
pub fn progress(ui: &mut egui::Ui, fraction: f32, text: impl Into<String>) {
    ui.add(
        egui::ProgressBar::new(fraction.clamp(0.0, 1.0))
            .fill(ACCENT.gamma_multiply(0.55))
            .text(RichText::new(text).color(TEXT)),
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum JobAction {
    None,
    TogglePause,
    Stop,
}

/// The one set of controls every long-running job uses, always in the same
/// order: Pause/Resume, then Stop. `paused: None` means the job cannot pause.
pub fn job_controls(ui: &mut egui::Ui, paused: Option<bool>, stop_hint: &str) -> JobAction {
    let mut action = JobAction::None;
    if let Some(paused) = paused {
        let (label, hover) = if paused {
            (
                format!("{} Resume", icon::PLAY),
                "Continue where it left off",
            )
        } else {
            (
                format!("{} Pause", icon::PAUSE),
                "Pauses after the current item finishes",
            )
        };
        if ui.button(label).on_hover_text(hover).clicked() {
            action = JobAction::TogglePause;
        }
    }
    if ui
        .button(format!("{} Stop", icon::STOP))
        .on_hover_text(stop_hint)
        .clicked()
    {
        action = JobAction::Stop;
    }
    if paused != Some(true) {
        ui.add(egui::Spinner::new().size(14.0));
    } else {
        ui.label(faint("Paused"));
    }
    action
}

/// Equal-width segmented control. Returns `true` when the value changed.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    let mut changed = false;
    egui::Frame::none()
        .fill(SURFACE_2)
        .rounding(RADIUS)
        .inner_margin(egui::Margin::same(3.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let width = ((ui.available_width() - 2.0 * (options.len() as f32 - 1.0))
                / options.len() as f32)
                .max(24.0);
            ui.horizontal(|ui| {
                for (option, label) in options {
                    let selected = *value == *option;
                    let text = if selected {
                        RichText::new(*label).color(TEXT).strong()
                    } else {
                        RichText::new(*label).color(TEXT_MUTED)
                    };
                    let button = egui::Button::new(text)
                        .fill(if selected {
                            ACCENT_SOFT
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(if selected {
                            Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.6))
                        } else {
                            Stroke::NONE
                        })
                        .min_size(egui::vec2(width, 24.0));
                    if ui.add(button).clicked() && !selected {
                        *value = *option;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// One navigation rail entry. `badge` is a count pill; `busy` draws a small
/// spinner instead, so running jobs stay visible from every page.
pub fn nav_item(
    ui: &mut egui::Ui,
    glyph: &str,
    label: &str,
    selected: bool,
    badge: Option<(String, Color32)>,
    busy: bool,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if selected {
            painter.rect_filled(rect, RADIUS, ACCENT_SOFT);
            painter.rect_filled(
                egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 8.0), egui::vec2(3.0, 18.0)),
                1.5,
                ACCENT,
            );
        } else if response.hovered() {
            painter.rect_filled(rect, RADIUS, SURFACE_HOVER);
        }
        let color = if selected { TEXT } else { TEXT_MUTED };
        painter.text(
            rect.left_center() + egui::vec2(14.0, 0.0),
            egui::Align2::LEFT_CENTER,
            glyph,
            egui::FontId::proportional(14.0),
            if selected { ACCENT } else { TEXT_FAINT },
        );
        painter.text(
            rect.left_center() + egui::vec2(40.0, 0.0),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(13.5),
            color,
        );
        let right = rect.right_center() - egui::vec2(8.0, 0.0);
        if busy {
            let spinner_rect =
                egui::Rect::from_center_size(right - egui::vec2(6.0, 0.0), egui::vec2(12.0, 12.0));
            egui::Spinner::new()
                .size(12.0)
                .color(ACCENT)
                .paint_at(ui, spinner_rect);
        } else if let Some((text, badge_color)) = badge {
            paint_badge(painter, right, &text, badge_color);
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ── Range slider ───────────────────────────────────────────────────────────

/// Which handle a press on a range slider moves (stored per widget id while
/// the pointer is down). `None` while undecided: both handles sit on the
/// same spot, so the first horizontal motion picks one.
#[derive(Clone, Copy)]
struct RangeDrag {
    max_handle: Option<bool>,
}

/// Dual-handle range slider. The handle nearest to where the pointer went
/// down follows it, snapping to `drag_step`; holding Shift snaps to the finer
/// `fine_step` instead. Clicking the track jumps the nearest handle there.
/// Returns `true` when either bound changed.
pub fn range_slider(
    ui: &mut egui::Ui,
    min: &mut f32,
    max: &mut f32,
    bounds: (f32, f32),
    drag_step: f32,
    fine_step: f32,
) -> bool {
    const HANDLE_R: f32 = 7.0;
    let (lo, hi) = bounds;
    let span = (hi - lo).max(f32::EPSILON);
    let width = ui.available_width().max(60.0);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::click_and_drag());
    let track = rect.shrink2(egui::vec2(HANDLE_R, 0.0));
    let to_x = |value: f32| track.left() + (value - lo) / span * track.width();
    let to_value =
        |x: f32| lo + ((x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0) * span;
    let snap = |value: f32, step: f32| {
        let value = if step > 0.0 {
            (value / step).round() * step
        } else {
            value
        };
        value.clamp(lo, hi)
    };
    let id = response.id;
    let before = (*min, *max);

    if response.is_pointer_button_down_on() {
        let pointer = response.interact_pointer_pos();
        let mut drag = ui.data(|data| data.get_temp::<RangeDrag>(id));
        if drag.is_none() {
            // Decide once, from where the press started — never from a
            // handle that already moved this press.
            let origin = ui
                .input(|input| input.pointer.press_origin())
                .or(pointer)
                .unwrap_or(rect.center());
            let d_min = (origin.x - to_x(*min)).abs();
            let d_max = (origin.x - to_x(*max)).abs();
            let max_handle = if (d_min - d_max).abs() < 1.0 {
                // Stacked handles: outside the pair is unambiguous,
                // otherwise wait for the first motion.
                if origin.x > to_x(*max) + HANDLE_R {
                    Some(true)
                } else if origin.x < to_x(*min) - HANDLE_R {
                    Some(false)
                } else {
                    None
                }
            } else {
                Some(d_max < d_min)
            };
            drag = Some(RangeDrag { max_handle });
        }
        let mut drag = drag.unwrap_or(RangeDrag { max_handle: None });
        if drag.max_handle.is_none() {
            let dx = response.drag_delta().x;
            if dx > 0.0 {
                drag.max_handle = Some(true);
            } else if dx < 0.0 {
                drag.max_handle = Some(false);
            }
        }
        ui.data_mut(|data| data.insert_temp(id, drag));
        if let (Some(max_handle), Some(pointer)) = (drag.max_handle, pointer) {
            let fine = ui.input(|input| input.modifiers.shift);
            let value = snap(
                to_value(pointer.x),
                if fine { fine_step } else { drag_step },
            );
            if max_handle {
                *max = value.max(*min);
            } else {
                *min = value.min(*max);
            }
        }
    } else {
        ui.data_mut(|data| data.remove::<RangeDrag>(id));
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let y = rect.center().y;
        let narrowed = *min > lo || *max < hi;
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(track.left(), y - 2.0),
                egui::pos2(track.right(), y + 2.0),
            ),
            2.0,
            SURFACE_HOVER,
        );
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(to_x(*min), y - 2.0),
                egui::pos2(to_x(*max), y + 2.0),
            ),
            2.0,
            if narrowed { ACCENT } else { BORDER_STRONG },
        );
        let hovered = response.hovered() || response.dragged();
        for value in [*min, *max] {
            let center = egui::pos2(to_x(value), y);
            painter.circle_filled(center, HANDLE_R, if narrowed { ACCENT } else { TEXT_MUTED });
            painter.circle_stroke(
                center,
                HANDLE_R,
                Stroke::new(if hovered { 2.0_f32 } else { 1.5 }, SURFACE),
            );
        }
    }

    let mut response = response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    if (*min, *max) != before {
        response.mark_changed();
        return true;
    }
    false
}

// ── Modals ─────────────────────────────────────────────────────────────────

/// Dims everything behind a modal and swallows clicks on it, so a dialog
/// reads as a decision the user has to make before continuing.
pub fn modal_backdrop(ctx: &egui::Context) {
    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new("modal_backdrop"))
        .order(egui::Order::PanelResizeLine)
        .fixed_pos(screen.min)
        .interactable(true)
        .show(ctx, |ui| {
            ui.painter()
                .rect_filled(screen, 0.0, Color32::from_black_alpha(150));
            ui.allocate_rect(screen, egui::Sense::click_and_drag());
        });
}

/// Centered dialog with a title, body and a right-aligned button row.
pub fn modal<R>(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    width: f32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    modal_backdrop(ctx);
    egui::Window::new(title)
        .id(egui::Id::new(id))
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .fixed_size(egui::vec2(width, 0.0))
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, -20.0))
        .frame(
            egui::Frame::window(&ctx.style())
                .inner_margin(egui::Margin::same(20.0))
                .fill(SURFACE),
        )
        .show(ctx, |ui| {
            ui.label(RichText::new(title).size(17.0).strong());
            ui.add_space(6.0);
            add(ui)
        })
        .and_then(|response| response.inner)
}

/// What a dialog's button row reported this frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DialogChoice {
    None,
    Cancel,
    Confirm,
}

/// Right-aligned `Cancel` + confirm row. Enter confirms (when enabled),
/// Escape cancels.
pub fn dialog_buttons(
    ui: &mut egui::Ui,
    confirm: egui::Button<'static>,
    enabled: bool,
) -> DialogChoice {
    let mut choice = DialogChoice::None;
    ui.add_space(10.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.add_enabled(enabled, confirm).clicked() {
            choice = DialogChoice::Confirm;
        }
        if ui.button("Cancel").clicked() {
            choice = DialogChoice::Cancel;
        }
    });
    let (enter, escape) = ui.input(|input| {
        (
            input.key_pressed(egui::Key::Enter),
            input.key_pressed(egui::Key::Escape),
        )
    });
    if escape {
        choice = DialogChoice::Cancel;
    } else if enter && enabled && choice == DialogChoice::None {
        choice = DialogChoice::Confirm;
    }
    choice
}

// ── Toasts ─────────────────────────────────────────────────────────────────

pub struct Toast {
    pub text: String,
    pub kind: NoticeKind,
    pub shown_at: Instant,
}

const TOAST_TTL: Duration = Duration::from_secs(5);

/// Transient confirmations, bottom-right above the status bar, so the result
/// of an action is visible on whatever page it was started from.
pub fn show_toasts(ctx: &egui::Context, toasts: &mut Vec<Toast>) {
    toasts.retain(|toast| toast.shown_at.elapsed() < TOAST_TTL);
    if toasts.is_empty() {
        return;
    }
    // Keep only the newest few.
    if toasts.len() > 3 {
        let excess = toasts.len() - 3;
        toasts.drain(..excess);
    }
    let mut dismiss: Option<usize> = None;
    egui::Area::new(egui::Id::new("toasts"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -44.0))
        .show(ctx, |ui| {
            ui.set_max_width(380.0);
            for (index, toast) in toasts.iter().enumerate() {
                let (color, glyph) = match toast.kind {
                    NoticeKind::Info => (INFO, icon::INFO),
                    NoticeKind::Success => (SUCCESS, icon::CHECK),
                    NoticeKind::Warning => (WARNING, icon::WARN),
                    NoticeKind::Error => (DANGER, icon::WARN),
                };
                let response = egui::Frame::popup(ui.style())
                    .fill(SURFACE_2)
                    .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.5)))
                    .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(glyph).color(color));
                            ui.add(
                                egui::Label::new(RichText::new(&toast.text).color(TEXT)).wrap(true),
                            );
                        });
                    })
                    .response
                    .interact(egui::Sense::click());
                if response.clicked() {
                    dismiss = Some(index);
                }
                ui.add_space(6.0);
            }
        });
    if let Some(index) = dismiss {
        toasts.remove(index);
    }
    ctx.request_repaint_after(Duration::from_millis(250));
}

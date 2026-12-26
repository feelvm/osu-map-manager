//! Library page: filter panel, virtualized results list, map inspector and
//! the selection bar that saves picks straight into a collection.

use super::*;
use crate::ui::{self, icon};
use eframe::egui::{self, RichText};

/// Width of the filter column inside the Library page.
const FILTER_PANEL_WIDTH: f32 = 276.0;
const ROW_HEIGHT: f32 = 46.0;
/// Song length slider bounds in seconds; the top stop means "no maximum".
const LENGTH_RANGE: (f32, f32) = (0.0, 600.0);

/// One removable active-filter chip and what removing it resets.
#[derive(Clone, Copy)]
enum ChipKind {
    Text,
    Mode,
    Stars,
    Ar,
    Cs,
    Od,
    Hp,
    Bpm,
    Length,
    Artist,
    Title,
    Mapper,
    Difficulty,
    Tag,
}

/// Active filters as short labels, so nothing that narrows the list can hide
/// inside a collapsed section.
fn filter_chips(filters: &BeatmapFilters) -> Vec<(String, ChipKind)> {
    fn shorten(value: &str) -> String {
        if value.chars().count() > 16 {
            format!("{}…", value.chars().take(15).collect::<String>())
        } else {
            value.to_owned()
        }
    }
    let mut chips = Vec::new();
    let text = filters.text.trim();
    if !text.is_empty() {
        chips.push((format!("“{}”", shorten(text)), ChipKind::Text));
    }
    if filters.mode != ModeFilter::Any {
        chips.push((mode_filter_short(filters.mode).to_owned(), ChipKind::Mode));
    }
    for (name, range, kind) in [
        ("★", &filters.stars, ChipKind::Stars),
        ("AR", &filters.ar, ChipKind::Ar),
        ("CS", &filters.cs, ChipKind::Cs),
        ("OD", &filters.od, ChipKind::Od),
        ("HP", &filters.hp, ChipKind::Hp),
        ("BPM", &filters.bpm, ChipKind::Bpm),
    ] {
        if range.enabled {
            // Same precision as the filter boxes: 7.75 stays 7.75.
            chips.push((
                format!(
                    "{name} {}–{}",
                    format_number(range.min),
                    format_number(range.max)
                ),
                kind,
            ));
        }
    }
    let min = filters.length_min.trim().parse::<f32>().ok();
    let max = filters.length_max.trim().parse::<f32>().ok();
    if min.is_some() || max.is_some() {
        chips.push((
            format!(
                "length {}–{}",
                min.map(format_duration)
                    .unwrap_or_else(|| "0:00".to_owned()),
                max.map(format_duration).unwrap_or_else(|| "any".to_owned()),
            ),
            ChipKind::Length,
        ));
    }
    for (name, value, kind) in [
        ("artist", &filters.artist, ChipKind::Artist),
        ("title", &filters.title, ChipKind::Title),
        ("mapper", &filters.mapper, ChipKind::Mapper),
        ("diff", &filters.difficulty, ChipKind::Difficulty),
        ("tag", &filters.tag, ChipKind::Tag),
    ] {
        let value = value.trim();
        if !value.is_empty() {
            chips.push((format!("{name}: {}", shorten(value)), kind));
        }
    }
    chips
}

fn clear_chip(filters: &mut BeatmapFilters, kind: ChipKind) {
    match kind {
        ChipKind::Text => filters.text.clear(),
        ChipKind::Mode => filters.mode = ModeFilter::Any,
        ChipKind::Stars => filters.stars.reset(STARS_RANGE),
        ChipKind::Ar => filters.ar.reset(AR_RANGE),
        ChipKind::Cs => filters.cs.reset(CS_RANGE),
        ChipKind::Od => filters.od.reset(OD_RANGE),
        ChipKind::Hp => filters.hp.reset(HP_RANGE),
        ChipKind::Bpm => filters.bpm.reset(BPM_RANGE),
        ChipKind::Length => {
            filters.length_min.clear();
            filters.length_max.clear();
        }
        ChipKind::Artist => filters.artist.clear(),
        ChipKind::Title => filters.title.clear(),
        ChipKind::Mapper => filters.mapper.clear(),
        ChipKind::Difficulty => filters.difficulty.clear(),
        ChipKind::Tag => filters.tag.clear(),
    }
}

pub(super) fn mode_filter_short(mode: ModeFilter) -> &'static str {
    match mode {
        ModeFilter::Any => "Any",
        ModeFilter::Osu => "osu!",
        ModeFilter::Taiko => "taiko",
        ModeFilter::Catch => "catch",
        ModeFilter::Mania => "mania",
    }
}

/// Read-only chips for a filter set (auto-add collections show theirs).
pub(super) fn filter_chip_labels(filters: &BeatmapFilters) -> Vec<String> {
    filter_chips(filters)
        .into_iter()
        .map(|(label, _)| label)
        .collect()
}

/// osu!'s star-rating spectrum and thresholds from OsuColour.ForStarDifficulty.
/// https://github.com/ppy/osu/blob/master/osu.Game/Graphics/OsuColour.cs
pub(super) fn star_color(stars: f32) -> egui::Color32 {
    sample_star_gradient(
        stars,
        &[
            (0.1, [0xaa, 0xaa, 0xaa]),
            (0.1, [0x42, 0x90, 0xfb]),
            (1.25, [0x4f, 0xc0, 0xff]),
            (2.0, [0x4f, 0xff, 0xd5]),
            (2.5, [0x7c, 0xff, 0x4f]),
            (3.3, [0xf6, 0xf0, 0x5c]),
            (4.2, [0xff, 0x80, 0x68]),
            (4.9, [0xff, 0x4e, 0x6f]),
            (5.8, [0xc6, 0x45, 0xb8]),
            (6.7, [0x65, 0x63, 0xde]),
            (7.7, [0x18, 0x15, 0x8e]),
            (9.0, [0, 0, 0]),
        ],
    )
}

/// Match the game's foreground colors, including the gradient above 9 stars.
fn star_text_color(stars: f32) -> egui::Color32 {
    if stars < 6.5 {
        egui::Color32::from_black_alpha(191)
    } else if stars < 9.0 {
        egui::Color32::from_rgb(0xff, 0xd9, 0x66)
    } else {
        sample_star_gradient(
            stars,
            &[
                (9.0, [0xf6, 0xf0, 0x5c]),
                (9.9, [0xff, 0x80, 0x68]),
                (10.6, [0xff, 0x4e, 0x6f]),
                (11.5, [0xc6, 0x45, 0xb8]),
                (12.4, [0x65, 0x63, 0xde]),
            ],
        )
    }
}

fn sample_star_gradient(stars: f32, stops: &[(f32, [u8; 3])]) -> egui::Color32 {
    // The game rounds ratings before sampling and interpolates in linear RGB.
    let stars = (stars * 100.0).round() / 100.0;
    let color = |[r, g, b]: [u8; 3]| egui::Color32::from_rgb(r, g, b);
    if stars < stops[0].0 {
        return color(stops[0].1);
    }
    for pair in stops.windows(2) {
        let (a, ca) = pair[0];
        let (b, cb) = pair[1];
        if stars < b {
            let t = ((stars - a) / (b - a)).clamp(0.0, 1.0);
            let start = egui::Rgba::from(color(ca));
            let end = egui::Rgba::from(color(cb));
            return egui::Color32::from(start * (1.0 - t) + end * t);
        }
    }
    color(stops[stops.len() - 1].1)
}

/// "Artist - Title" line plus the muted details line of a result row.
fn row_details(map: &LocalBeatmap) -> String {
    let mut details = vec![format!("[{}]", map.version), map.creator.clone()];
    if let Some(bpm) = map.bpm {
        details.push(format!("{} BPM", format_number(bpm)));
    }
    if let Some(length) = map.length_seconds {
        details.push(format_duration(length));
    }
    if map.mode.is_some_and(|mode| mode != 0) {
        details.push(mode_label(map.mode).to_owned());
    }
    details.join("  ·  ")
}

/// Parses a typed range bound (e.g. "2:30" for a length).
type BoundParser<'a> = &'a dyn Fn(&str) -> Option<f64>;

/// Granularity of one range filter: handles snap to `drag` while dragging
/// (coarse enough to hit a value on purpose) and to `fine` with Shift held
/// or when typed.
#[derive(Clone, Copy)]
struct RangeSteps {
    drag: f32,
    fine: f32,
}

/// Label, min box – max box and reset on one line; a full-width slider on
/// the next. Returns `true` when the filter changed.
fn range_row(
    ui: &mut egui::Ui,
    label: &str,
    filter: &mut RangeFilter,
    bounds: (f32, f32),
    steps: RangeSteps,
    format: &dyn Fn(f32) -> String,
    parse: Option<BoundParser<'_>>,
) -> bool {
    // A fixed id scope keeps the boxes' and slider's widget ids stable when
    // widgets above appear or disappear mid-drag (egui would drop the drag).
    ui.push_id(label, |ui| {
        range_row_inner(ui, label, filter, bounds, steps, format, parse)
    })
    .inner
}

fn range_row_inner(
    ui: &mut egui::Ui,
    label: &str,
    filter: &mut RangeFilter,
    bounds: (f32, f32),
    steps: RangeSteps,
    format: &dyn Fn(f32) -> String,
    parse: Option<BoundParser<'_>>,
) -> bool {
    filter.normalize(bounds);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(if filter.enabled {
            ui::TEXT
        } else {
            ui::TEXT_MUTED
        }));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if filter.enabled {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(icon::CROSS).size(9.0).color(ui::TEXT_MUTED),
                        )
                        .frame(false),
                    )
                    .on_hover_text("Reset to any value")
                    .clicked()
                {
                    filter.reset(bounds);
                    changed = true;
                }
            } else {
                // Keeps the boxes aligned whether or not reset is shown.
                ui.add_space(14.0);
            }
            let box_width = 46.0;
            // Dragging a box moves a fine step per few pixels; clicking
            // it types an exact value.
            let speed = f64::from(steps.fine) * 0.25;
            let min_now = filter.min;
            let mut max_value = egui::DragValue::new(&mut filter.max)
                .clamp_range(min_now..=bounds.1)
                .speed(speed)
                .custom_formatter(|value, _| format(value as f32));
            if let Some(parse) = parse {
                max_value = max_value.custom_parser(parse);
            }
            changed |= ui
                .add_sized([box_width, 20.0], max_value)
                .on_hover_text("Maximum — click to type")
                .changed();
            ui.label(ui::faint("–"));
            let max_now = filter.max;
            let mut min_value = egui::DragValue::new(&mut filter.min)
                .clamp_range(bounds.0..=max_now)
                .speed(speed)
                .custom_formatter(|value, _| format(value as f32));
            if let Some(parse) = parse {
                min_value = min_value.custom_parser(parse);
            }
            changed |= ui
                .add_sized([box_width, 20.0], min_value)
                .on_hover_text("Minimum — click to type")
                .changed();
        });
    });
    changed |= ui::range_slider(
        ui,
        &mut filter.min,
        &mut filter.max,
        bounds,
        steps.drag,
        steps.fine,
    );
    if changed {
        filter.min = filter.min.clamp(bounds.0, bounds.1);
        filter.max = filter.max.clamp(filter.min, bounds.1);
        filter.sync_enabled(bounds);
    }
    ui.add_space(4.0);
    changed
}

/// "m:ss" or plain seconds.
fn parse_duration(text: &str) -> Option<f64> {
    let text = text.trim();
    match text.split_once(':') {
        Some((minutes, seconds)) => {
            let minutes = minutes.trim().parse::<f64>().ok()?;
            let seconds = seconds.trim().parse::<f64>().ok()?;
            Some(minutes * 60.0 + seconds)
        }
        None => text.parse::<f64>().ok(),
    }
}

const TENTHS: RangeSteps = RangeSteps {
    drag: 0.5,
    fine: 0.1,
};
const STAR_STEPS: RangeSteps = RangeSteps {
    drag: 0.25,
    fine: 0.01,
};

/// Game mode picker.
fn mode_editor(ui: &mut egui::Ui, filters: &mut BeatmapFilters) {
    ui::overline(ui, "Mode");
    ui::segmented(
        ui,
        &mut filters.mode,
        &[
            (ModeFilter::Any, "Any"),
            (ModeFilter::Osu, "osu!"),
            (ModeFilter::Taiko, "taiko"),
            (ModeFilter::Catch, "catch"),
            (ModeFilter::Mania, "mania"),
        ],
    );
}

/// Stars, AR, CS, OD and HP ranges.
fn difficulty_editor(ui: &mut egui::Ui, filters: &mut BeatmapFilters) {
    let one_decimal = |value: f32| format!("{value:.1}");
    let two_decimals = |value: f32| {
        let text = format!("{value:.2}");
        text.strip_suffix('0').map(str::to_owned).unwrap_or(text)
    };
    ui::overline(ui, "Difficulty");
    range_row(
        ui,
        "Star rating",
        &mut filters.stars,
        STARS_RANGE,
        STAR_STEPS,
        &two_decimals,
        None,
    );
    for (label, filter, bounds) in [
        ("Approach rate (AR)", &mut filters.ar, AR_RANGE),
        ("Circle size (CS)", &mut filters.cs, CS_RANGE),
        ("Accuracy (OD)", &mut filters.od, OD_RANGE),
        ("HP drain (HP)", &mut filters.hp, HP_RANGE),
    ] {
        range_row(ui, label, filter, bounds, TENTHS, &one_decimal, None);
    }
}

/// BPM and length ranges.
fn song_editor(ui: &mut egui::Ui, filters: &mut BeatmapFilters) {
    let whole = |value: f32| format!("{value:.0}");
    ui::overline(ui, "Song");
    range_row(
        ui,
        "BPM",
        &mut filters.bpm,
        BPM_RANGE,
        RangeSteps {
            drag: 5.0,
            fine: 1.0,
        },
        &whole,
        None,
    );
    let mut length = RangeFilter {
        enabled: true,
        min: filters
            .length_min
            .trim()
            .parse::<f32>()
            .unwrap_or(LENGTH_RANGE.0)
            .clamp(LENGTH_RANGE.0, LENGTH_RANGE.1),
        max: filters
            .length_max
            .trim()
            .parse::<f32>()
            .unwrap_or(LENGTH_RANGE.1)
            .clamp(LENGTH_RANGE.0, LENGTH_RANGE.1),
    };
    length.sync_enabled(LENGTH_RANGE);
    let length_format = |value: f32| {
        if value >= LENGTH_RANGE.1 {
            "10:00+".to_owned()
        } else {
            format_duration(value)
        }
    };
    if range_row(
        ui,
        "Length",
        &mut length,
        LENGTH_RANGE,
        RangeSteps {
            drag: 15.0,
            fine: 1.0,
        },
        &length_format,
        Some(&parse_duration),
    ) {
        filters.length_min = if length.min > LENGTH_RANGE.0 {
            format!("{:.0}", length.min)
        } else {
            String::new()
        };
        filters.length_max = if length.max < LENGTH_RANGE.1 {
            format!("{:.0}", length.max)
        } else {
            String::new()
        };
    }
}

/// Per-field text boxes, collapsed unless one is in use.
fn fields_editor(ui: &mut egui::Ui, filters: &mut BeatmapFilters, id: &str) {
    let any_field = [
        &filters.artist,
        &filters.title,
        &filters.mapper,
        &filters.difficulty,
        &filters.tag,
    ]
    .iter()
    .any(|value| !value.trim().is_empty());
    egui::CollapsingHeader::new(RichText::new("Search specific fields").color(ui::TEXT_MUTED))
        .id_source(id)
        .default_open(any_field)
        .show(ui, |ui| {
            for (label, value, hint) in [
                ("Artist", &mut filters.artist, "e.g. Camellia"),
                ("Title", &mut filters.title, ""),
                ("Mapper", &mut filters.mapper, ""),
                ("Difficulty name", &mut filters.difficulty, "e.g. Insane"),
                ("Tags", &mut filters.tag, ""),
            ] {
                ui.label(ui::muted(label).size(12.5));
                ui.add(
                    egui::TextEdit::singleline(value)
                        .hint_text(hint)
                        .desired_width(f32::INFINITY),
                );
            }
        });
}

/// Quick-search box shared by the Library and auto-add rules.
pub(super) fn quick_search(ui: &mut egui::Ui, text: &mut String, hint: &str) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(format!("{} {hint}", icon::SEARCH))
            .desired_width(f32::INFINITY)
            .margin(egui::vec2(8.0, 6.0)),
    )
}

/// The full filter editor in one column (Library side panel).
fn filter_editor(ui: &mut egui::Ui, filters: &mut BeatmapFilters) {
    mode_editor(ui, filters);
    ui.add_space(8.0);
    difficulty_editor(ui, filters);
    ui.add_space(4.0);
    song_editor(ui, filters);
    ui.add_space(4.0);
    fields_editor(ui, filters, "specific_fields");
}

/// The filter editor in two columns, for wide cards (auto-add rules).
/// Returns `true` when any rule changed.
pub(super) fn filter_editor_wide(
    ui: &mut egui::Ui,
    filters: &mut BeatmapFilters,
    id: &str,
) -> bool {
    let before = filters.clone();
    quick_search(ui, &mut filters.text, "Words every new map must contain…");
    ui.add_space(8.0);
    ui.columns(2, |columns| {
        columns[0].spacing_mut().item_spacing.y = 6.0;
        mode_editor(&mut columns[0], filters);
        columns[0].add_space(8.0);
        difficulty_editor(&mut columns[0], filters);
        song_editor(&mut columns[1], filters);
        columns[1].add_space(4.0);
        fields_editor(&mut columns[1], filters, id);
    });
    *filters != before
}

impl MapManagerApp {
    pub(super) fn render_library_page(&mut self, ui: &mut egui::Ui) {
        let subtitle = AppTab::Library.subtitle();
        ui::page_header(ui, "Library", subtitle, |_| {});

        if self.scan.is_none() {
            self.render_library_empty(ui);
            return;
        }

        egui::SidePanel::left("library_filters")
            .resizable(false)
            .exact_width(FILTER_PANEL_WIDTH)
            .frame(egui::Frame::none().inner_margin(egui::Margin {
                left: 0.0,
                right: 16.0,
                top: 0.0,
                bottom: 0.0,
            }))
            .show_inside(ui, |ui| self.render_filter_panel(ui));

        self.render_results(ui);
    }

    fn render_library_empty(&mut self, ui: &mut egui::Ui) {
        ui::card(ui, |ui| {
            if self.scan_cache_rx.is_some() {
                ui.vertical_centered(|ui| {
                    ui.add_space(30.0);
                    ui.add(egui::Spinner::new().size(24.0));
                    ui.label(ui::muted("Opening your library…"));
                    ui.add_space(30.0);
                });
            } else if self.is_scanning {
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    ui.label(RichText::new("Reading your beatmaps").size(17.0).strong());
                    ui.label(ui::muted(
                        "The first scan reads every .osu file and can take a few minutes. \
                         Later scans only read new and changed maps.",
                    ));
                    ui.add_space(8.0);
                    let fraction = if self.scan_total > 0 {
                        self.scanned_maps as f32 / self.scan_total as f32
                    } else {
                        0.0
                    };
                    ui.allocate_ui(egui::vec2(420.0, 24.0), |ui| {
                        ui::progress(
                            ui,
                            fraction,
                            scan_progress_status(self.scanned_maps, self.scan_total, 0),
                        );
                    });
                    if let Some(err) = &self.star_parse_error {
                        ui.label(ui::faint(
                            "Star ratings could not be computed for some maps.",
                        ))
                        .on_hover_text(err);
                    }
                    ui.add_space(24.0);
                });
            } else if self.songs_dir.trim().is_empty() {
                if ui::empty_state(
                    ui,
                    icon::FOLDER,
                    "Where is osu! installed?",
                    "Choose your osu! Songs folder to get started. Usually it is \
                     %LOCALAPPDATA%\\osu!\\Songs.",
                    Some("Choose Songs folder…"),
                ) && let Some(folder) = rfd::FileDialog::new().pick_folder()
                {
                    self.songs_dir = folder.display().to_string();
                    self.songs_dir_editing = false;
                    self.sync_library_state();
                    self.load_collections();
                }
            } else if ui::empty_state(
                ui,
                icon::LIBRARY,
                "Load your beatmaps",
                &format!(
                    "Reads the maps in {}. The first scan can take a few minutes; \
                     later scans only read new maps.",
                    self.songs_dir
                ),
                Some("Load my maps"),
            ) {
                self.start_scan();
            }
        });
    }

    fn render_filter_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Filters").size(16.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.filters.is_active() && ui::link(ui, "Reset all").clicked() {
                    self.filters.clear_all();
                }
            });
        });
        quick_search(ui, &mut self.filters.text, "Search artist, title, mapper…").on_hover_text(
            "Every word must appear in the artist, title, source, mapper, difficulty name or tags",
        );

        ui.add_space(4.0);
        ui.separator();

        egui::ScrollArea::vertical()
            .id_source("filter_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width() - 14.0);
                filter_editor(ui, &mut self.filters);

                let search = self.filters.to_osu_search();
                if !search.is_empty() {
                    ui.add_space(8.0);
                    ui::overline(ui, "Same search in osu!");
                    ui::inset_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(RichText::new(&search).monospace().size(12.0))
                                .wrap(true),
                        );
                        if ui::link(ui, "Copy")
                            .on_hover_text("Paste into osu!'s song select search")
                            .clicked()
                        {
                            ui.ctx().copy_text(search.clone());
                            self.toast(ui::NoticeKind::Info, "Search copied — paste it into osu!");
                        }
                    });
                }
                ui.add_space(8.0);
            });
    }

    /// Selected maps that the current filters hide (still selected, just not
    /// visible), so a shrinking list never looks like lost picks.
    fn hidden_selected_count(&mut self) -> usize {
        let md5s: Vec<String> = self
            .selected_maps
            .iter()
            .map(|map| map.md5.clone())
            .collect();
        let mut hidden = 0;
        for md5 in md5s {
            let visible = self
                .map_index_for_md5(&md5)
                .is_some_and(|index| self.filtered_pos_by_map_index.contains_key(&index));
            if !visible {
                hidden += 1;
            }
        }
        // Collection entries that are not installed are never visible.
        hidden
            + self
                .selected_md5s
                .len()
                .saturating_sub(self.selected_maps.len())
    }

    fn render_results(&mut self, ui: &mut egui::Ui) {
        self.handle_list_keys(ui.ctx());
        let total = self.scan.as_ref().map_or(0, |scan| scan.maps.len());
        let shown = self.filtered_map_indexes.len();
        let selected = self.selected_md5s.len();

        // Toolbar: what is shown, bulk select.
        ui.horizontal(|ui| {
            if self.filters.is_active() {
                ui.label(
                    RichText::new(format!(
                        "{} of {}",
                        group_digits(shown),
                        plural(total, "map", "maps")
                    ))
                    .size(15.0)
                    .strong(),
                );
                ui.label(ui::muted("match your filters"));
            } else {
                ui.label(
                    RichText::new(plural(total, "map", "maps"))
                        .size(15.0)
                        .strong(),
                );
            }
            if self.is_scanning {
                ui.add(egui::Spinner::new().size(12.0));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let all_selected = shown > 0 && self.all_filtered_selected();
                if ui
                    .add_enabled(
                        shown > 0 && !all_selected,
                        egui::Button::new(format!("Select all {}", group_digits(shown))),
                    )
                    .on_hover_text("Add every map in the list to your selection")
                    .clicked()
                {
                    self.select_all_filtered();
                }
            });
        });

        // Active filters as removable chips — here rather than in the
        // filter panel, so the panel never shifts under the pointer while a
        // slider is being dragged.
        let chips = filter_chips(&self.filters);
        if !chips.is_empty() {
            let mut cleared = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for (label, kind) in &chips {
                    if ui::chip(ui, label, true) {
                        cleared = Some(*kind);
                    }
                }
            });
            if let Some(kind) = cleared {
                clear_chip(&mut self.filters, kind);
            }
            ui.add_space(2.0);
        }

        self.render_selection_bar(ui, selected);
        ui.add_space(8.0);

        // List + inspector, both filling the remaining height.
        let height = ui.available_height().max(160.0);
        let gap = 12.0;
        let inspector_width = (ui.available_width() * 0.42).clamp(300.0, 460.0);
        let list_width = (ui.available_width() - inspector_width - gap).max(260.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(
                egui::vec2(list_width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    egui::Frame::none()
                        .fill(ui::SURFACE)
                        .stroke(egui::Stroke::new(1.0_f32, ui::BORDER))
                        .rounding(ui::CARD_RADIUS)
                        .inner_margin(egui::Margin::same(1.0))
                        .show(ui, |ui| {
                            ui.set_min_size(egui::vec2(list_width - 2.0, height - 2.0));
                            self.render_map_list(ui, height - 2.0);
                        });
                },
            );
            ui.allocate_ui_with_layout(
                egui::vec2(inspector_width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| self.render_inspector(ui, height),
            );
        });
    }

    fn all_filtered_selected(&self) -> bool {
        let Some(scan) = &self.scan else {
            return false;
        };
        self.filtered_map_indexes.iter().all(|&index| {
            scan.maps
                .get(index)
                .is_some_and(|map| self.selected_md5s.contains(&map.md5))
        })
    }

    fn select_all_filtered(&mut self) {
        let maps = self
            .scan
            .as_ref()
            .map(|scan| {
                self.filtered_map_indexes
                    .iter()
                    .filter_map(|&index| scan.maps.get(index).cloned())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for map in &maps {
            self.select_map(map);
        }
    }

    /// The selection is the Library's output: it is always shown, and it
    /// goes into a collection from right here.
    fn render_selection_bar(&mut self, ui: &mut egui::Ui, selected: usize) {
        let hidden = if selected > 0 {
            self.hidden_selected_count()
        } else {
            0
        };
        egui::Frame::none()
            .fill(if selected > 0 {
                ui::ACCENT_SOFT
            } else {
                ui::SURFACE
            })
            .stroke(egui::Stroke::new(
                1.0_f32,
                if selected > 0 {
                    ui::ACCENT.gamma_multiply(0.4)
                } else {
                    ui::BORDER
                },
            ))
            .rounding(ui::RADIUS)
            .inner_margin(egui::Margin::symmetric(12.0, 6.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.set_min_height(28.0);
                    if selected == 0 {
                        ui.label(ui::muted(
                            "Tick maps to select them, then add them to a collection.",
                        ));
                        ui.label(ui::faint("Tip: arrow keys browse, Space selects").size(12.0));
                        return;
                    }
                    ui.label(
                        RichText::new(plural(selected, "map selected", "maps selected"))
                            .strong()
                            .color(ui::TEXT),
                    );
                    if hidden > 0 {
                        ui.label(ui::muted(format!(
                            "({} hidden by filters)",
                            group_digits(hidden)
                        )))
                        .on_hover_text(
                            "Still selected — they are just not in the current list. \
                                 Reset the filters to see them.",
                        );
                    }
                    if ui::link(ui, "Clear").clicked() {
                        self.clear_selection();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let more = ui
                            .button(icon::MORE)
                            .on_hover_text("More selection actions");
                        let more_id = ui.make_persistent_id("selection_more");
                        if more.clicked() {
                            ui.memory_mut(|memory| memory.toggle_popup(more_id));
                        }
                        egui::popup_below_widget(ui, more_id, &more, |ui| {
                            ui.set_min_width(220.0);
                            if ui
                                .button("Export list (TSV)…")
                                .on_hover_text(
                                    "Writes the selected maps to a spreadsheet-friendly text file",
                                )
                                .clicked()
                            {
                                self.export_manifest();
                            }
                        });

                        let add = ui.add(ui::primary(format!("Add to collection {}", icon::DOWN)));
                        let add_id = ui.make_persistent_id("add_to_collection");
                        if add.clicked() {
                            ui.memory_mut(|memory| memory.toggle_popup(add_id));
                        }
                        let mut target: Option<String> = None;
                        let mut create = false;
                        egui::popup_below_widget(ui, add_id, &add, |ui| {
                            ui.set_min_width(260.0);
                            if ui
                                .button(format!("{} New collection…", icon::ADD))
                                .clicked()
                            {
                                create = true;
                            }
                            if !self.collections.is_empty() {
                                ui.separator();
                                ui.label(ui::faint("Add to an existing collection"));
                                egui::ScrollArea::vertical()
                                    .max_height(280.0)
                                    .show(ui, |ui| {
                                        for collection in &self.collections {
                                            let label = format!(
                                                "{}  ·  {}",
                                                collection.name,
                                                plural(collection.hashes.len(), "map", "maps")
                                            );
                                            if ui
                                                .add(egui::Button::new(label).frame(false))
                                                .clicked()
                                            {
                                                target = Some(collection.name.clone());
                                            }
                                        }
                                    });
                            }
                        });
                        if create {
                            self.open_new_collection_dialog();
                        }
                        if let Some(name) = target {
                            self.add_selected_to_collection(&name);
                        }
                    });
                });
            });
    }

    /// ↑/↓ move the inspected map, Space toggles its selection — unless a
    /// text field has the keyboard.
    fn handle_list_keys(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input()
            || self.delete_confirmation.is_some()
            || self.name_dialog.is_some()
        {
            return;
        }
        let (down, up, space) = ctx.input(|input| {
            (
                input.key_pressed(egui::Key::ArrowDown),
                input.key_pressed(egui::Key::ArrowUp),
                input.key_pressed(egui::Key::Space),
            )
        });
        if !(down || up || space) || self.filtered_map_indexes.is_empty() {
            return;
        }
        let current = self.expanded_map_md5.clone().and_then(|md5| {
            let index = self.map_index_for_md5(&md5)?;
            self.filtered_pos_by_map_index.get(&index).copied()
        });
        if space {
            if let Some(pos) = current {
                self.toggle_row_selection(pos);
            }
            return;
        }
        let last = self.filtered_map_indexes.len() - 1;
        let next = match current {
            None => 0,
            Some(pos) if down => (pos + 1).min(last),
            Some(pos) => pos.saturating_sub(1),
        };
        let md5 = self.scan.as_ref().and_then(|scan| {
            self.filtered_map_indexes
                .get(next)
                .and_then(|&index| scan.maps.get(index))
                .map(|map| map.md5.clone())
        });
        if md5.is_some() {
            self.expanded_map_md5 = md5;
            self.scroll_to_inspected = true;
        }
    }

    fn toggle_row_selection(&mut self, row: usize) {
        let map = self.scan.as_ref().and_then(|scan| {
            self.filtered_map_indexes
                .get(row)
                .and_then(|&index| scan.maps.get(index))
                .cloned()
        });
        if let Some(map) = map {
            if self.selected_md5s.contains(&map.md5) {
                self.deselect_md5(&map.md5);
            } else {
                self.select_map(&map);
            }
        }
    }

    fn render_map_list(&mut self, ui: &mut egui::Ui, max_height: f32) {
        let inspected_row = self.expanded_map_md5.clone().and_then(|md5| {
            let index = self.map_index_for_md5(&md5)?;
            self.filtered_pos_by_map_index.get(&index).copied()
        });
        let row_count = self.filtered_map_indexes.len();

        if row_count == 0 {
            ui.allocate_ui(egui::vec2(ui.available_width(), max_height), |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(max_height * 0.3);
                    if ui::empty_state(
                        ui,
                        icon::SEARCH,
                        "No maps match",
                        "Try a wider range or fewer words.",
                        Some("Reset filters"),
                    ) {
                        self.filters.clear_all();
                    }
                });
            });
            return;
        }

        let scroll_to = std::mem::take(&mut self.scroll_to_inspected);
        let mut toggle_row: Option<usize> = None;
        let mut inspect_row: Option<usize> = None;
        egui::ScrollArea::vertical()
            .id_source("map_list")
            .max_height(max_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = ui.available_width().max(1.0);
                let (list_rect, _) = ui.allocate_exact_size(
                    egui::vec2(width, row_count as f32 * ROW_HEIGHT),
                    egui::Sense::hover(),
                );
                if scroll_to && let Some(row) = inspected_row {
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(list_rect.left(), list_rect.top() + row as f32 * ROW_HEIGHT),
                        egui::vec2(width, ROW_HEIGHT),
                    );
                    ui.scroll_to_rect(rect, None);
                }
                let clip = ui.clip_rect();
                let first = (((clip.top() - list_rect.top()) / ROW_HEIGHT)
                    .floor()
                    .max(0.0)) as usize;
                let last = ((((clip.bottom() - list_rect.top()) / ROW_HEIGHT).ceil()) as usize)
                    .min(row_count);
                for row in first..last {
                    let Some((md5, title, details, stars, label)) =
                        self.scan.as_ref().and_then(|scan| {
                            self.filtered_map_indexes
                                .get(row)
                                .and_then(|&index| scan.maps.get(index))
                                .map(|map| {
                                    (
                                        map.md5.clone(),
                                        format!("{} - {}", map.artist, map.title),
                                        row_details(map),
                                        map.stars,
                                        map.label(),
                                    )
                                })
                        })
                    else {
                        continue;
                    };
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(list_rect.left(), list_rect.top() + row as f32 * ROW_HEIGHT),
                        egui::vec2(width, ROW_HEIGHT),
                    );
                    let selected = self.selected_md5s.contains(&md5);
                    let inspected = inspected_row == Some(row);

                    let check_rect =
                        egui::Rect::from_min_size(rect.min, egui::vec2(40.0, ROW_HEIGHT));
                    let check = ui.interact(
                        check_rect,
                        ui.id().with(("row_check", &md5)),
                        egui::Sense::click(),
                    );
                    let body_rect = egui::Rect::from_min_max(
                        egui::pos2(check_rect.right(), rect.top()),
                        rect.max,
                    );
                    let body = ui.interact(
                        body_rect,
                        ui.id().with(("row_body", &md5)),
                        egui::Sense::click(),
                    );
                    let hovered = check.hovered() || body.hovered();

                    let painter = ui.painter();
                    let fill = if inspected {
                        ui::SURFACE_HOVER
                    } else if selected {
                        egui::Color32::from_rgb(0x2a, 0x22, 0x28)
                    } else if hovered {
                        ui::SURFACE_2
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    painter.rect_filled(rect.shrink2(egui::vec2(4.0, 1.0)), 6.0, fill);
                    if inspected {
                        painter.rect_stroke(
                            rect.shrink2(egui::vec2(4.0, 1.0)),
                            6.0,
                            egui::Stroke::new(1.0_f32, ui::ACCENT.gamma_multiply(0.7)),
                        );
                    }

                    // Checkbox.
                    let box_rect =
                        egui::Rect::from_center_size(check_rect.center(), egui::vec2(16.0, 16.0));
                    if selected {
                        painter.rect_filled(box_rect, 4.0, ui::ACCENT);
                        painter.text(
                            box_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            icon::CHECK,
                            egui::FontId::proportional(11.0),
                            ui::ON_ACCENT,
                        );
                    } else {
                        painter.rect_stroke(
                            box_rect,
                            4.0,
                            egui::Stroke::new(
                                1.5_f32,
                                if check.hovered() {
                                    ui::ACCENT
                                } else {
                                    ui::BORDER_STRONG
                                },
                            ),
                        );
                    }

                    // Star pill on the right.
                    let mut text_right = rect.right() - 12.0;
                    if let Some(stars) = stars {
                        let color = star_color(stars);
                        let text_color = star_text_color(stars);
                        let text = format!("{}★", format_number(stars));
                        let galley = painter.layout_no_wrap(
                            text,
                            egui::FontId::proportional(12.0),
                            text_color,
                        );
                        let pill = egui::Rect::from_min_size(
                            egui::pos2(
                                rect.right() - 14.0 - galley.size().x - 12.0,
                                rect.center().y - 10.0,
                            ),
                            egui::vec2(galley.size().x + 12.0, 20.0),
                        );
                        painter.rect_filled(pill, 10.0, color);
                        painter.galley(pill.center() - galley.size() / 2.0, galley, text_color);
                        text_right = pill.left() - 10.0;
                    }
                    let title_rect = egui::Rect::from_min_max(
                        egui::pos2(body_rect.left() + 2.0, rect.top() + 5.0),
                        egui::pos2(text_right, rect.top() + 24.0),
                    );
                    let details_rect = egui::Rect::from_min_max(
                        egui::pos2(body_rect.left() + 2.0, rect.top() + 24.0),
                        egui::pos2(text_right, rect.bottom() - 4.0),
                    );
                    painter.with_clip_rect(title_rect).text(
                        title_rect.left_center(),
                        egui::Align2::LEFT_CENTER,
                        &title,
                        egui::FontId::proportional(13.5),
                        ui::TEXT,
                    );
                    painter.with_clip_rect(details_rect).text(
                        details_rect.left_center(),
                        egui::Align2::LEFT_CENTER,
                        &details,
                        egui::FontId::proportional(11.5),
                        ui::TEXT_MUTED,
                    );

                    if check
                        .on_hover_text(if selected { "Deselect" } else { "Select" })
                        .clicked()
                    {
                        toggle_row = Some(row);
                    }
                    let body = body.on_hover_text(label);
                    if body.double_clicked() {
                        toggle_row = Some(row);
                    } else if body.clicked() {
                        inspect_row = Some(row);
                    }
                }
            });
        if let Some(row) = toggle_row {
            self.toggle_row_selection(row);
        }
        if let Some(row) = inspect_row {
            self.expanded_map_md5 = self.scan.as_ref().and_then(|scan| {
                self.filtered_map_indexes
                    .get(row)
                    .and_then(|&index| scan.maps.get(index))
                    .map(|map| map.md5.clone())
            });
        }
    }

    fn render_inspector(&mut self, ui: &mut egui::Ui, height: f32) {
        let map = self.expanded_map_md5.clone().and_then(|md5| {
            let index = self.map_index_for_md5(&md5)?;
            self.scan.as_ref()?.maps.get(index).cloned()
        });
        let frame = egui::Frame::none()
            .fill(ui::SURFACE)
            .stroke(egui::Stroke::new(1.0_f32, ui::BORDER))
            .rounding(ui::CARD_RADIUS)
            .inner_margin(egui::Margin::same(14.0));
        let Some(map) = map else {
            self.clear_background_preview();
            frame.show(ui, |ui| {
                ui.set_min_size(egui::vec2(ui.available_width(), height - 30.0));
                ui.vertical_centered(|ui| {
                    ui.add_space(height * 0.3);
                    ui::empty_state(
                        ui,
                        icon::MUSIC,
                        "No map open",
                        "Click a map in the list to see its background, play its song and read its stats.",
                        None,
                    );
                });
            });
            return;
        };

        let background_path = map
            .background_filename
            .as_ref()
            .map(|filename| map.folder.join(filename));
        if let Some(path) = background_path.as_deref() {
            self.ensure_background_preview(path, &map.md5);
        } else {
            self.clear_background_preview();
        }
        let preview = self.background_preview.clone();
        let preview_error = self.background_preview_error.clone();

        frame.show(ui, |ui| {
            ui.set_min_size(egui::vec2(ui.available_width(), height - 30.0));
            egui::ScrollArea::vertical()
                .id_source(("inspector", &map.md5))
                .max_height(height - 30.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // Background, cover-fitted into a fixed 16:9 box so the
                    // layout never jumps between maps.
                    let box_width = ui.available_width();
                    let box_height = (box_width * 9.0 / 16.0).min(MAP_PREVIEW_HEIGHT);
                    let (box_rect, _) = ui.allocate_exact_size(
                        egui::vec2(box_width, box_height),
                        egui::Sense::hover(),
                    );
                    ui.painter()
                        .rect_filled(box_rect, ui::RADIUS, ui::SURFACE_2);
                    match preview {
                        Some(texture) => {
                            let source = texture.size_vec2();
                            if source.x > 0.0 && source.y > 0.0 {
                                let scale =
                                    (box_rect.width() / source.x).max(box_rect.height() / source.y);
                                let shown =
                                    egui::Rect::from_center_size(box_rect.center(), source * scale);
                                let uv = egui::Rect::from_min_max(
                                    egui::pos2(
                                        (box_rect.left() - shown.left()) / shown.width(),
                                        (box_rect.top() - shown.top()) / shown.height(),
                                    ),
                                    egui::pos2(
                                        (box_rect.right() - shown.left()) / shown.width(),
                                        (box_rect.bottom() - shown.top()) / shown.height(),
                                    ),
                                );
                                ui.painter().add(egui::epaint::RectShape {
                                    rect: box_rect,
                                    rounding: egui::Rounding::same(ui::RADIUS),
                                    fill: egui::Color32::WHITE,
                                    stroke: egui::Stroke::NONE,
                                    fill_texture_id: texture.id(),
                                    uv,
                                });
                            }
                        }
                        None => {
                            let message = preview_error.unwrap_or_else(|| {
                                if background_path.is_some() {
                                    "Background file is missing".to_owned()
                                } else {
                                    "This map has no background".to_owned()
                                }
                            });
                            ui.painter().text(
                                box_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                message,
                                egui::FontId::proportional(12.5),
                                ui::TEXT_FAINT,
                            );
                        }
                    }

                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{} - {}", map.artist, map.title))
                                .size(17.0)
                                .strong(),
                        )
                        .wrap(true),
                    );
                    ui.label(ui::muted(format!(
                        "[{}] · mapped by {}",
                        map.version, map.creator
                    )));
                    ui.add_space(4.0);

                    // Actions.
                    let selected = self.selected_md5s.contains(&map.md5);
                    let audio_path = map
                        .audio_filename
                        .as_ref()
                        .map(|name| map.folder.join(name));
                    let audio_available = audio_path.as_ref().is_some_and(|path| path.exists());
                    let is_current_audio = audio_path.as_ref().is_some_and(|path| {
                        self.audio_player
                            .as_ref()
                            .is_some_and(|player| player.path == *path)
                    });
                    ui.horizontal_wrapped(|ui| {
                        let select_button = if selected {
                            egui::Button::new(
                                RichText::new(format!("{} Selected", icon::CHECK))
                                    .color(ui::ACCENT),
                            )
                            .fill(ui::ACCENT_SOFT)
                            .stroke(egui::Stroke::new(1.0_f32, ui::ACCENT.gamma_multiply(0.6)))
                        } else {
                            ui::primary("Select")
                        };
                        if ui
                            .add(select_button)
                            .on_hover_text(if selected {
                                "Click to deselect"
                            } else {
                                "Add to your selection"
                            })
                            .clicked()
                        {
                            if selected {
                                self.deselect_md5(&map.md5);
                            } else {
                                self.select_map(&map);
                            }
                        }
                        if is_current_audio {
                            let paused = self
                                .audio_player
                                .as_ref()
                                .is_some_and(|player| player.sink.is_paused());
                            if ui
                                .button(if paused {
                                    format!("{} Resume", icon::PLAY)
                                } else {
                                    format!("{} Pause", icon::PAUSE)
                                })
                                .clicked()
                            {
                                self.toggle_audio_pause();
                            }
                            if ui.button(icon::STOP).on_hover_text("Stop").clicked() {
                                self.stop_audio_playback();
                            }
                        } else if ui
                            .add_enabled(
                                audio_available,
                                egui::Button::new(format!("{} Play song", icon::PLAY)),
                            )
                            .on_disabled_hover_text(if map.audio_filename.is_some() {
                                "The audio file is missing — repair it on the Fix & update page"
                            } else {
                                "This map has no audio file"
                            })
                            .clicked()
                            && let Some(path) = audio_path.as_deref()
                        {
                            self.start_audio_playback(path);
                        }
                        if ui
                            .button("Open folder")
                            .on_hover_text("Show this map's files in Explorer")
                            .clicked()
                        {
                            self.open_map_path(&map.folder, "map folder");
                        }
                        if let Some(set_id) = map.beatmapset_id
                            && ui
                                .button("osu! page")
                                .on_hover_text("Open this set on osu.ppy.sh")
                                .clicked()
                        {
                            let _ = webbrowser::open(&format!(
                                "https://osu.ppy.sh/beatmapsets/{set_id}"
                            ));
                        }
                    });
                    if is_current_audio {
                        ui.horizontal(|ui| {
                            ui.label(ui::muted("Volume"));
                            ui.spacing_mut().slider_width = (ui.available_width() - 10.0).max(60.0);
                            if ui
                                .add(
                                    egui::Slider::new(&mut self.audio_volume, 0.0..=1.0)
                                        .show_value(false),
                                )
                                .changed()
                                && let Some(player) = &self.audio_player
                            {
                                player.sink.set_volume(self.audio_volume);
                            }
                        });
                    }
                    ui.add_space(8.0);

                    let dash = || "—".to_owned();
                    ui::stat_row(
                        ui,
                        &[
                            (
                                "Stars",
                                map.stars
                                    .map(|s| format!("{}★", format_number(s)))
                                    .unwrap_or_else(dash),
                                ui::Tone::Neutral,
                            ),
                            (
                                "Length",
                                map.length_seconds.map(format_duration).unwrap_or_else(dash),
                                ui::Tone::Neutral,
                            ),
                            (
                                "BPM",
                                map.bpm.map(format_number).unwrap_or_else(dash),
                                ui::Tone::Neutral,
                            ),
                        ],
                    );
                    ui.add_space(4.0);
                    ui::stat_row(
                        ui,
                        &[
                            ("AR", optional_number(map.ar), ui::Tone::Neutral),
                            ("CS", optional_number(map.cs), ui::Tone::Neutral),
                            ("OD", optional_number(map.od), ui::Tone::Neutral),
                            ("HP", optional_number(map.hp), ui::Tone::Neutral),
                        ],
                    );
                    ui.add_space(8.0);
                    egui::Grid::new(("map_facts", &map.md5))
                        .num_columns(2)
                        .spacing(egui::vec2(16.0, 6.0))
                        .show(ui, |ui| {
                            ui::kv(ui, "Mode", mode_label(map.mode));
                            ui.end_row();
                            ui::kv(
                                ui,
                                "Objects",
                                format!(
                                    "{} · {}",
                                    plural(map.circles as usize, "circle", "circles"),
                                    plural(map.sliders as usize, "slider", "sliders")
                                ),
                            );
                            ui.end_row();
                            ui::kv(
                                ui,
                                "Beatmap ID",
                                map.beatmap_id.map_or_else(dash, |id| id.to_string()),
                            );
                            ui.end_row();
                            ui::kv(
                                ui,
                                "Set ID",
                                map.beatmapset_id.map_or_else(dash, |id| id.to_string()),
                            );
                            ui.end_row();
                            if let Some(audio) = &map.audio_filename {
                                ui::kv(ui, "Audio", audio);
                                ui.end_row();
                            }
                        });
                });
        });
    }
}

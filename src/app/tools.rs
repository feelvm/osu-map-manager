//! Whole-library tools: Shrink files, Backgrounds, and the Skins page frame.
//! Each tool reads as numbered steps — prepare, run, undo — with its safety
//! guarantee stated once, next to the button it applies to.

use super::*;
use crate::ui::{self, icon};
use eframe::egui::{self, RichText};

fn job_log(ui: &mut egui::Ui, id: &str, log: &[JobLogEntry]) {
    if log.is_empty() {
        return;
    }
    egui::CollapsingHeader::new(
        RichText::new(format!("Activity ({})", log.len())).color(ui::TEXT_MUTED),
    )
    .id_source(id)
    .default_open(false)
    .show(ui, |ui| {
        egui::ScrollArea::vertical()
            .id_source((id, "scroll"))
            .max_height(200.0)
            .show(ui, |ui| {
                for entry in log.iter().rev().take(60) {
                    let (glyph, color) = match entry.status {
                        RepairLogStatus::Success => (icon::CHECK, ui::SUCCESS),
                        RepairLogStatus::Failed => (icon::CROSS, ui::DANGER),
                        RepairLogStatus::InProgress => ("…", ui::TEXT_MUTED),
                        RepairLogStatus::Skipped => ("–", ui::TEXT_FAINT),
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(RichText::new(glyph).color(color).size(12.0));
                        ui.label(RichText::new(&entry.label).size(12.5));
                        ui.add(egui::Label::new(ui::muted(&entry.message).size(12.5)).wrap(true));
                    });
                }
            });
    });
}

/// "Close osu! first · …" safety line shown next to whole-library writes.
fn safety_line(ui: &mut egui::Ui, text: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(icon::INFO).color(ui::INFO).size(12.0));
        ui.add(egui::Label::new(ui::muted(text).size(12.5)).wrap(true));
    });
}

impl MapManagerApp {
    fn needs_library(&mut self, ui: &mut egui::Ui, glyph: &str, what: &str) -> bool {
        if self.scan.is_some() {
            return false;
        }
        ui::card(ui, |ui| {
            if ui::empty_state(
                ui,
                glyph,
                "Load your maps first",
                what,
                (!self.songs_dir.trim().is_empty() && !self.is_scanning).then_some("Load my maps"),
            ) {
                self.start_scan();
            }
        });
        true
    }

    // ── Shrink ──────────────────────────────────────────────────────────

    pub(super) fn render_shrink_page(&mut self, ui: &mut egui::Ui) {
        ui::page_header(ui, "Shrink files", AppTab::Shrink.subtitle(), |_| {});
        if self.needs_library(ui, icon::SHRINK, "Shrinking works on your scanned library.") {
            return;
        }
        egui::ScrollArea::vertical()
            .id_source("shrink_page")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.render_shrink_analyze(ui);
                ui.add_space(ui::GAP);
                self.render_shrink_run(ui);
                ui.add_space(ui::GAP);
                self.render_shrink_backups(ui);
                ui.add_space(ui::GAP);
            });
    }

    fn render_shrink_analyze(&mut self, ui: &mut egui::Ui) {
        let mut analyze_library = false;
        let mut analyze_skins = false;
        let mut forget = false;
        let mut reanalyze = false;
        let mut action = ui::JobAction::None;
        ui::card(ui, |ui| {
            ui::card_title(
                ui,
                Some(1),
                "Find what can be shrunk",
                "Measures how much space re-encoding would save. Nothing is changed yet.",
            );
            ui.horizontal(|ui| {
                if self.is_analyzing {
                    action = ui::job_controls(
                        ui,
                        Some(self.analysis_paused()),
                        "Stops after the current folder",
                    );
                } else {
                    let label = if self.shrink_reports.is_empty() {
                        "Analyze library"
                    } else {
                        "Analyze library again"
                    };
                    if ui
                        .add_enabled(!self.is_shrinking, ui::primary(label))
                        .clicked()
                    {
                        analyze_library = true;
                    }
                    if ui
                        .add_enabled(!self.is_shrinking, egui::Button::new("Analyze skins"))
                        .on_hover_text(
                            "Lossless pass over your Skins folder: same pixels, same names, \
                             smaller files. skin.ini and sounds are untouched.",
                        )
                        .clicked()
                    {
                        analyze_skins = true;
                    }
                }
            });
            if self.is_analyzing && self.analysis_total > 0 {
                ui::progress(
                    ui,
                    self.analysis_done as f32 / self.analysis_total as f32,
                    format!(
                        "{} of {} analyzed",
                        group_digits(self.analysis_done),
                        plural(self.analysis_total, "set", "sets")
                    ),
                );
            }

            ui.add_space(6.0);
            ui::overline(ui, "Options");
            let options_locked = self.is_shrinking;
            ui.add_enabled_ui(!options_locked, |ui| {
                ui.checkbox(&mut self.shrink_options.backup, "Back up each set before changing it (recommended)")
                    .on_hover_text("Zips every set folder first, so it can be restored below");
                let mut orphans = self.shrink_options.delete_orphans;
                if ui
                    .checkbox(&mut orphans, "Also delete media files no map uses")
                    .changed()
                {
                    self.shrink_options.delete_orphans = orphans;
                    reanalyze = true;
                }
                let mut videos = self.shrink_options.remove_videos;
                if ui
                    .checkbox(&mut videos, "Remove background videos instead of compressing them")
                    .on_hover_text("osu! then shows the background image. .osu files are not changed.")
                    .changed()
                {
                    self.shrink_options.remove_videos = videos;
                    reanalyze = true;
                }
                ui.horizontal(|ui| {
                    ui.label(ui::muted("Sets processed at once"));
                    ui.add(egui::DragValue::new(&mut self.shrink_options.jobs).clamp_range(1..=4))
                        .on_hover_text("Video encoding is CPU-heavy: 2 suits most PCs, 1 is gentlest on the disk");
                });
            });
            if ui::link(ui, "Forget what was already shrunk")
                .on_hover_text("Already-shrunk files are normally skipped. This makes the next analysis consider everything again.")
                .clicked()
            {
                forget = true;
            }

            if !self.shrink_reports.is_empty() {
                let (total_in, total_est, items) = shrink::summarize(&self.shrink_reports);
                let cached: usize = self
                    .shrink_reports
                    .iter()
                    .map(|report| report.cached_items())
                    .sum();
                ui.add_space(6.0);
                ui::stat_row(
                    ui,
                    &[
                        ("files to shrink", group_digits(items), ui::Tone::Neutral),
                        ("now", shrink::human_bytes(total_in), ui::Tone::Neutral),
                        (
                            "after (estimate)",
                            shrink::human_bytes(total_est),
                            ui::Tone::Neutral,
                        ),
                        (
                            "space saved (estimate)",
                            shrink::human_bytes(total_in.saturating_sub(total_est)),
                            ui::Tone::Success,
                        ),
                    ],
                );
                if cached > 0 {
                    ui.label(ui::faint(format!(
                        "{} already shrunk earlier and skipped.",
                        plural(cached, "file was", "files were")
                    )));
                }
            }
        });
        match action {
            ui::JobAction::TogglePause => self.toggle_analysis_pause(),
            ui::JobAction::Stop => self.stop_shrink_analysis(),
            ui::JobAction::None => {}
        }
        if analyze_library {
            self.start_shrink_analysis();
        }
        if analyze_skins {
            self.start_skin_analysis();
        }
        if reanalyze && !self.shrink_reports.is_empty() && !self.is_analyzing && !self.is_shrinking
        {
            self.start_shrink_analysis();
        }
        if forget {
            let path = shrink_cache_path(&self.osu_root());
            match std::fs::remove_file(&path) {
                Ok(()) => self.toast(
                    ui::NoticeKind::Info,
                    "Forgotten — the next analysis considers every file again",
                ),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    self.toast(ui::NoticeKind::Info, "Nothing to forget yet")
                }
                Err(err) => self.toast(ui::NoticeKind::Error, format!("Could not reset: {err}")),
            }
        }
    }

    fn render_shrink_run(&mut self, ui: &mut egui::Ui) {
        let ready = self
            .shrink_reports
            .iter()
            .filter(|report| report.work_items() > 0)
            .count();
        let mut action = ui::JobAction::None;
        ui::card(ui, |ui| {
            ui::card_title(ui, Some(2), "Shrink", "");
            safety_line(
                ui,
                "Filenames and .osu/.osb files never change, so maps keep submitting scores. Close osu! first.",
            );
            ui.horizontal(|ui| {
                if self.is_shrinking {
                    action = ui::job_controls(
                        ui,
                        Some(self.shrink_paused()),
                        "Finishes the current file, then stops; files already shrunk are kept",
                    );
                } else {
                    let label = if ready > 0 {
                        format!("Shrink {}…", plural(ready, "set", "sets"))
                    } else {
                        "Shrink…".to_owned()
                    };
                    if ui
                        .add_enabled(ready > 0 && !self.is_analyzing, ui::primary(label))
                        .on_disabled_hover_text("Analyze first (step 1)")
                        .clicked()
                    {
                        self.delete_confirmation = Some(DeleteIntent::ShrinkRun { sets: ready });
                    }
                    if ready == 0 {
                        ui.label(ui::faint(if self.shrink_reports.is_empty() {
                            "Run step 1 first."
                        } else {
                            "Nothing left to shrink."
                        }));
                    }
                }
            });
            if self.is_shrinking && self.shrink_total_assets > 0 {
                ui::progress(
                    ui,
                    self.shrink_done_assets as f32 / self.shrink_total_assets as f32,
                    format!(
                        "{} of {} files · {} saved",
                        group_digits(self.shrink_done_assets),
                        group_digits(self.shrink_total_assets),
                        shrink::human_bytes(self.shrink_saved_bytes)
                    ),
                );
            }
            job_log(ui, "shrink_log", &self.shrink_log);
        });
        match action {
            ui::JobAction::TogglePause => self.toggle_shrink_pause(),
            ui::JobAction::Stop => self.stop_shrink(),
            ui::JobAction::None => {}
        }
    }

    fn render_shrink_backups(&mut self, ui: &mut egui::Ui) {
        ui::card(ui, |ui| {
            ui::card_title(
                ui,
                None,
                "Backups",
                "Sets backed up during this session. Restoring puts the original files back.",
            );
            if self.shrink_backups.is_empty() {
                ui.label(ui::faint("No backups yet."));
                return;
            }
            let mut restore = None;
            for (index, record) in self.shrink_backups.iter().enumerate() {
                let folder = record
                    .folder
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("set")
                    .to_owned();
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(&folder).truncate(true))
                        .on_hover_text(record.zip.display().to_string());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Restore…").clicked() {
                            restore = Some((index, folder.clone()));
                        }
                    });
                });
            }
            if let Some((index, folder)) = restore {
                self.delete_confirmation =
                    Some(DeleteIntent::RestoringShrinkBackup { index, folder });
            }
        });
    }

    // ── Backgrounds ─────────────────────────────────────────────────────

    /// Starts importing `path` as the replacement background (picker and
    /// drag-and-drop both land here).
    pub(super) fn import_extras_image(&mut self, path: PathBuf) {
        if self.extras_running || self.extras_rolling_back || self.extras_image_rx.is_some() {
            return;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("image")
            .to_owned();
        self.status = format!("Importing {name}…");
        self.extras_image_name = Some(name);
        self.extras_image_bytes = None;
        self.extras_image_ext = None;
        self.extras_image_texture = None;
        self.extras_image_size = None;
        let (tx, rx) = mpsc::channel();
        self.extras_image_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(load_extras_image(&path));
        });
    }

    pub(super) fn render_extras_page(&mut self, ui: &mut egui::Ui) {
        ui::page_header(ui, "Backgrounds", AppTab::Extras.subtitle(), |_| {});
        if self.needs_library(
            ui,
            icon::BACKGROUNDS,
            "Backgrounds are replaced across your scanned library.",
        ) {
            return;
        }
        if !self.extras_last_job_loaded {
            self.refresh_last_extras_job();
        }
        egui::ScrollArea::vertical()
            .id_source("extras_page")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.render_extras_pick(ui);
                ui.add_space(ui::GAP);
                self.render_extras_apply(ui);
                ui.add_space(ui::GAP);
                self.render_extras_undo(ui);
                ui.add_space(ui::GAP);
            });
    }

    fn render_extras_pick(&mut self, ui: &mut egui::Ui) {
        let mut pick = false;
        let mut clear = false;
        ui::card(ui, |ui| {
            ui::card_title(ui, Some(1), "Choose an image", "");
            let busy = self.extras_running || self.extras_rolling_back;
            match self.extras_image_texture.clone() {
                Some(texture) => {
                    let width = ui.available_width();
                    let height = EXTRAS_PREVIEW_HEIGHT.min(width * 9.0 / 16.0);
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
                    ui.painter().rect_filled(rect, ui::RADIUS, ui::SURFACE_2);
                    let source = texture.size_vec2();
                    if source.x > 0.0 && source.y > 0.0 {
                        let scale = (rect.width() / source.x).min(rect.height() / source.y);
                        ui.painter().image(
                            texture.id(),
                            egui::Rect::from_center_size(rect.center(), source * scale),
                            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                    }
                    ui.horizontal(|ui| {
                        if let Some(name) = &self.extras_image_name {
                            ui.label(RichText::new(name).strong());
                        }
                        if let Some((w, h)) = self.extras_image_size {
                            let bytes = self
                                .extras_image_bytes
                                .as_ref()
                                .map_or(0, |bytes| bytes.len());
                            ui.label(ui::muted(format!(
                                "{w}×{h} · {}",
                                shrink::human_bytes(bytes as u64)
                            )));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add_enabled(!busy, egui::Button::new("Remove")).clicked() {
                                clear = true;
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new("Choose another…"))
                                .clicked()
                            {
                                pick = true;
                            }
                        });
                    });
                }
                None if self.extras_image_rx.is_some() => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(ui::muted(format!(
                            "Opening {}…",
                            self.extras_image_name.as_deref().unwrap_or("image")
                        )));
                    });
                }
                None => {
                    // Drop zone: click to browse, or drop an image file.
                    let hovering = ui.ctx().input(|input| !input.raw.hovered_files.is_empty());
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 150.0),
                        egui::Sense::click(),
                    );
                    let active = hovering || response.hovered();
                    ui.painter().rect(
                        rect,
                        ui::RADIUS,
                        if active {
                            ui::ACCENT_SOFT
                        } else {
                            ui::SURFACE_2
                        },
                        egui::Stroke::new(
                            1.0_f32,
                            if active {
                                ui::ACCENT
                            } else {
                                ui::BORDER_STRONG
                            },
                        ),
                    );
                    ui.painter().text(
                        rect.center() - egui::vec2(0.0, 14.0),
                        egui::Align2::CENTER_CENTER,
                        icon::BACKGROUNDS,
                        egui::FontId::proportional(26.0),
                        if active { ui::ACCENT } else { ui::TEXT_FAINT },
                    );
                    ui.painter().text(
                        rect.center() + egui::vec2(0.0, 18.0),
                        egui::Align2::CENTER_CENTER,
                        "Click to choose an image, or drop one here",
                        egui::FontId::proportional(13.5),
                        ui::TEXT,
                    );
                    ui.painter().text(
                        rect.center() + egui::vec2(0.0, 38.0),
                        egui::Align2::CENTER_CENTER,
                        "JPG, PNG, WebP or BMP · 1920×1080 or larger looks best",
                        egui::FontId::proportional(11.5),
                        ui::TEXT_MUTED,
                    );
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                        && !busy
                    {
                        pick = true;
                    }
                }
            }
        });
        if pick {
            self.pick_extras_image();
        }
        if clear && !self.extras_running {
            self.clear_extras_image();
        }
    }

    fn render_extras_apply(&mut self, ui: &mut egui::Ui) {
        let sets = self.scan.as_ref().map_or(0, |scan| scan.sets.len());
        let mut stop = false;
        ui::card(ui, |ui| {
            ui::card_title(
                ui,
                Some(2),
                "Apply to every map",
                "The image is written over each background file your maps already use, so every difficulty shows it.",
            );
            safety_line(
                ui,
                ".osu/.osb files are never changed, so scores keep working. Originals are backed up for undo. Close osu! first.",
            );
            ui.horizontal(|ui| {
                if self.extras_running {
                    stop = ui::job_controls(
                        ui,
                        None,
                        "Finishes the current folder, then stops; folders already done are kept",
                    ) == ui::JobAction::Stop;
                    ui.label(ui::muted(&self.extras_progress));
                } else if ui
                    .add_enabled(
                        self.extras_image_bytes.is_some() && !self.extras_rolling_back,
                        ui::primary(format!("Apply to {}…", plural(sets, "set", "sets"))),
                    )
                    .on_disabled_hover_text("Choose an image first (step 1)")
                    .clicked()
                {
                    self.delete_confirmation = Some(DeleteIntent::SetBackground { sets });
                }
            });
            if self.extras_running {
                let fraction = if self.extras_folders_total > 0 {
                    self.extras_folders_done as f32 / self.extras_folders_total as f32
                } else {
                    0.0
                };
                ui::progress(
                    ui,
                    fraction,
                    format!(
                        "{} of {}",
                        group_digits(self.extras_folders_done),
                        plural(self.extras_folders_total, "folder", "folders")
                    ),
                );
            }
            if !self.extras_log.is_empty() {
                let mut summary = format!(
                    "{} replaced · {} failed",
                    plural(self.extras_files_replaced, "file", "files"),
                    plural(self.extras_failures, "folder", "folders"),
                );
                if self.extras_files_cached > 0 {
                    summary.push_str(&format!(
                        " · {} already up to date",
                        group_digits(self.extras_files_cached)
                    ));
                }
                if self.extras_files_skipped > 0 {
                    summary.push_str(&format!(
                        " · {} skipped (unsupported format)",
                        group_digits(self.extras_files_skipped)
                    ));
                }
                ui.label(ui::muted(summary));
            }
            job_log(ui, "extras_log", &self.extras_log);
        });
        if stop {
            self.stop_extras();
        }
    }

    fn render_extras_undo(&mut self, ui: &mut egui::Ui) {
        let mut stop = false;
        ui::card(ui, |ui| {
            ui::card_title(ui, None, "Undo", "");
            let Some(job) = self.extras_last_job.clone() else {
                ui.label(ui::faint("No background change to undo."));
                return;
            };
            ui.label(ui::muted(format!(
                "Last change: “{}” on {} ({}).",
                job.image_name,
                job.when,
                plural(job.folders, "set folder", "set folders")
            )));
            ui.horizontal(|ui| {
                if self.extras_rolling_back {
                    stop = ui::job_controls(ui, None, "Finishes the current folder, then stops")
                        == ui::JobAction::Stop;
                    ui.label(ui::muted(&self.rollback_progress));
                } else if ui
                    .add_enabled(
                        !self.extras_running,
                        egui::Button::new(format!("{} Undo background change…", icon::UNDO)),
                    )
                    .on_hover_text(
                        "Restores the original images and removes files the change created",
                    )
                    .clicked()
                {
                    self.delete_confirmation = Some(DeleteIntent::ExtrasRollback {
                        folders: job.folders,
                        image_name: job.image_name.clone(),
                    });
                }
            });
            if self.extras_rolling_back {
                let fraction = if self.rollback_folders_total > 0 {
                    self.rollback_folders_done as f32 / self.rollback_folders_total as f32
                } else {
                    0.0
                };
                ui::progress(
                    ui,
                    fraction,
                    format!(
                        "{} of {}",
                        group_digits(self.rollback_folders_done),
                        plural(self.rollback_folders_total, "folder", "folders")
                    ),
                );
            }
        });
        if stop {
            self.stop_extras_rollback();
        }
    }

    // ── Skins ───────────────────────────────────────────────────────────

    pub(super) fn render_skins_page(&mut self, ui: &mut egui::Ui) {
        let osu_root = self.osu_root();
        let skins_dir = skins_dir_for(&osu_root);
        let skin_cache = skin_cache_path_for(&osu_root);
        ui::page_header(ui, "Skins", AppTab::SkinEditor.subtitle(), |ui| {
            self.skin_editor.header_actions(ui);
        });
        self.skin_editor
            .page(ui, skins_dir.as_deref(), skin_cache.as_deref());
    }
}

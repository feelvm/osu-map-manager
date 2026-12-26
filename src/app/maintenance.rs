//! Fix & update page: library health at a glance, then one card per job —
//! repair missing files, update outdated maps, remove unwanted modes.

use super::*;
use crate::ui::{self, icon};
use eframe::egui::{self, RichText};

/// Colored "repaired: set 123 – message" log line.
pub(super) fn status_log_label(
    ui: &mut egui::Ui,
    status: RepairLogStatus,
    words: [&str; 4],
    beatmapset_id: i64,
    message: &str,
) {
    let [in_progress, success, failed, skipped] = words;
    let (label, color) = match status {
        RepairLogStatus::InProgress => (in_progress, ui::TEXT_MUTED),
        RepairLogStatus::Success => (success, ui::SUCCESS),
        RepairLogStatus::Failed => (failed, ui::DANGER),
        RepairLogStatus::Skipped => (skipped, ui::TEXT_FAINT),
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new(label).strong().color(color).size(12.5));
        // A zero id marks an aggregate entry that spans many sets.
        if beatmapset_id != 0 {
            ui.label(ui::faint(format!("set {beatmapset_id}")).size(12.5));
        }
        ui.add(
            egui::Label::new(RichText::new(message).size(12.5).color(ui::TEXT_MUTED)).wrap(true),
        );
    });
}

/// Collapsible activity log under a job card; collapsed by default so the
/// actionable list stays on top.
fn activity_log(ui: &mut egui::Ui, id: &str, log: &[RepairLogEntry], words: [&str; 4]) {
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
            .stick_to_bottom(true)
            .show(ui, |ui| {
                let skip = log.len().saturating_sub(MAX_RENDERED_REPAIR_LOG);
                if skip > 0 {
                    ui.label(ui::faint(format!(
                        "… {} earlier entries",
                        group_digits(skip)
                    )));
                }
                for entry in &log[skip..] {
                    status_log_label(ui, entry.status, words, entry.beatmapset_id, &entry.message);
                }
            });
    });
}

/// One-line explanation of where downloads come from, with a sign-in
/// shortcut when signed out.
fn download_source_line(ui: &mut egui::Ui, signed_in: bool, signing_in: bool) -> bool {
    let mut sign_in = false;
    ui.horizontal_wrapped(|ui| {
        if signed_in {
            ui.label(RichText::new(icon::CHECK).color(ui::SUCCESS).size(12.0));
            ui.label(ui::muted("Downloads use the official osu! API (signed in).").size(12.5));
        } else if signing_in {
            ui.add(egui::Spinner::new().size(12.0));
            ui.label(ui::muted("Finish signing in in your browser…").size(12.5));
        } else {
            ui.label(ui::muted("Downloads use a public mirror.").size(12.5));
            if ui::link(ui, "Sign in for official downloads").clicked() {
                sign_in = true;
            }
        }
    });
    sign_in
}

impl MapManagerApp {
    pub(super) fn render_fix_page(&mut self, ui: &mut egui::Ui) {
        ui::page_header(ui, "Fix & update", AppTab::Maintenance.subtitle(), |_| {});
        if self.scan.is_none() {
            ui::card(ui, |ui| {
                if ui::empty_state(
                    ui,
                    icon::FIX,
                    "Load your maps first",
                    "Repairs, updates and cleanup work on your scanned library.",
                    (!self.songs_dir.trim().is_empty() && !self.is_scanning)
                        .then_some("Load my maps"),
                ) {
                    self.start_scan();
                }
            });
            return;
        }

        egui::ScrollArea::vertical()
            .id_source("fix_page")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.render_health_summary(ui);
                ui.add_space(ui::GAP);
                self.render_repair_card(ui);
                ui.add_space(ui::GAP);
                self.render_update_card(ui);
                ui.add_space(ui::GAP);
                self.render_modes_card(ui);
                ui.add_space(ui::GAP);
            });
    }

    fn missing_file_issue_count(&self) -> usize {
        self.scan.as_ref().map_or(0, |scan| {
            visible_problems(
                &scan.problems,
                self.repair_ignores.ignore_missing_backgrounds,
            )
            .filter(|issue| issue.severity == RepairSeverity::MissingRequiredFile)
            .count()
        })
    }

    fn render_health_summary(&mut self, ui: &mut egui::Ui) {
        let broken_sets = self.repair_jobs_cache.len();
        let modes = self
            .scan
            .as_ref()
            .map(|scan| count_modes(&scan.maps))
            .unwrap_or_default();
        let non_std = modes.taiko + modes.catch + modes.mania;
        let outdated = if self.update_check_total == 0 && !self.is_checking_updates {
            ("Not checked".to_owned(), ui::Tone::Neutral)
        } else if self.outdated_sets.is_empty() {
            ("None".to_owned(), ui::Tone::Success)
        } else {
            (group_digits(self.outdated_sets.len()), ui::Tone::Warning)
        };
        ui::stat_row(
            ui,
            &[
                (
                    "Sets with missing files",
                    if broken_sets == 0 {
                        "None".to_owned()
                    } else {
                        group_digits(broken_sets)
                    },
                    if broken_sets == 0 {
                        ui::Tone::Success
                    } else {
                        ui::Tone::Warning
                    },
                ),
                ("Outdated sets", outdated.0, outdated.1),
                (
                    "Taiko, catch & mania difficulties",
                    group_digits(non_std),
                    ui::Tone::Neutral,
                ),
            ],
        );
    }

    fn render_repair_card(&mut self, ui: &mut egui::Ui) {
        let jobs_len = self.repair_jobs_cache.len();
        let missing_issues = self.missing_file_issue_count();
        let mut sign_in = false;
        let mut repair_all = false;
        let mut repair_one: Option<i64> = None;
        let mut ignore_toggled = false;

        ui::card(ui, |ui| {
            ui::card_title(
                ui,
                None,
                "Repair missing files",
                "Downloads the affected sets again and restores only the files that are missing. Your scores and local edits are kept.",
            );
            let mut ignore = self.repair_ignores.ignore_missing_backgrounds;
            if ui
                .checkbox(&mut ignore, "Ignore missing backgrounds")
                .on_hover_text(
                    "Turn on if you deleted backgrounds on purpose to save space. Missing \
                     audio is still reported. Saved for this osu! install.",
                )
                .changed()
            {
                self.repair_ignores.ignore_missing_backgrounds = ignore;
                ignore_toggled = true;
            }
            sign_in |= download_source_line(ui, self.oauth_session.is_some(), self.is_signing_in);
            ui.add_space(4.0);

            if jobs_len == 0 && missing_issues == 0 && !self.is_repairing {
                ui::notice(
                    ui,
                    ui::NoticeKind::Success,
                    "No missing files found.",
                    false,
                );
            } else if jobs_len == 0 && missing_issues > 0 {
                ui::notice(
                    ui,
                    ui::NoticeKind::Warning,
                    &format!(
                        "{} can't be repaired automatically because their beatmap set is unknown. Re-download those maps in osu!.",
                        plural(missing_issues, "problem", "problems")
                    ),
                    false,
                );
            }

            ui.horizontal(|ui| {
                if jobs_len > 0
                    && ui
                        .add_enabled(
                            !self.is_repairing,
                            ui::primary(if jobs_len == 1 {
                                "Repair it".to_owned()
                            } else {
                                format!("Repair all {}", plural(jobs_len, "set", "sets"))
                            }),
                        )
                        .clicked()
                {
                    repair_all = true;
                }
                if self.is_repairing {
                    ui.add(egui::Spinner::new().size(14.0));
                    ui.label(ui::muted(&self.repair_progress));
                }
            });
            if self.repair_total > 0 {
                ui::progress(
                    ui,
                    self.repair_done as f32 / self.repair_total as f32,
                    format!(
                        "{} of {} done · {} repaired · {} failed",
                        self.repair_done,
                        self.repair_total,
                        self.repair_successes,
                        self.repair_failures
                    ),
                );
            }

            if jobs_len > 0 {
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_source("repair_jobs")
                    .max_height(300.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 6.0;
                        for job in self.repair_jobs_cache.iter().take(MAX_RENDERED_REPAIR_JOBS) {
                            ui::inset_frame().show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(job.title.clone().unwrap_or_else(
                                                    || format!("Set {}", job.beatmapset_id),
                                                ))
                                                .strong(),
                                            )
                                            .truncate(true),
                                        );
                                        let what = if job.missing_files.is_empty() {
                                            job.issues.join(" · ")
                                        } else {
                                            format!("Missing: {}", job.missing_files.join(", "))
                                        };
                                        let missing = format!(
                                            "{} · {}",
                                            plural(
                                                job.labels.len().max(1),
                                                "difficulty",
                                                "difficulties"
                                            ),
                                            what
                                        );
                                        ui.add(
                                            egui::Label::new(ui::muted(missing).size(12.0))
                                                .truncate(true),
                                        )
                                        .on_hover_text(job.issues.join("\n"));
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add_enabled(
                                                    !self.is_repairing,
                                                    egui::Button::new("Repair"),
                                                )
                                                .clicked()
                                            {
                                                repair_one = Some(job.beatmapset_id);
                                            }
                                        },
                                    );
                                });
                            });
                        }
                        if jobs_len > MAX_RENDERED_REPAIR_JOBS {
                            ui.label(ui::faint(format!(
                                "… and {} more — “Repair all” covers them too",
                                plural(jobs_len - MAX_RENDERED_REPAIR_JOBS, "set", "sets")
                            )));
                        }
                    });
            }
            activity_log(
                ui,
                "repair_log",
                &self.repair_log,
                ["repairing", "repaired", "failed", "skipped"],
            );
        });

        if ignore_toggled {
            match save_repair_ignores(&self.osu_root(), &self.repair_ignores) {
                Ok(()) => {
                    self.status = if self.repair_ignores.ignore_missing_backgrounds {
                        "Missing backgrounds are now ignored".to_owned()
                    } else {
                        "Missing backgrounds are reported again".to_owned()
                    };
                }
                Err(err) => {
                    self.status = format!("Saving repair settings failed: {err:#}");
                }
            }
        }
        if sign_in {
            self.start_oauth_login();
        }
        if repair_all {
            self.start_repair_all();
        }
        if let Some(id) = repair_one {
            self.start_repair_single(id);
        }
    }

    fn render_update_card(&mut self, ui: &mut egui::Ui) {
        let mut check = false;
        let mut check_action = ui::JobAction::None;
        let mut update_action = ui::JobAction::None;
        let mut update_all = false;
        let mut update_one: Option<i64> = None;
        let mut sign_in = false;
        let busy = self.is_checking_updates || self.is_updating;

        ui::card(ui, |ui| {
            ui::card_title(
                ui,
                None,
                "Update outdated maps",
                "Finds maps that changed on osu! since you downloaded them — the ones osu! marks “update to latest version” — and updates them in place.",
            );
            sign_in |= download_source_line(ui, self.oauth_session.is_some(), self.is_signing_in);
            if self.oauth_session.is_none() {
                ui.label(ui::faint("Checking works without signing in, just slower.").size(12.0));
            }
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                if self.is_checking_updates {
                    check_action = ui::job_controls(
                        ui,
                        Some(self.update_check_paused()),
                        "Stops after the current request; results so far are kept",
                    );
                } else {
                    let first_check = self.update_check_total == 0;
                    let button = if first_check {
                        ui::primary("Check for updates")
                    } else {
                        egui::Button::new(format!("{} Check again", icon::REFRESH))
                    };
                    if ui.add_enabled(!busy && !self.is_scanning, button).clicked() {
                        check = true;
                    }
                }
            });
            if self.is_checking_updates {
                ui.label(ui::muted(if self.update_check_paused() {
                    "Paused".to_owned()
                } else {
                    self.update_check_status.clone()
                }));
                if self.update_check_total > 0 {
                    ui::progress(
                        ui,
                        self.update_check_done as f32 / self.update_check_total as f32,
                        format!(
                            "{} of {} checked",
                            group_digits(self.update_check_done),
                            group_digits(self.update_check_total)
                        ),
                    );
                }
            } else if !self.update_check_status.is_empty() {
                ui.label(ui::muted(&self.update_check_status));
                if self.update_unavailable > 0 {
                    ui.label(ui::faint(format!(
                        "{} no longer online and skipped",
                        plural(self.update_unavailable, "set is", "sets are")
                    )));
                }
            }
            if let Some(note) = &self.update_check_db_note {
                ui::notice(ui, ui::NoticeKind::Warning, note, false);
            }

            if !self.outdated_sets.is_empty() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if self.is_updating {
                        update_action = ui::job_controls(
                            ui,
                            Some(self.update_paused()),
                            "Finishes the current download, then stops; sets already updated are kept",
                        );
                    } else if ui
                        .add_enabled(
                            !busy,
                            ui::primary(format!("Update all {}", plural(self.outdated_sets.len(), "set", "sets"))),
                        )
                        .clicked()
                    {
                        update_all = true;
                    }
                });
                if self.is_updating {
                    ui.label(ui::muted(if self.update_paused() {
                        "Paused".to_owned()
                    } else {
                        self.update_progress.clone()
                    }));
                }
                if self.update_total > 0 {
                    ui::progress(
                        ui,
                        self.update_done as f32 / self.update_total as f32,
                        format!(
                            "{} of {} done · {} updated · {} failed",
                            self.update_done,
                            self.update_total,
                            self.update_successes,
                            self.update_failures
                        ),
                    );
                }
                egui::ScrollArea::vertical()
                    .id_source("outdated_sets")
                    .max_height(300.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 6.0;
                        for set in &self.outdated_sets {
                            ui::inset_frame().show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.add(
                                            egui::Label::new(RichText::new(&set.title).strong())
                                                .truncate(true),
                                        );
                                        let mut details = format!(
                                            "{} of {} changed",
                                            set.outdated_count(),
                                            plural(
                                                set.total_checked(),
                                                "difficulty",
                                                "difficulties"
                                            )
                                        );
                                        if let Some(updated) = &set.remote_updated {
                                            details
                                                .push_str(&format!(" · updated online {updated}"));
                                        }
                                        if !set.status.is_empty() {
                                            details.push_str(&format!(" · {}", set.status));
                                        }
                                        let mut changed = set
                                            .outdated
                                            .iter()
                                            .map(|diff| diff.label.clone())
                                            .collect::<Vec<_>>()
                                            .join("\n");
                                        if set.unchecked > 0 {
                                            changed.push_str(&format!(
                                                "\n\n{} without an online id could not be checked",
                                                plural(set.unchecked, "difficulty", "difficulties")
                                            ));
                                        }
                                        ui.label(ui::muted(details).size(12.0))
                                            .on_hover_text(changed);
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add_enabled(!busy, egui::Button::new("Update"))
                                                .clicked()
                                            {
                                                update_one = Some(set.beatmapset_id);
                                            }
                                        },
                                    );
                                });
                            });
                        }
                    });
            } else if !self.is_checking_updates && self.update_check_total > 0 {
                ui::notice(
                    ui,
                    ui::NoticeKind::Success,
                    "Every checked map is up to date.",
                    false,
                );
            }
            activity_log(
                ui,
                "update_log",
                &self.update_log,
                ["updating", "updated", "failed", "no longer online"],
            );
        });

        if sign_in {
            self.start_oauth_login();
        }
        if check {
            self.start_update_check();
        }
        match check_action {
            ui::JobAction::TogglePause => self.toggle_update_check_pause(),
            ui::JobAction::Stop => self.stop_update_check(),
            ui::JobAction::None => {}
        }
        match update_action {
            ui::JobAction::TogglePause => self.toggle_update_pause(),
            ui::JobAction::Stop => self.stop_update(),
            ui::JobAction::None => {}
        }
        if update_all {
            self.start_update_all();
        }
        if let Some(id) = update_one {
            self.start_update_single(id);
        }
    }

    fn render_modes_card(&mut self, ui: &mut egui::Ui) {
        let Some(scan) = self.scan.clone() else {
            return;
        };
        let counts = count_modes(&scan.maps);
        let mut delete = false;
        ui::card(ui, |ui| {
            ui::card_title(
                ui,
                None,
                "Remove taiko, catch and mania difficulties",
                "Deletes difficulties made specifically for those modes. Converted maps and osu!standard difficulties are never touched.",
            );
            if counts.taiko + counts.catch + counts.mania == 0 {
                ui::notice(
                    ui,
                    ui::NoticeKind::Success,
                    "Your library has no taiko, catch or mania difficulties.",
                    false,
                );
                return;
            }
            ui.horizontal(|ui| {
                for (label, count, value) in [
                    ("Taiko", counts.taiko, &mut self.delete_taiko),
                    ("Catch", counts.catch, &mut self.delete_catch),
                    ("Mania", counts.mania, &mut self.delete_mania),
                ] {
                    if count == 0 {
                        *value = false;
                    }
                    ui.add_enabled(
                        count > 0,
                        egui::Checkbox::new(value, format!("{label} ({})", group_digits(count))),
                    );
                    ui.add_space(8.0);
                }
            });
            let selection = DeleteModeSelection {
                taiko: self.delete_taiko,
                catch: self.delete_catch,
                mania: self.delete_mania,
            };
            let delete_count = scan
                .maps
                .iter()
                .filter(|map| selection.matches(map.mode))
                .count();
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        delete_count > 0 && !self.is_scanning && !self.is_repairing,
                        ui::danger_outline(if delete_count > 0 {
                            format!("Delete {}…", plural(delete_count, "difficulty", "difficulties"))
                        } else {
                            "Delete…".to_owned()
                        }),
                    )
                    .on_hover_text("Asks for confirmation. Files are deleted permanently, not moved to the Recycle Bin.")
                    .clicked()
                {
                    delete = true;
                }
                if delete_count == 0 {
                    ui.label(ui::faint("Tick the modes to remove."));
                }
            });
            if delete {
                self.delete_confirmation = Some(DeleteIntent::NonStdModes(delete_count));
            }
        });
    }
}

//! App shell: the navigation rail (pages, library status, osu! account, app
//! version), the status bar, every modal dialog and the per-frame loop.
//!
//! Everything that is global — which osu! install is loaded, whether a job
//! is running, sign-in, app updates — lives in the rail so it is visible and
//! reachable from every page, instead of being scattered across tabs.

use super::*;
use crate::ui::{self, icon};
use eframe::egui::{self, RichText};

impl eframe::App for MapManagerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background(ctx);
        self.skin_editor.poll(ctx);
        self.poll_audio_playback();
        // Auto-add rules are written once the pointer is released, not on
        // every frame of a slider drag.
        if self.auto_rules_dirty && !ctx.input(|input| input.pointer.any_down()) {
            self.auto_rules_dirty = false;
            self.save_auto_collections();
        }
        if self.any_job_running()
            || self.rollback_rx.is_some()
            || self.extras_image_rx.is_some()
            || self.audio_player.is_some()
            || self.app_update_checking
            || self.scan_cache_rx.is_some()
            || !self.background_in_flight.is_empty()
            || self.skin_editor.needs_repaint()
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }

        // Order matters: the status bar spans the full width, the rail the
        // remaining height, and the page fills what is left.
        self.render_status_bar(ctx);
        self.render_nav_rail(ctx);
        self.refresh_filtered_maps();
        self.refresh_repair_jobs();

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(ui::BG).inner_margin(egui::Margin {
                left: 24.0,
                right: 24.0,
                top: 20.0,
                bottom: 12.0,
            }))
            .show(ctx, |ui| match self.active_tab {
                AppTab::Library => self.render_library_page(ui),
                AppTab::Collections => self.render_collections_page(ui),
                AppTab::Maintenance => self.render_fix_page(ui),
                AppTab::Shrink => self.render_shrink_page(ui),
                AppTab::Extras => self.render_extras_page(ui),
                AppTab::SkinEditor => self.render_skins_page(ui),
            });

        self.handle_dropped_files(ctx);
        self.skin_editor.show_dialogs(ctx);
        self.maybe_show_delete_confirmation(ctx);
        self.maybe_show_name_dialog(ctx);
        self.maybe_show_app_update_window(ctx);
        ui::show_toasts(ctx, &mut self.toasts);
    }
}

impl MapManagerApp {
    /// Any job that writes to or downloads into the library.
    pub(super) fn any_job_running(&self) -> bool {
        self.is_scanning
            || self.is_repairing
            || self.is_checking_updates
            || self.is_updating
            || self.is_analyzing
            || self.is_shrinking
            || self.extras_running
            || self.extras_rolling_back
    }

    fn tab_busy(&self, tab: AppTab) -> bool {
        match tab {
            AppTab::Library => self.is_scanning || self.scan_cache_rx.is_some(),
            AppTab::Collections => false,
            AppTab::Maintenance => {
                self.is_repairing || self.is_checking_updates || self.is_updating
            }
            AppTab::Shrink => self.is_analyzing || self.is_shrinking,
            AppTab::Extras => self.extras_running || self.extras_rolling_back,
            AppTab::SkinEditor => false,
        }
    }

    fn tab_badge(&self, tab: AppTab) -> Option<(String, egui::Color32)> {
        match tab {
            AppTab::Library if !self.selected_md5s.is_empty() => {
                Some((group_digits(self.selected_md5s.len()), ui::ACCENT))
            }
            AppTab::Collections if !self.collections.is_empty() => {
                Some((self.collections.len().to_string(), ui::TEXT_MUTED))
            }
            AppTab::Maintenance => {
                let problems = self.repair_jobs_cache.len() + self.outdated_sets.len();
                (problems > 0).then(|| (group_digits(problems), ui::WARNING))
            }
            _ => None,
        }
    }

    fn render_nav_rail(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("nav_rail")
            .resizable(false)
            .exact_width(220.0)
            .frame(
                egui::Frame::none()
                    .fill(ui::RAIL)
                    .stroke(egui::Stroke::new(1.0_f32, ui::BORDER))
                    .inner_margin(egui::Margin::symmetric(12.0, 14.0)),
            )
            .show(ctx, |ui| {
                // Brand.
                ui.horizontal(|ui| {
                    if let Some(logo) = &self.app_logo {
                        ui.add(egui::Image::from_texture((
                            logo.id(),
                            egui::vec2(22.0, 22.0),
                        )));
                    }
                    ui.label(RichText::new("osu! Map Manager").size(15.0).strong());
                });
                ui.add_space(14.0);

                for (group, tabs) in [
                    ("Maps", &[AppTab::Library, AppTab::Collections][..]),
                    (
                        "Maintenance",
                        &[AppTab::Maintenance, AppTab::Shrink, AppTab::Extras][..],
                    ),
                    ("Skins", &[AppTab::SkinEditor][..]),
                ] {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui::overline(ui, group);
                    });
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for &tab in tabs {
                        let response = ui::nav_item(
                            ui,
                            tab.icon(),
                            tab.label(),
                            self.active_tab == tab,
                            self.tab_badge(tab),
                            self.tab_busy(tab),
                        );
                        if response.on_hover_text(tab.subtitle()).clicked() {
                            self.active_tab = tab;
                        }
                    }
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.add_space(10.0);
                }

                // Footer pinned to the bottom of the rail: library source,
                // account and app version — global state, visible everywhere.
                egui::TopBottomPanel::bottom("rail_footer")
                    .frame(egui::Frame::none())
                    .show_separator_line(false)
                    .show_inside(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        self.render_library_box(ui);
                        self.render_account_box(ui);
                        self.render_version_row(ui);
                    });
            });
    }

    /// The loaded osu! install: folder, map counts, rescan. The single place
    /// where the library source is set, reachable from every page.
    fn render_library_box(&mut self, ui: &mut egui::Ui) {
        ui::inset_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.horizontal(|ui| {
                    ui::overline(ui, "osu! library");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.menu_button(RichText::new(icon::GEAR).color(ui::TEXT_MUTED), |ui| {
                            ui.label(RichText::new("Scan options").strong());
                            ui.checkbox(&mut self.skip_parse_timeouts, "Skip maps that time out")
                                .on_hover_text("Maps that take too long to parse are left out instead of reported");
                            ui.checkbox(&mut self.skip_parse_errors, "Skip maps that fail to parse")
                                .on_hover_text("Broken .osu files are left out instead of reported");
                        })
                        .response
                        .on_hover_text("Scan options");
                    });
                });

                if self.songs_dir_editing || self.songs_dir.trim().is_empty() {
                    self.render_folder_editor(ui);
                    return;
                }

                ui.horizontal(|ui| {
                    let path = self.songs_dir.clone();
                    ui.add(egui::Label::new(RichText::new(&path).size(12.0)).truncate(true))
                        .on_hover_text(format!("Songs folder: {path}"));
                });
                if let Some(scan) = &self.scan {
                    ui.label(ui::muted(format!(
                        "{} · {}",
                        plural(scan.maps.len(), "map", "maps"),
                        plural(scan.sets.len(), "set", "sets")
                    )));
                } else if self.scan_cache_rx.is_some() {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0));
                        ui.label(ui::muted("Loading library…"));
                    });
                } else {
                    ui.label(ui::muted("Not loaded yet"));
                }

                if self.is_scanning {
                    let fraction = if self.scan_total > 0 {
                        self.scanned_maps as f32 / self.scan_total as f32
                    } else {
                        0.0
                    };
                    ui::progress(
                        ui,
                        fraction,
                        if self.scan_total > 0 {
                            format!("{} / {}", group_digits(self.scanned_maps), group_digits(self.scan_total))
                        } else {
                            "Starting…".to_owned()
                        },
                    );
                    if ui.button(format!("{} Stop scan", icon::STOP)).clicked() {
                        self.stop_scan();
                    }
                } else {
                    ui.horizontal(|ui| {
                        let busy = self.scan_cache_rx.is_some();
                        if self.scan.is_none() {
                            if ui.add_enabled(!busy, ui::primary("Load my maps")).clicked() {
                                self.start_scan();
                            }
                        } else if ui
                            .add_enabled(!busy, egui::Button::new(format!("{} Rescan", icon::REFRESH)))
                            .on_hover_text("Read new and changed maps from the Songs folder")
                            .clicked()
                        {
                            self.start_scan();
                        }
                        if ui::link(ui, "Change folder").clicked() {
                            self.songs_dir_editing = true;
                        }
                    });
                }
            });
        });
    }

    fn render_folder_editor(&mut self, ui: &mut egui::Ui) {
        ui.label(ui::muted("Your osu! Songs folder"));
        let response = ui.add(
            egui::TextEdit::singleline(&mut self.songs_dir)
                .hint_text(r"C:\…\osu!\Songs")
                .desired_width(f32::INFINITY),
        );
        let submitted =
            response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let mut apply = submitted;
        ui.horizontal(|ui| {
            if ui.button("Browse…").clicked()
                && let Some(folder) = rfd::FileDialog::new().pick_folder()
            {
                self.songs_dir = folder.display().to_string();
                apply = true;
            }
            if ui
                .add_enabled(!self.songs_dir.trim().is_empty(), ui::primary("Use folder"))
                .clicked()
            {
                apply = true;
            }
        });
        if apply && !self.songs_dir.trim().is_empty() {
            self.songs_dir_editing = false;
            // Switching installs reloads that install's cached library,
            // collections, sign-in and settings right away.
            self.sync_library_state();
            self.load_collections();
            if self.scan.is_none() {
                self.status = "Folder set — press Load my maps to read your beatmaps".to_owned();
            }
        }
    }

    fn render_account_box(&mut self, ui: &mut egui::Ui) {
        ui::inset_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui::overline(ui, "osu! account");
                if self.oauth_session.is_some() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon::CHECK).color(ui::SUCCESS));
                        ui.label("Signed in")
                            .on_hover_text("Downloads use the official osu! API");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui::quiet(ui, "Sign out").clicked() {
                                self.sign_out();
                            }
                        });
                    });
                } else if self.is_signing_in {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0));
                        ui.label(ui::muted("Finish signing in in your browser"));
                    });
                    if let Some(url) = self.oauth_pending_url.clone()
                        && ui::link(ui, "No browser tab? Copy the link")
                            .on_hover_text(&url)
                            .clicked()
                    {
                        ui.ctx().copy_text(url);
                        self.toast(
                            ui::NoticeKind::Info,
                            "Sign-in link copied — paste it into your browser",
                        );
                    }
                } else {
                    if ui
                        .add_sized(
                            [ui.available_width(), 28.0],
                            egui::Button::new("Sign in with osu!"),
                        )
                        .on_hover_text(
                            "Optional. Repairs and updates then download through the official \
                             osu! API instead of a mirror, and update checks run faster.",
                        )
                        .clicked()
                    {
                        self.start_oauth_login();
                    }
                    ui.label(ui::faint("Optional · faster, official downloads").size(11.0));
                }
            });
        });
    }

    fn render_version_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(ui::faint(app_update::current_version_text()).size(11.5));
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| match self.app_update_release.clone() {
                    Some(release) => {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("Update to {}", release.tag))
                                        .size(12.0)
                                        .strong()
                                        .color(ui::ON_ACCENT),
                                )
                                .fill(ui::SUCCESS)
                                .stroke(egui::Stroke::NONE),
                            )
                            .on_hover_text("A new version is available — see what changed")
                            .clicked()
                        {
                            self.app_update_window_open = true;
                        }
                    }
                    None => {
                        if ui::quiet(ui, "Check for updates").clicked() {
                            self.app_update_window_open = true;
                            self.start_app_update_check();
                        }
                    }
                },
            );
        });
    }

    fn render_status_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status_bar")
            .exact_height(30.0)
            .frame(
                egui::Frame::none()
                    .fill(ui::RAIL)
                    .stroke(egui::Stroke::new(1.0_f32, ui::BORDER))
                    .inner_margin(egui::Margin::symmetric(14.0, 4.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let status = if self.is_scanning {
                        scan_progress_status(self.scanned_maps, self.scan_total, self.matched_maps)
                    } else if self.is_repairing && !self.repair_progress.is_empty() {
                        self.repair_progress.clone()
                    } else if self.is_checking_updates && !self.update_check_status.is_empty() {
                        self.update_check_status.clone()
                    } else if self.is_updating && !self.update_progress.is_empty() {
                        self.update_progress.clone()
                    } else {
                        self.status.clone()
                    };
                    if self.any_job_running() {
                        ui.add(egui::Spinner::new().size(12.0));
                    }

                    // Right side first (right-to-left), so the status text
                    // takes exactly the space that is left.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if ui
                            .add(
                                egui::Label::new(ui::faint("Email").size(11.5).underline())
                                    .sense(egui::Sense::click()),
                            )
                            .on_hover_text("Copy the maintainer's email: feel@neuronotes.dev")
                            .clicked()
                        {
                            ui.ctx().copy_text("feel@neuronotes.dev".to_owned());
                            self.toast(ui::NoticeKind::Info, "Email address copied");
                        }
                        if ui
                            .add(
                                egui::Label::new(ui::faint("GitHub").size(11.5).underline())
                                    .sense(egui::Sense::click()),
                            )
                            .on_hover_text("Open the issue tracker")
                            .clicked()
                        {
                            let _ = webbrowser::open(
                                "https://github.com/feelvm/osu-map-manager/issues",
                            );
                        }
                        ui.label(ui::faint("Report a bug:").size(11.5));

                        if let Some(player) = self.audio_player.as_ref() {
                            let paused = player.sink.is_paused();
                            let filename = player
                                .path
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("map audio")
                                .to_owned();
                            ui.separator();
                            if ui
                                .small_button(icon::STOP)
                                .on_hover_text("Stop the preview")
                                .clicked()
                            {
                                self.stop_audio_playback();
                            }
                            if ui
                                .small_button(if paused { icon::PLAY } else { icon::PAUSE })
                                .on_hover_text(if paused { "Resume" } else { "Pause" })
                                .clicked()
                            {
                                self.toggle_audio_pause();
                            }
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("{} {filename}", icon::MUSIC))
                                        .size(12.0)
                                        .color(ui::ACCENT),
                                )
                                .truncate(true),
                            )
                            .on_hover_text("Now playing");
                            ui.separator();
                        }

                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&status).size(12.5).color(ui::TEXT_MUTED),
                                )
                                .truncate(true),
                            )
                            .on_hover_text(status);
                        });
                    });
                });
            });
    }

    /// Files dropped onto the window: an image on the Backgrounds page is
    /// imported as the new background.
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|input| input.raw.dropped_files.clone());
        if dropped.is_empty() || self.active_tab != AppTab::Extras {
            return;
        }
        if let Some(path) = dropped.into_iter().find_map(|file| file.path) {
            self.import_extras_image(path);
        }
    }

    pub(super) fn maybe_show_delete_confirmation(&mut self, ctx: &egui::Context) {
        let Some(intent) = self.delete_confirmation.clone() else {
            return;
        };

        // (title, message, confirm label, destructive?)
        let (title, message, confirm_label, destructive) = match &intent {
            DeleteIntent::Collection(name) => (
                "Delete collection?",
                format!(
                    "“{name}” will be removed from osu!. The maps themselves stay installed.\n\n\
                     collection.db is backed up first, so this can be undone with Restore backup."
                ),
                "Delete collection",
                true,
            ),
            DeleteIntent::NonStdModes(count) => (
                "Delete difficulties permanently?",
                format!(
                    "{} will be deleted from disk. They do not go to the Recycle Bin and \
                     cannot be restored by this app.\n\nConverted maps and osu!standard \
                     difficulties are not affected.",
                    plural(*count, "difficulty file", "difficulty files")
                ),
                "Delete files",
                true,
            ),
            DeleteIntent::RestoreBackup => {
                let current_collections = self.collections.len();
                let current_maps: usize = self.collections.iter().map(|c| c.hashes.len()).sum();
                let message = match self.cached_collection_backup_info() {
                    Some(info) => format!(
                        "Go back to the collection.db saved on {}?\n\n\
                         Backup: {}, {}\nNow: {}, {}\n\n\
                         Every collection change made since then is lost.",
                        info.when,
                        plural(info.collections, "collection", "collections"),
                        plural(info.maps, "map", "maps"),
                        plural(current_collections, "collection", "collections"),
                        plural(current_maps, "map", "maps")
                    ),
                    None => "No backup is available.".to_owned(),
                };
                (
                    "Restore collections backup?",
                    message,
                    "Restore backup",
                    true,
                )
            }
            DeleteIntent::SaveCollection {
                name,
                maps,
                hashes,
                exists,
            } => {
                let message = if *exists {
                    format!(
                        "Replace everything in “{name}” with your {}?\n\n\
                         The collection's current maps are dropped unless they are also \
                         selected. collection.db is backed up first.",
                        if hashes > maps {
                            format!(
                                "{} (+{} not installed)",
                                plural(*maps, "selected map", "selected maps"),
                                hashes - maps
                            )
                        } else {
                            plural(*maps, "selected map", "selected maps")
                        }
                    )
                } else {
                    format!(
                        "Create “{name}” with your {}?",
                        plural(*hashes, "selected map", "selected maps")
                    )
                };
                (
                    "Replace collection contents?",
                    message,
                    "Replace contents",
                    *exists,
                )
            }
            DeleteIntent::SetBackground { sets } => (
                "Replace every background?",
                format!(
                    "The chosen image is written over the background files of {}.\n\n\
                     • .osu/.osb files are never changed, so scores keep working\n\
                     • Every original image is backed up for Undo\n\
                     • Close osu! before continuing",
                    plural(*sets, "beatmap set", "beatmap sets")
                ),
                "Replace backgrounds",
                false,
            ),
            DeleteIntent::ShrinkRun { sets } => (
                "Shrink files now?",
                format!(
                    "Song audio, background videos and images in {} will be re-encoded.\n\n\
                     • Backups: {}\n\
                     • Filenames and .osu files never change, so scores keep working\n\
                     • Close osu! before continuing",
                    plural(*sets, "beatmap set", "beatmap sets"),
                    if self.shrink_options.backup {
                        "on — each set is zipped first and can be restored"
                    } else {
                        "OFF — changes cannot be undone"
                    }
                ),
                "Shrink",
                !self.shrink_options.backup,
            ),
            DeleteIntent::RestoringShrinkBackup { folder, .. } => (
                "Restore this backup?",
                format!(
                    "“{folder}” is replaced with the copy zipped before shrinking.\n\n\
                     Changes made to the folder since then are lost."
                ),
                "Restore",
                true,
            ),
            DeleteIntent::ExtrasRollback {
                folders,
                image_name,
            } => (
                "Undo background change?",
                format!(
                    "Every background replaced by “{image_name}” ({}) gets its original image \
                     back, and files the change created are removed.",
                    plural(*folders, "set folder", "set folders")
                ),
                "Undo change",
                false,
            ),
            DeleteIntent::LoadCollection { name, replaces } => (
                "Replace your selection?",
                format!(
                    "Your current {} will be replaced by the maps in “{name}”.",
                    plural(*replaces, "selected map", "selected maps")
                ),
                "Replace selection",
                false,
            ),
        };

        let choice = ui::modal(ctx, "confirm_dialog", title, 440.0, |ui| {
            ui.add(egui::Label::new(RichText::new(&message).color(ui::TEXT_MUTED)).wrap(true));
            let button = if destructive {
                ui::danger(confirm_label)
            } else {
                ui::primary(confirm_label)
            };
            ui::dialog_buttons(ui, button, true)
        })
        .unwrap_or(ui::DialogChoice::None);

        match choice {
            ui::DialogChoice::None => {}
            ui::DialogChoice::Cancel => self.delete_confirmation = None,
            ui::DialogChoice::Confirm => {
                self.delete_confirmation = None;
                match intent {
                    DeleteIntent::Collection(_) => self.delete_selected_collection(),
                    DeleteIntent::NonStdModes(_) => self.delete_selected_non_std_modes(),
                    DeleteIntent::RestoreBackup => self.restore_collection_backup(),
                    DeleteIntent::SaveCollection { name, .. } => {
                        self.collection_name = name;
                        self.save_selection_to_collection();
                    }
                    DeleteIntent::SetBackground { .. } => self.start_extras_apply(),
                    DeleteIntent::ShrinkRun { .. } => self.start_shrink_run(),
                    DeleteIntent::RestoringShrinkBackup { index, .. } => {
                        self.restore_shrink_backup(index)
                    }
                    DeleteIntent::ExtrasRollback { .. } => self.start_extras_rollback(),
                    DeleteIntent::LoadCollection { .. } => {
                        self.load_selected_collection_into_selection()
                    }
                }
            }
        }
    }

    /// Opens the shared name dialog for a new collection.
    pub(super) fn open_new_collection_dialog(&mut self) {
        self.name_dialog = Some(NameDialog {
            kind: NameDialogKind::NewCollection,
            name: String::new(),
            include_selection: !self.selected_md5s.is_empty(),
            error: None,
        });
    }

    pub(super) fn open_rename_dialog(&mut self, old: String) {
        self.name_dialog = Some(NameDialog {
            name: old.clone(),
            kind: NameDialogKind::RenameCollection { old },
            include_selection: false,
            error: None,
        });
    }

    fn maybe_show_name_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.name_dialog.take() else {
            return;
        };
        let selected = self.selected_md5s.len();
        let (title, confirm) = match &dialog.kind {
            NameDialogKind::NewCollection => ("New collection", "Create collection"),
            NameDialogKind::RenameCollection { .. } => ("Rename collection", "Rename"),
        };
        let choice = ui::modal(ctx, "name_dialog", title, 400.0, |ui| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut dialog.name)
                    .hint_text("Collection name, e.g. Farm maps")
                    .desired_width(f32::INFINITY)
                    .margin(egui::vec2(8.0, 6.0)),
            );
            // Type straight away: focus the field unless something else
            // (the checkbox) was just focused on purpose.
            if ui.memory(|memory| memory.focused().is_none()) {
                response.request_focus();
            }
            if response.changed() {
                dialog.error = None;
            }
            if matches!(dialog.kind, NameDialogKind::NewCollection) {
                ui.add_enabled_ui(selected > 0, |ui| {
                    ui.checkbox(
                        &mut dialog.include_selection,
                        format!(
                            "Add the {}",
                            plural(selected, "selected map", "selected maps")
                        ),
                    );
                });
                if selected == 0 {
                    ui.label(ui::faint(
                        "The collection starts empty — select maps in the Library to fill it.",
                    ));
                }
            }
            if let Some(error) = &dialog.error {
                ui.label(RichText::new(error).color(ui::DANGER));
            }
            let name = dialog.name.trim();
            let unchanged =
                matches!(&dialog.kind, NameDialogKind::RenameCollection { old } if old == name);
            ui::dialog_buttons(ui, ui::primary(confirm), !name.is_empty() && !unchanged)
        })
        .unwrap_or(ui::DialogChoice::None);

        match choice {
            ui::DialogChoice::Cancel => {}
            ui::DialogChoice::None => self.name_dialog = Some(dialog),
            ui::DialogChoice::Confirm => {
                let name = dialog.name.trim().to_owned();
                let taken = self
                    .collections
                    .iter()
                    .any(|collection| collection.name == name);
                match dialog.kind.clone() {
                    NameDialogKind::NewCollection => {
                        if taken {
                            dialog.error = Some(
                                "A collection with this name already exists — pick another name, \
                                 or add maps to it from its page."
                                    .to_owned(),
                            );
                            self.name_dialog = Some(dialog);
                        } else if dialog.include_selection && selected > 0 {
                            // A brand-new name: save_selection writes the
                            // selection as a fresh collection.
                            self.selected_collection_index = None;
                            self.collection_name = name;
                            self.save_selection_to_collection();
                        } else {
                            self.create_collection(&name);
                        }
                    }
                    NameDialogKind::RenameCollection { old } => {
                        if taken {
                            dialog.error =
                                Some("A collection with this name already exists.".to_owned());
                            self.name_dialog = Some(dialog);
                        } else {
                            self.rename_collection(&old, &name);
                        }
                    }
                }
            }
        }
    }

    pub(super) fn maybe_show_app_update_window(&mut self, ctx: &egui::Context) {
        if !self.app_update_window_open {
            return;
        }
        let mut close = false;
        let mut check_now = false;
        let mut download_now = false;
        let mut open_releases = false;
        let busy =
            self.app_update_checking || self.app_update_downloading || self.app_update_installing;
        ui::modal(ctx, "app_update", "App updates", 460.0, |ui| {
            ui.label(ui::muted(format!(
                "You have {}. Updating downloads the new version from GitHub, replaces the app and restarts it.",
                app_update::current_version_text()
            )));
            ui.add_space(6.0);
            if self.app_update_checking {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0));
                    ui.label("Checking for a newer version…");
                });
            }
            if self.app_update_downloading {
                let fraction = match self.app_update_total {
                    Some(total) if total > 0 => self.app_update_downloaded as f32 / total as f32,
                    _ => 0.0,
                };
                ui::progress(ui, fraction, "Downloading…");
            }
            if self.app_update_installing {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0));
                    ui.label("Installing… the app restarts automatically.");
                });
            }
            if let Some(release) = self.app_update_release.clone() {
                ui::notice(
                    ui,
                    ui::NoticeKind::Success,
                    &format!("{} is available", release.tag),
                    false,
                );
                if !release.notes.trim().is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new("What's new").strong());
                    ui::inset_frame().show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(180.0)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(release.notes.clone());
                            });
                    });
                }
            } else if self.app_update_up_to_date {
                ui::notice(
                    ui,
                    ui::NoticeKind::Success,
                    "You're on the latest version.",
                    false,
                );
            } else if !self.app_update_status.is_empty() && !self.app_update_checking {
                ui.label(ui::muted(self.app_update_status.clone()));
            }
            if let Some(error) = self.app_update_error.clone() {
                ui::notice(ui, ui::NoticeKind::Error, &error, false);
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui::link(ui, "Release notes on GitHub").clicked() {
                    open_releases = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(release) = self.app_update_release.clone() {
                        if ui
                            .add_enabled(!busy, ui::primary("Download & restart"))
                            .on_hover_text(format!("Downloads {}", release.asset_name))
                            .clicked()
                        {
                            download_now = true;
                        }
                    } else if ui
                        .add_enabled(!busy, egui::Button::new("Check again"))
                        .clicked()
                    {
                        check_now = true;
                    }
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
            });
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) && !self.app_update_installing
            {
                close = true;
            }
        });
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if close {
            self.app_update_window_open = false;
        }
        if check_now {
            self.start_app_update_check();
        }
        if download_now {
            self.start_app_update_download();
        }
        if open_releases {
            let _ = webbrowser::open(&format!(
                "https://github.com/{}/{}/releases/latest",
                app_update::GITHUB_OWNER,
                app_update::GITHUB_REPO
            ));
        }
    }
}

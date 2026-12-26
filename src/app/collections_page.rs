//! Collections page: the collection list on the left, the picked
//! collection's details on the right. Every action names the collection it
//! changes and what happens to the maps, so there is no hidden "current
//! name" state to keep in sync.

use super::library::{filter_chip_labels, filter_editor_wide};
use super::*;
use crate::ui::{self, icon};
use eframe::egui::{self, RichText};

const CONTENT_ROW_HEIGHT: f32 = 30.0;

impl MapManagerApp {
    pub(super) fn render_collections_page(&mut self, ui: &mut egui::Ui) {
        let backup = self.cached_collection_backup_info();
        ui::page_header(ui, "Collections", AppTab::Collections.subtitle(), |ui| {
            let restore_hover = match &backup {
                Some(info) => format!(
                    "Go back to the automatic backup from {} ({}, {})",
                    info.when,
                    plural(info.collections, "collection", "collections"),
                    plural(info.maps, "map", "maps")
                ),
                None => "No backup yet — one is made automatically before every change".to_owned(),
            };
            if ui
                .add_enabled(
                    backup.is_some(),
                    egui::Button::new(format!("{} Restore backup…", icon::UNDO)),
                )
                .on_hover_text(restore_hover.clone())
                .on_disabled_hover_text(restore_hover)
                .clicked()
            {
                self.delete_confirmation = Some(DeleteIntent::RestoreBackup);
            }
            if ui
                .button(format!("{} Reload", icon::REFRESH))
                .on_hover_text("Re-read collection.db, e.g. after changing collections in osu!")
                .clicked()
            {
                self.load_collections();
            }
        });

        if self.collection_db_path().is_none() {
            ui::card(ui, |ui| {
                ui::empty_state(
                    ui,
                    icon::FOLDER,
                    "Choose your osu! folder first",
                    "Set the Songs folder in the library box at the bottom left.",
                    None,
                );
            });
            return;
        }

        egui::SidePanel::left("collection_list")
            .resizable(false)
            .exact_width(272.0)
            .frame(egui::Frame::none().inner_margin(egui::Margin {
                left: 0.0,
                right: 16.0,
                top: 0.0,
                bottom: 0.0,
            }))
            .show_inside(ui, |ui| self.render_collection_list(ui));

        let Some(index) = self
            .selected_collection_index
            .filter(|&index| index < self.collections.len())
        else {
            ui::card(ui, |ui| {
                if self.collections.is_empty() {
                    if ui::empty_state(
                        ui,
                        icon::COLLECTIONS,
                        "No collections yet",
                        "Create one here, or select maps in the Library and use “Add to collection”.",
                        Some("New collection"),
                    ) {
                        self.open_new_collection_dialog();
                    }
                } else {
                    ui::empty_state(
                        ui,
                        icon::COLLECTIONS,
                        "Pick a collection",
                        "Choose one on the left to see its maps, add your selection or set up auto-add.",
                        None,
                    );
                }
            });
            return;
        };

        egui::ScrollArea::vertical()
            .id_source("collection_detail")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(notice) = self.collection_notice.clone()
                    && ui::notice(
                        ui,
                        if notice.ok {
                            ui::NoticeKind::Success
                        } else {
                            ui::NoticeKind::Error
                        },
                        &notice.message,
                        true,
                    )
                {
                    self.collection_notice = None;
                }
                if self.collection_notice.is_some() {
                    ui.add_space(ui::GAP);
                }
                self.render_collection_overview(ui, index);
                ui.add_space(ui::GAP);
                self.render_auto_add(ui, index);
                ui.add_space(ui::GAP);
                self.render_collection_contents(ui, index);
            });
    }

    fn render_collection_list(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_sized(
                [ui.available_width(), 32.0],
                ui::primary(format!("{} New collection", icon::ADD)),
            )
            .clicked()
        {
            self.open_new_collection_dialog();
        }
        ui.add_space(8.0);
        if self.collections.is_empty() {
            ui.label(ui::faint("No collections in collection.db yet."));
            return;
        }
        ui::overline(
            ui,
            &plural(self.collections.len(), "collection", "collections"),
        );
        egui::ScrollArea::vertical()
            .id_source("collection_rows")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let mut picked = None;
                for (index, collection) in self.collections.iter().enumerate() {
                    let auto = self
                        .auto_collections
                        .collections
                        .get(&collection.name)
                        .is_some_and(|config| config.enabled);
                    let response = ui::nav_item(
                        ui,
                        if auto { "⚡" } else { icon::COLLECTIONS },
                        &collection.name,
                        self.selected_collection_index == Some(index),
                        Some((group_digits(collection.hashes.len()), ui::TEXT_MUTED)),
                        false,
                    );
                    let response = if auto {
                        response
                            .on_hover_text(format!("{} · auto-adds new downloads", collection.name))
                    } else {
                        response.on_hover_text(&collection.name)
                    };
                    if response.clicked() {
                        picked = Some(index);
                    }
                }
                if let Some(index) = picked {
                    if self.selected_collection_index != Some(index) {
                        self.collection_notice = None;
                    }
                    self.selected_collection_index = Some(index);
                }
            });
    }

    fn render_collection_overview(&mut self, ui: &mut egui::Ui, index: usize) {
        let (name, hash_count) = {
            let collection = &self.collections[index];
            (collection.name.clone(), collection.hashes.len())
        };
        self.refresh_collection_contents();
        let installed = self.collection_contents_cache.len();
        let selected = self.selected_md5s.len();

        ui::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(RichText::new(&name).size(20.0).strong()).truncate(true));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(ui::danger_outline("Delete…")).clicked() {
                        self.delete_confirmation = Some(DeleteIntent::Collection(name.clone()));
                    }
                    if ui.button("Rename…").clicked() {
                        self.open_rename_dialog(name.clone());
                    }
                });
            });
            let missing = hash_count.saturating_sub(installed);
            ui.label(ui::muted(if self.scan.is_none() {
                plural(hash_count, "map", "maps")
            } else if missing > 0 {
                format!(
                    "{} · {} not installed",
                    plural(hash_count, "map", "maps"),
                    group_digits(missing)
                )
            } else {
                plural(hash_count, "map", "maps")
            }));
            ui.add_space(8.0);

            ui::overline(ui, "Your selection");
            if selected == 0 {
                ui.horizontal(|ui| {
                    ui.label(ui::muted("No maps selected."));
                    if ui::link(ui, "Pick maps in the Library ›").clicked() {
                        self.active_tab = AppTab::Library;
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(ui::primary(format!(
                            "{} Add {} to “{}”",
                            icon::ADD,
                            plural(selected, "selected map", "selected maps"),
                            shorten(&name, 24)
                        )))
                        .on_hover_text("Adds the maps; maps already in the collection are kept and not duplicated")
                        .clicked()
                    {
                        self.add_selected_to_collection(&name);
                    }
                    if ui
                        .button("Replace contents…")
                        .on_hover_text("Make the collection contain exactly your selection")
                        .clicked()
                    {
                        self.delete_confirmation = Some(DeleteIntent::SaveCollection {
                            name: name.clone(),
                            maps: self.selected_maps.len(),
                            hashes: self.selected_md5s.len(),
                            exists: true,
                        });
                    }
                });
            }
            ui.horizontal(|ui| {
                if ui
                    .button("Load into selection")
                    .on_hover_text(
                        "Select exactly this collection's maps — e.g. to review or trim them \
                         in the Library, then use Replace contents",
                    )
                    .clicked()
                {
                    if selected > 0 {
                        self.delete_confirmation = Some(DeleteIntent::LoadCollection {
                            name: name.clone(),
                            replaces: selected,
                        });
                    } else {
                        self.load_selected_collection_into_selection();
                    }
                }
            });
        });
    }

    fn render_auto_add(&mut self, ui: &mut egui::Ui, index: usize) {
        let name = self.collections[index].name.clone();
        let mut enabled = self
            .auto_collections
            .collections
            .get(&name)
            .is_some_and(|config| config.enabled);
        let mut changed = false;
        let mut rules_changed = false;
        let mut add_all = false;
        ui::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("⚡ Auto-add new downloads")
                        .size(16.0)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if enabled { "On" } else { "Off" };
                    if ui.checkbox(&mut enabled, label).changed() {
                        changed = true;
                    }
                });
            });
            ui::hint(
                ui,
                "After each library scan, newly downloaded difficulties that match the rules \
                 below are added to this collection automatically.",
            );
            if !enabled {
                return;
            }
            ui.add_space(6.0);
            let mut rules = self
                .auto_collections
                .collections
                .get(&name)
                .map(|config| config.filters.clone())
                .unwrap_or_else(BeatmapFilters::with_full_ranges);
            rules.normalize_ranges();
            ui.horizontal(|ui| {
                ui::overline(ui, "Rules");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if rules.is_active() && ui::link(ui, "Clear rules").clicked() {
                        rules.clear_all();
                        rules_changed = true;
                    }
                    let library_chips = filter_chip_labels(&self.filters);
                    let hover = if library_chips.is_empty() {
                        "The Library has no filters set".to_owned()
                    } else {
                        format!("Library filters: {}", library_chips.join(", "))
                    };
                    if ui
                        .add_enabled(
                            !library_chips.is_empty(),
                            egui::Button::new("Copy from Library"),
                        )
                        .on_hover_text(hover)
                        .on_disabled_hover_text("The Library has no filters set")
                        .clicked()
                    {
                        rules = self.filters.clone();
                        rules_changed = true;
                    }
                });
            });
            ui::inset_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                rules_changed |= filter_editor_wide(ui, &mut rules, &format!("auto_fields_{name}"));
            });
            if filter_chip_labels(&rules).is_empty() {
                ui.label(ui::muted("No rules set — every new map will be added."));
            }
            if rules_changed {
                let config = self
                    .auto_collections
                    .collections
                    .entry(name.clone())
                    .or_default();
                config.filters = rules;
                self.auto_rules_dirty = true;
            }
            ui.add_space(4.0);
            if self.scan.is_some() {
                let (matching, total) = self.cached_auto_match_count();
                ui.horizontal(|ui| {
                    ui.label(ui::muted(format!(
                        "{} of {} in your library match today.",
                        group_digits(matching),
                        plural(total, "map", "maps")
                    )));
                    if ui
                        .add_enabled(
                            matching > 0,
                            egui::Button::new(format!("Add those {} now", group_digits(matching))),
                        )
                        .on_hover_text(
                            "Also add matching maps you already have, not only future downloads",
                        )
                        .clicked()
                    {
                        add_all = true;
                    }
                });
            }
        });
        if changed {
            let config = self
                .auto_collections
                .collections
                .entry(name.clone())
                .or_default();
            config.enabled = enabled;
            self.save_auto_collections();
        }
        if add_all {
            self.add_all_matching_to_collection(&name);
        }
    }

    fn render_collection_contents(&mut self, ui: &mut egui::Ui, index: usize) {
        let name = self.collections[index].name.clone();
        let hash_count = self.collections[index].hashes.len();
        let mut remove: Option<String> = None;
        ui::card(ui, |ui| {
            ui::card_title(ui, None, "Maps in this collection", "");
            if hash_count == 0 {
                ui.label(ui::muted(
                    "Empty. Select maps in the Library and add them here.",
                ));
                return;
            }
            if self.scan.is_none() {
                ui.label(ui::muted(
                    "Load your maps to see titles instead of file hashes.",
                ));
            }
            let row_pitch = CONTENT_ROW_HEIGHT + ui.spacing().item_spacing.y;
            let height = (hash_count as f32 * row_pitch).min(420.0);
            egui::ScrollArea::vertical()
                .id_source(("collection_contents", index))
                .max_height(height)
                .auto_shrink([false, true])
                .show_rows(ui, CONTENT_ROW_HEIGHT, hash_count, |ui, range| {
                    ui.set_width(ui.available_width());
                    for row in range {
                        let Some(hash) = self.collections[index].hashes.get(row).cloned() else {
                            break;
                        };
                        let label = self
                            .collection_contents_cache
                            .get(&hash)
                            .map(|map| self.map_result_label(map));
                        ui.horizontal(|ui| {
                            ui.set_height(CONTENT_ROW_HEIGHT - 6.0);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(icon::CROSS)
                                                    .size(10.0)
                                                    .color(ui::TEXT_MUTED),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_text("Remove from this collection")
                                        .clicked()
                                    {
                                        remove = Some(hash.clone());
                                    }
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| match &label {
                                            Some(label) => {
                                                ui.add(
                                                    egui::Label::new(label.as_str()).truncate(true),
                                                );
                                            }
                                            None => {
                                                ui.label(ui::faint("Not installed"))
                                                    .on_hover_text(format!("Map hash {hash}"));
                                                ui.label(
                                                    ui::faint(format!(
                                                        "{}…",
                                                        &hash[..hash.len().min(10)]
                                                    ))
                                                    .monospace(),
                                                );
                                            }
                                        },
                                    );
                                },
                            );
                        });
                    }
                });
        });
        if let Some(hash) = remove {
            self.remove_from_collection(&name, &hash);
        }
    }

    /// Drops one map from a stored collection (collection.db is backed up by
    /// the checked writer first).
    fn remove_from_collection(&mut self, name: &str, hash: &str) {
        let Some(path) = self.collection_db_path() else {
            return;
        };
        let mut db = match collection::load_collection_db(&path) {
            Ok(db) => db,
            Err(err) => {
                self.set_collection_notice(
                    false,
                    format!("Remove failed: could not read collection.db ({err:#})"),
                );
                return;
            }
        };
        let fingerprint = collection_db_fingerprint(&path);
        let Some(entry) = db
            .collections
            .iter_mut()
            .find(|collection| collection.name == name)
        else {
            self.set_collection_notice(false, format!("Collection not found: {name}"));
            return;
        };
        entry.hashes.retain(|existing| existing != hash);
        match write_collection_db_checked(&path, &db, fingerprint) {
            Ok(true) => {
                self.load_collections();
                self.status = format!("Removed a map from “{name}”");
            }
            Ok(false) => self.set_collection_notice(false, COLLECTION_DB_CHANGED_NOTE.to_owned()),
            Err(err) => self.set_collection_notice(false, format!("Remove failed: {err:#}")),
        }
    }
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        format!("{}…", text.chars().take(max - 1).collect::<String>())
    } else {
        text.to_owned()
    }
}

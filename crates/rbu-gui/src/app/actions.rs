//! Row and tab actions: applying menu/toolbar commands to the model.
//!
//! Every entry point here is a state transition, not a paint call.

use super::*;

impl RbuApp {
    pub(super) fn apply_selected_popover_action(
        &mut self,
        action: Option<ui::selected_popover::SelectedPopoverAction>,
    ) {
        let Some(action) = action else {
            return;
        };
        match action {
            ui::selected_popover::SelectedPopoverAction::Focus(id) => {
                self.model.focus(&id);
                self.selected_popover.close();
            }
            ui::selected_popover::SelectedPopoverAction::Deselect(id) => {
                self.model.deselect(&id);
                if self.model.selected.is_empty() {
                    self.selected_popover.close();
                }
            }
            ui::selected_popover::SelectedPopoverAction::ClearAll => {
                self.model.clear_selection();
                self.selected_popover.close();
            }
            ui::selected_popover::SelectedPopoverAction::SetSelectedOnly(enabled) => {
                self.model.set_selected_only(enabled);
            }
        }
    }

    pub(super) fn apply_actions(&mut self, ctx: &egui::Context, actions: Vec<RowAction>) {
        for action in actions {
            match action {
                RowAction::ToggleSelection { id, extend } => {
                    if extend {
                        // A Shift+Click on the row is still a row click: it takes the
                        // keyboard back from the search field. Grouped tables extend
                        // across the flattened visible leaf rows only.
                        ctx.memory_mut(|memory| memory.stop_text_input());
                        let leaves = self.visible_leaf_indices();
                        self.model.extend_selection_in(&leaves, &id);
                    } else {
                        self.model.toggle_selection(&id);
                    }
                }
                RowAction::SelectAllFiltered => {
                    let leaves = self.visible_leaf_indices();
                    self.model.set_selection_in(&leaves, true);
                }
                RowAction::DeselectVisible => {
                    let leaves = self.visible_leaf_indices();
                    self.model.set_selection_in(&leaves, false);
                }
                RowAction::Focus(id) => {
                    // Clicking a row hands the keyboard back to the table, so the
                    // arrows work right after typing in the search field.
                    ctx.memory_mut(|memory| memory.stop_text_input());
                    self.model.focus(&id);
                }
                RowAction::ClearFocus => {
                    self.model.focused = None;
                }
                RowAction::OpenStartupEntry(entry_id) => {
                    self.open_startup_entry(&entry_id);
                }
                RowAction::SetTags { id, tags } => {
                    self.model.set_tags(&id, tags);
                    self.settings_dirty = true;
                }
                RowAction::Sort(key) => {
                    self.model.sort_by(key);
                    self.settings_dirty = true;
                }
                RowAction::VerifySignature(id) => {
                    if self.model.has_uninstaller(&id) && !self.model.is_verifying(&id) {
                        self.model.mark_verifying(&id);
                        let name = self
                            .model
                            .app(&id)
                            .map(|app| app.display_name.clone())
                            .unwrap_or_else(|| id.clone());
                        self.set_status(format!("Verifying the signature of {name}…"));
                        let _ = self
                            .command_tx
                            .send(GuiCommand::VerifySignature { app_id: id });
                    }
                }
                RowAction::CopyUninstallerDigest(id) => {
                    if self.model.has_uninstaller(&id) {
                        self.set_status("Computing the uninstaller SHA-256…");
                        let _ = self
                            .command_tx
                            .send(GuiCommand::CopyUninstallerDigest { app_id: id });
                    }
                }
                RowAction::SearchWeb(id) => {
                    if let Some(app) = self.model.app(&id) {
                        let query = crate::state::view_model::web_search_query(app);
                        let _ = self.command_tx.send(GuiCommand::SearchWeb {
                            query,
                            engine: self.search_engine,
                        });
                    }
                }
                RowAction::EditNote(id) => {
                    if let Some(app) = self.model.app(&id) {
                        let note = self.model.note_for(app).unwrap_or("").to_owned();
                        self.note_editor = Some(NoteEditor {
                            app_id: id,
                            app_name: app.display_name.clone(),
                            text: note,
                            tags: self.model.tags_for(app.id.as_str()),
                            focus_pending: true,
                        });
                    }
                }
                RowAction::Uninstall(id) => {
                    self.open_uninstall(Some(&id));
                }
                RowAction::UninstallQuietly(id) => {
                    self.open_uninstall_quietly(Some(&id));
                }
                RowAction::ForceUninstall(id) => {
                    self.open_force_uninstall(Some(&id));
                }
                RowAction::OpenInstallDir(id) => {
                    let _ = self
                        .command_tx
                        .send(GuiCommand::OpenInstallDir { app_id: id });
                }
                RowAction::OpenRegedit(id) => {
                    let _ = self.command_tx.send(GuiCommand::OpenRegedit { app_id: id });
                }
                RowAction::Copy { label, text } => {
                    ctx.copy_text(text);
                    self.set_status(format!("Copied {label} to clipboard"));
                }
                RowAction::HideApps(ids) => self.apply_hide(ids),
                RowAction::UnhideApps(ids) => self.apply_unhide(ids),
                RowAction::ToggleProtect(id) => self.apply_protect(&id),
                RowAction::ApplyQuietOverride { app_id, text } => {
                    self.apply_quiet_override(&app_id, &text)
                }
                RowAction::ClearQuietOverride(id) => {
                    self.clear_quiet_override(&id);
                }
                RowAction::RemoveDeadRegistry(id) => {
                    let ids: Vec<String> = if self.model.selected.contains(&id) {
                        self.model
                            .selected
                            .iter()
                            .filter(|selected| self.model.is_dead_registry(selected))
                            .cloned()
                            .collect()
                    } else {
                        vec![id]
                    };
                    self.open_dead_registry_for(ids);
                }
                RowAction::ExportSelected => self.open_export(),
                RowAction::SetColumnVisibility(visibility) => {
                    if self.column_visibility != visibility {
                        self.column_visibility = visibility;
                        self.settings_dirty = true;
                    }
                }
                RowAction::SetGroupBy(group_by) => {
                    if self.group_by != group_by {
                        self.group_by = group_by;
                        self.settings_dirty = true;
                    }
                }
                RowAction::ToggleGroupCollapsed(key) => {
                    if !self.collapsed_groups.remove(&key) {
                        self.collapsed_groups.insert(key);
                    }
                    self.settings_dirty = true;
                }
            }
        }
    }

    /// Visible app indices in flattened display order, skipping group headers
    /// and every app inside a collapsed group. Used by keyboard focus stepping
    /// and Shift+Click range selection.
    pub(super) fn visible_leaf_indices(&mut self) -> Vec<usize> {
        self.refresh_flat_rows();
        self.flat_rows
            .rows()
            .iter()
            .filter_map(|row| match row {
                crate::state::grouping::FlatRow::App(index) => Some(*index),
                crate::state::grouping::FlatRow::Group(_) => None,
            })
            .collect()
    }

    /// Opens the export dialog for the current selection.
    ///
    /// A no-op with an empty selection: every entry point that can call this
    /// disables itself, so reaching here means the selection just went away.
    pub(super) fn open_export(&mut self) {
        let ids: Vec<String> = self.model.selected.iter().cloned().collect();
        if ids.is_empty() {
            self.set_status("Select one or more apps to export");
            return;
        }
        self.export.begin(ids);
    }

    fn preset_app(app: &rbu_core::AppEntry) -> rbu_core::PresetApp {
        rbu_core::PresetApp {
            id: app.id.clone(),
            name: app.display_name.clone(),
            publisher: app.publisher.clone(),
            source: Some(crate::state::sort::source_label(app.source).to_owned()),
        }
    }

    /// Build the `.rbul` snapshot: selected apps win; otherwise save the app
    /// ids currently visible under the table filters.
    fn current_preset(&self) -> rbu_core::RbulPreset {
        let mut preset = rbu_core::RbulPreset {
            version: rbu_core::RBUL_VERSION,
            name: None,
            filters: rbu_core::PresetFilters::default(),
            apps: Vec::new(),
        };
        if !self.model.selected.is_empty() {
            preset.apps = self
                .model
                .selected
                .iter()
                .filter_map(|id| self.model.app(id))
                .map(Self::preset_app)
                .collect();
        } else {
            preset.filters.ids = self
                .model
                .filtered_indices
                .iter()
                .filter_map(|index| self.model.apps.get(*index))
                .map(|app| app.id.clone())
                .collect();
        }
        preset
    }

    pub(super) fn open_save_preset(&mut self) {
        let preset = self.current_preset();
        if self
            .command_tx
            .send(GuiCommand::SavePreset { preset })
            .is_err()
        {
            self.set_error("The engine worker is not running.");
            return;
        }
        self.preset_dialog_open = true;
        self.set_status("Choose where to save the .rbul preset…");
    }

    pub(super) fn open_load_preset(&mut self) {
        if self.command_tx.send(GuiCommand::LoadPreset).is_err() {
            self.set_error("The engine worker is not running.");
            return;
        }
        self.preset_dialog_open = true;
        self.set_status("Choose a .rbul preset or .bcul list to review…");
    }

    pub(super) fn apply_loaded_preset(&mut self, loaded: ui::presets_modal::LoadedPreset) {
        let ids: Vec<String> = loaded
            .resolution
            .selected
            .iter()
            .filter_map(|index| self.model.apps.get(*index))
            .map(|app| app.id.clone())
            .collect();
        if ids.is_empty() {
            self.set_status("Preset has no installed apps to select");
            return;
        }
        if self.tab != Tab::Applications {
            self.change_tab(Tab::Applications);
        }
        self.model.show_hidden = false;
        self.model.selected = ids.iter().cloned().collect();
        self.model.focused = ids.first().cloned();
        self.model.recompute();
        self.settings_dirty = true;
        if let Some(first) = ids.first() {
            self.scroll_to_focused = Some(ScrollRequest::centered(first.clone()));
        }
        self.set_status(format!(
            "Preset applied: {} matched app(s) selected",
            ids.len()
        ));
    }

    pub(super) fn apply_hide(&mut self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        self.model.hide_apps(&ids);
        self.settings_dirty = true;
        let count = ids.len();
        self.set_status(if count == 1 {
            "App hidden".to_owned()
        } else {
            format!("{count} apps hidden")
        });
    }

    pub(super) fn apply_unhide(&mut self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        self.model.unhide_apps(&ids);
        self.settings_dirty = true;
        let count = ids.len();
        self.set_status(if count == 1 {
            "App unhidden".to_owned()
        } else {
            format!("{count} apps unhidden")
        });
    }

    fn apply_protect(&mut self, id: &str) {
        let protected = self.model.toggle_protected(id);
        self.settings_dirty = true;
        let _ = self.command_tx.send(GuiCommand::SetProtectedIds {
            ids: self.model.protected_ids().iter().cloned().collect(),
        });
        self.set_status(if protected {
            "App protected from bulk uninstall"
        } else {
            "Protection removed"
        });
    }

    /// Validates with the same core routine the queue uses, so the preview and
    /// the executed command cannot disagree.
    fn apply_quiet_override(&mut self, app_id: &str, text: &str) {
        match rbu_core::quiet_override_tokens(text) {
            Ok(tokens) if tokens.is_empty() => self.clear_quiet_override(app_id),
            Ok(_) => {
                self.model.set_quiet_override(app_id, text.to_owned());
                self.settings_dirty = true;
                self.set_status("Custom quiet flags saved");
            }
            Err(error) => self.set_error(error),
        }
    }

    fn clear_quiet_override(&mut self, app_id: &str) {
        self.model.clear_quiet_override(app_id);
        if self.quiet_edit.app_id == app_id {
            self.quiet_edit.text.clear();
        }
        self.settings_dirty = true;
        self.set_status("Custom quiet flags cleared");
    }

    /// The Hidden tab and the Applications tab share one model; the view flag flips
    /// which side of `hidden` the table, selection, and treemap see.
    pub(super) fn sync_hidden_view(&mut self) {
        let show_hidden = self.tab == Tab::Hidden;
        if self.model.show_hidden != show_hidden {
            self.selected_popover.close();
            self.model.show_hidden = show_hidden;
            self.model.clear_selection();
            self.model.recompute();
        }
    }

    pub(super) fn open_dead_registry_for(&mut self, ids: Vec<String>) {
        let targets: Vec<DeadRegistryTarget> = ids
            .iter()
            .filter(|id| self.model.is_dead_registry(id))
            .filter_map(|id| self.model.app(id))
            .filter_map(|app| {
                DeadRegistryTarget::from_app(app, self.model.dead_registry_install_exists(&app.id))
            })
            .collect();
        self.dead_registry.begin(targets);
    }

    pub(super) fn open_uninstall(&mut self, app_id: Option<&str>) {
        self.open_uninstall_with_quiet_override(app_id, None);
    }

    /// Opens the wizard in Force mode for the selection (or one app). Eligible
    /// apps run; ineligible/protected apps are listed on Review as skipped.
    pub(super) fn open_force_uninstall(&mut self, app_id: Option<&str>) {
        if self.scanning || self.wizard.open {
            return;
        }
        if let Some(app_id) = app_id {
            if !self.model.selected.contains(app_id) {
                self.model.select_only(app_id);
            }
        }
        let (apps, protected_skipped) = self.model.uninstall_candidates();
        if apps.is_empty() {
            if !protected_skipped.is_empty() {
                let names = protected_skipped
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                self.set_error(format!(
                    "Protected apps cannot be force-uninstalled: {names}"
                ));
            } else {
                self.set_error("Select one or more apps for Force Uninstall");
            }
            return;
        }
        let mut eligible = Vec::new();
        let mut force_skipped = Vec::new();
        for app in apps {
            match rbu_core::force_eligibility(&app, false) {
                Ok(()) => eligible.push(app),
                Err(reason) => force_skipped.push(format!(
                    "{} ({})",
                    app.display_name,
                    crate::state::view_model::force_ineligibility_label(reason)
                )),
            }
        }
        if eligible.is_empty() {
            let mut reasons: Vec<String> = protected_skipped
                .iter()
                .map(|name| format!("{name} (protected)"))
                .collect();
            reasons.extend(force_skipped);
            self.set_error(format!(
                "Force Uninstall is unavailable for the selected app(s): {}",
                reasons.join(", ")
            ));
            return;
        }
        let mut options = self.wizard_options();
        options.mode = UninstallMode::Force;
        self.wizard.open_with_options(eligible, options);
        self.wizard.protected_skipped = protected_skipped;
        self.wizard.force_skipped = force_skipped;
        self.wizard.force_confirmed = false;
    }

    /// Opens the uninstall wizard with Quiet mode enabled for this run only;
    /// the saved preference is never mutated by this entry point.
    pub(super) fn open_uninstall_quietly(&mut self, app_id: Option<&str>) {
        self.open_uninstall_with_quiet_override(app_id, Some(true));
    }

    fn open_uninstall_with_quiet_override(
        &mut self,
        app_id: Option<&str>,
        quiet_override: Option<bool>,
    ) {
        if self.scanning || self.wizard.open {
            return;
        }
        if let Some(app_id) = app_id {
            if !self.model.selected.contains(app_id) {
                self.model.select_only(app_id);
            }
        }
        // Protection is enforced at the one place a queue is created, so no
        // caller (menu, Delete key, inspector, header) can bypass it.
        let (apps, skipped) = self.model.uninstall_candidates();
        if apps.is_empty() {
            if !skipped.is_empty() {
                let names = skipped
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                self.set_error(format!("Protected apps are not queued: {names}"));
            }
            return;
        }
        let mut options = self.wizard_options();
        if let Some(quiet) = quiet_override {
            options.quiet = quiet;
        }
        self.wizard.open_with_options(apps, options);
        self.wizard.protected_skipped = skipped;
    }

    pub(super) fn change_tab(&mut self, tab: Tab) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.settings_dirty = true;
        // Drop any Treemap/table hover hand-off from the previous view so the
        // first frame of the new tab cannot highlight a stale tile or row.
        self.hover_sync = HoverSync::default();
        self.selected_popover.close();
        self.sync_hidden_view();
        if tab == Tab::Startup && self.startup.listing.is_none() && !self.startup.loading {
            // Boot-column prefetch after AppsLoaded usually already loaded or
            // started loading the listing; only ask when it has not happened.
            self.request_startup_load();
        }
    }

    /// Opens `app_id` from the Startup tab: Applications, row revealed, Inspector
    /// open.
    ///
    /// A startup entry links to an app that the current search, a chip or the
    /// hidden flag may be hiding, so the model clears those itself. A missing app
    /// means the last scan no longer lists it, which is reported instead of
    /// switching to a table that cannot show it.
    pub(super) fn go_to_app(&mut self, app_id: &str) {
        if self.tab != Tab::Applications {
            self.change_tab(Tab::Applications);
        }
        let Some(reveal) = self.model.reveal(app_id) else {
            self.set_error("That application is no longer in the list. Rescan to refresh it.");
            return;
        };
        self.settings_dirty = true;
        let name = self
            .model
            .app(app_id)
            .map(|app| app.display_name.clone())
            .unwrap_or_else(|| app_id.to_owned());
        self.scroll_to_focused = Some(ScrollRequest::centered(app_id.to_owned()));
        if reveal.adjusted_filters {
            self.set_status(format!("Showing {name} · cleared filters to reveal it"));
        } else {
            self.set_status(format!("Showing {name}"));
        }
    }

    /// Opens `entry_id` from the Applications Boot pill or Inspector: Startup,
    /// conflicting filters relaxed, row focused, Inspector open.
    pub(super) fn open_startup_entry(&mut self, entry_id: &str) {
        if self.tab != Tab::Startup {
            self.change_tab(Tab::Startup);
        }
        let Some(reveal) = self.startup.reveal_entry(entry_id) else {
            self.set_error("That startup entry is no longer in the list. Reload Startup Manager.");
            return;
        };
        if reveal.adjusted_filters {
            self.set_status(format!(
                "Showing {} · cleared filters to reveal it",
                reveal.name
            ));
        } else {
            self.set_status(format!("Showing {}", reveal.name));
        }
    }

    /// Worker-reported drops and window targets become selection + focus only;
    /// RBU never auto-uninstalls from targeting or drag-and-drop.
    pub(super) fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<std::path::PathBuf> = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        if self
            .command_tx
            .send(GuiCommand::ResolveDroppedPaths { paths: dropped })
            .is_err()
        {
            self.set_error("The engine worker is not running.");
        } else {
            self.set_status("Finding the dropped .lnk or folder's app…");
        }
    }

    /// Capture the window under the OS cursor on the worker thread.
    pub(super) fn capture_window_target(&mut self) {
        self.target_drag_active = false;
        if self
            .command_tx
            .send(GuiCommand::ResolveWindowTarget)
            .is_err()
        {
            self.set_error("The engine worker is not running.");
        } else {
            self.set_status("Reading the window under the cursor…");
        }
    }

    /// Select/focus/reveal one or more matched apps, clear view filters that
    /// hide them, scroll to the first, and open the Inspector.
    pub(super) fn focus_matched_apps(&mut self, ids: &[String]) {
        let mut unique: Vec<String> = Vec::new();
        for id in ids {
            if self.model.app(id).is_some() && !unique.contains(id) {
                unique.push(id.clone());
            }
        }
        let Some(first) = unique.first().cloned() else {
            return;
        };
        if self.tab != Tab::Applications {
            self.change_tab(Tab::Applications);
        }
        if self.model.reveal(&first).is_none() {
            self.set_error("That application is no longer in the list. Rescan to refresh it.");
            return;
        }
        let hidden: Vec<String> = unique
            .iter()
            .filter(|id| self.model.is_hidden(id))
            .cloned()
            .collect();
        if !hidden.is_empty() {
            self.model.unhide_apps(&hidden);
        }
        self.model.show_hidden = false;
        self.model.selected = unique.iter().cloned().collect();
        self.model.focused = Some(first.clone());
        self.model.recompute();
        self.settings_dirty = true;
        self.scroll_to_focused = Some(ScrollRequest::centered(first.clone()));
        let count = unique.len();
        if count > 1 {
            self.set_status(format!("{count} matching apps"));
        } else {
            let name = self
                .model
                .app(&first)
                .map(|app| app.display_name.clone())
                .unwrap_or(first);
            self.set_status(format!("Showing {name}"));
        }
    }

    pub(super) fn restart_elevated(&mut self) {
        self.flush_persist(true);
        let state = RestartState {
            tab: self.tab,
            search: self.model.search.clone(),
            filters: self.model.filters.clone(),
            sort: self.model.sort.clone(),
            theme: self.theme,
            selected: self.model.selected.iter().cloned().collect(),
            focused: self.model.focused.clone(),
            wizard: self.wizard.open.then(|| WizardResume {
                app_ids: self.wizard.apps.iter().map(|app| app.id.clone()).collect(),
                step: self.wizard.step,
                options: self.wizard.options.clone(),
            }),
        };
        if self
            .command_tx
            .send(GuiCommand::RestartElevated { state })
            .is_err()
        {
            self.set_error("The engine worker is not running");
        }
    }
}

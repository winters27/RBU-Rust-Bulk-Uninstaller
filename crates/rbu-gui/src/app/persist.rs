//! Persistence: the debounced window write, history recording, and the
//! settings flush at the end of a frame.

use super::*;

impl RbuApp {
    pub(super) fn snapshot(&self) -> PersistedState {
        PersistedState {
            version: crate::state::settings::STATE_VERSION,
            theme: self.pending_theme.unwrap_or(self.theme),
            search_engine: self.search_engine,
            filters: self.model.filters.clone(),
            sort: self.model.sort.clone(),
            notes: self.model.notes.clone(),
            last_tab: self.tab,
            show_treemap: self.show_treemap,
            treemap_scale: self.treemap_scale,
            treemap_hide_games: self.treemap_hide_games,
            quiet: self.wizard_prefs.quiet,
            kill_locking: self.wizard_prefs.kill_locking,
            create_restore_point: self.wizard_prefs.restore_point,
            backup_registry: self.wizard_prefs.backup_registry,
            hidden_app_ids: self.model.hidden_ids().clone(),
            protected_ids: self.model.protected_ids().clone(),
            quiet_overrides: self.model.quiet_overrides.clone(),
            sidebar_width: self.sidebar_width,
            sidebar_collapsed: self.sidebar_collapsed,
            inspector_width: self.inspector_width,
            classic_bcu_row_tint: self.classic_bcu_row_tint,
            custom_portable_folders: self.custom_portable_folders.clone(),
            treemap_height: self.treemap_height,
            group_by: self.group_by,
            collapsed_groups: self.collapsed_groups.clone(),
            column_visibility: self.column_visibility,
            window: self.window,
            parallel_non_msi: self.parallel_non_msi,
            pre_uninstall_command: self.pre_uninstall_command.clone(),
            post_uninstall_command: self.post_uninstall_command.clone(),
            flash_taskbar: self.flash_taskbar,
            completion_chime: self.completion_chime,
            onboarding_completed: self.onboarding_completed,
            app_tags: self.model.app_tags_map().clone(),
        }
    }

    /// Tracks the live window rectangle so the next launch restores it. Minimized
    /// frames report ~-32000 on Windows, so they never reach the saved rect.
    pub(super) fn track_window(&mut self, ctx: &egui::Context) {
        // Windows can create the window on a display with a different DPI than the saved one.
        if ctx.cumulative_frame_nr() == 0 {
            if let Some(saved) = self.window {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
                    saved.launch_position(ctx.pixels_per_point()),
                ));
                if saved.maximized {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                }
                ctx.request_repaint();
                return;
            }
        }
        let (outer, inner, maximized, minimized) = ctx.input(|input| {
            let viewport = input.viewport();
            (
                viewport.outer_rect,
                viewport.inner_rect,
                viewport.maximized.unwrap_or(false),
                viewport.minimized.unwrap_or(false),
            )
        });
        if minimized {
            return;
        }
        let mut placement = self.window.unwrap_or_default();
        if !maximized {
            if let (Some(outer), Some(inner)) = (outer, inner) {
                placement.native_scale = ctx.native_pixels_per_point();
                placement.x = outer.min.x;
                placement.y = outer.min.y;
                placement.width = inner.width();
                placement.height = inner.height();
            }
        }
        placement.maximized = maximized;
        if Some(placement) != self.window {
            self.window = Some(placement);
            self.window_dirty_at = Some(Instant::now());
            // An idle window draws no further frames, so the debounced save needs a nudge.
            ctx.request_repaint_after(WINDOW_SAVE_DEBOUNCE);
        }
        if self
            .window_dirty_at
            .is_some_and(|at| at.elapsed() >= WINDOW_SAVE_DEBOUNCE)
        {
            self.window_dirty_at = None;
            self.settings_dirty = true;
        }
    }

    /// Append the finished wizard run to the history log, once.
    pub(super) fn record_wizard_history(&mut self) {
        let entries = self.wizard.take_history();
        if entries.is_empty() {
            return;
        }
        if let Some(history) = self.history.as_mut() {
            match history.record(entries) {
                Ok(()) => {
                    let _ = self.command_tx.send(GuiCommand::LoadHistory);
                }
                Err(error) => {
                    self.set_error(format!("Could not save uninstall history: {error}"));
                }
            }
        }
    }

    /// Dead registry keys remove no files, so their entries reclaim zero bytes.
    /// Each key is exported to a `.reg` file first, so the entry remembers that
    /// folder and the History modal can restore it.
    pub(super) fn record_dead_registry_history(
        &mut self,
        results: &[rbu_core::DeadRegistryRemovalResult],
    ) {
        let timestamp = now_seconds();
        let entries: Vec<UninstallHistoryEntry> = results
            .iter()
            .filter(|result| result.error.is_none())
            .map(|result| {
                let app = self.model.app(&result.app_id);
                UninstallHistoryEntry {
                    timestamp,
                    display_name: result.display_name.clone(),
                    publisher: app.and_then(|app| app.publisher.clone()),
                    version: app.and_then(|app| app.version.clone()),
                    source: app.map_or_else(
                        || source_label(rbu_core::AppSource::Registry).to_owned(),
                        |app| source_label(app.source).to_owned(),
                    ),
                    reclaimed_bytes: 0,
                    outcome: RemovalOutcome::DeadEntryRemoved,
                    backup_dir: result
                        .backup_path
                        .as_deref()
                        .and_then(|path| path.parent())
                        .map(std::path::Path::to_path_buf),
                }
            })
            .collect();
        if entries.is_empty() {
            return;
        }
        if let Some(history) = self.history.as_mut() {
            match history.record(entries) {
                Ok(()) => {
                    let _ = self.command_tx.send(GuiCommand::LoadHistory);
                }
                Err(error) => {
                    self.set_error(format!("Could not save uninstall history: {error}"));
                }
            }
        }
    }

    pub(super) fn flush_persist(&mut self, closing: bool) {
        if let Some(error) = self
            .persist
            .as_ref()
            .and_then(|persist| persist.poll_error())
        {
            self.set_error(format!("Could not save settings: {error}"));
        }
        let mut save_error = None;
        if self.settings_dirty {
            if let Some(persist) = &self.persist {
                let state = self.snapshot();
                if closing {
                    // A closing window gets no further frame, so the background
                    // writer may never run: write through synchronously.
                    save_error = persist.save_now(&state).err();
                } else {
                    persist.save(state);
                }
                self.settings_dirty = false;
            }
        }
        if let Some(error) = save_error {
            self.set_error(format!("Could not save settings: {error}"));
        }
        if let Some(status) = &self.status {
            if status.at.elapsed() > Duration::from_secs(12) {
                self.status = None;
            }
        }
    }
}

const WINDOW_SAVE_DEBOUNCE: Duration = Duration::from_millis(600);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::settings::load_state;
    use crate::state::wizard::WizardState;
    use rbu_core::{AppEntry, AppSource};

    /// The four rows the Settings menu and the wizard can flip, all away from
    /// their built-in defaults.
    fn toggled() -> WizardPreferences {
        WizardPreferences {
            quiet: false,
            kill_locking: true,
            restore_point: false,
            backup_registry: false,
        }
    }

    #[test]
    fn all_four_wizard_options_survive_a_save_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let toggled = toggled();

        // What the frame-end snapshot hands the writer after all four flips.
        let saved = PersistedState {
            quiet: toggled.quiet,
            kill_locking: toggled.kill_locking,
            create_restore_point: toggled.restore_point,
            backup_registry: toggled.backup_registry,
            ..PersistedState::default()
        };
        let service = PersistService::spawn(path.clone());
        service.save(saved.clone());
        // The window-closing path writes synchronously after the queued save.
        service.save_now(&saved).unwrap();

        // A fresh launch reads the file back...
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        let restored = WizardPreferences::from_persisted(&loaded.state);
        assert_eq!(restored, toggled);

        // ...and seeds the next wizard session with all four choices.
        let mut wizard = WizardState::default();
        wizard.open_with_options(
            vec![AppEntry::new("a", "a", AppSource::Registry)],
            restored.options(),
        );
        assert_eq!(wizard.options, toggled.options());
        assert!(!wizard.options.quiet);
        assert!(wizard.options.kill_locking);
        assert!(!wizard.options.restore_point);
        assert!(!wizard.options.backup_registry);
    }

    #[test]
    fn synchronous_flush_wins_over_queued_saves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let service = PersistService::spawn(path.clone());
        let stale = PersistedState::default();
        let newest = PersistedState {
            quiet: false,
            kill_locking: true,
            create_restore_point: false,
            backup_registry: false,
            ..PersistedState::default()
        };
        // An older async save is still queued when the window closes; the final
        // synchronous write must not be overwritten by it afterwards.
        service.save(stale);
        service.save_now(&newest).unwrap();
        assert_eq!(load_state(&path).state, newest);
    }
}

//! Workspace routing: the central panel, the app table, the Hidden header,
//! warnings, the footprint strip, and the inspector.

use super::*;

fn tag_empty_state(tag: crate::state::filters::AppTag) -> (String, &'static str) {
    (
        format!("No apps tagged as {} yet", tag.label()),
        "Right-click any app or open the Inspector to add Safe, Bloatware, or Caution tags.",
    )
}

impl RbuApp {
    pub(super) fn empty_state(ui: &mut egui::Ui, title: &str, body: &str, action: &str) -> bool {
        let tokens = *theme::tokens(ui);
        let mut clicked = false;
        egui::Frame::new()
            .fill(tokens.surface)
            .stroke(egui::Stroke::new(1.0, tokens.border))
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.set_min_height(140.0);
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    ui.label(theme::semibold(title, 14.0));
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new(body)
                            .size(12.0)
                            .color(tokens.text_muted),
                    );
                    ui.add_space(12.0);
                    clicked = ui::secondary_button(ui, action).clicked();
                });
            });
        clicked
    }

    pub(super) fn central(&mut self, ui: &mut egui::Ui) {
        if self.wizard.open
            && matches!(
                self.wizard.step,
                crate::state::wizard::WizardStep::Review
                    | crate::state::wizard::WizardStep::Options
            )
        {
            for app in &mut self.wizard.apps {
                if let Some(current) = self.model.app(&app.id) {
                    app.disk_usage = current.disk_usage;
                }
            }
        }
        if self.wizard.open {
            let output = ui::wizard_ui::show_with_icons(
                ui,
                &mut self.wizard,
                &self.command_tx,
                self.elevated,
                self.model.dead_registry_ids(),
                Some((&mut self.icons, &self.icon_service.requests)),
            );
            if output.restart {
                self.restart_elevated();
            }
            if !output.remove_dead.is_empty() {
                self.open_dead_registry_for(output.remove_dead);
            }
            if let Some(options) = output.saved_options {
                // The wizard already owns these per-run values; mirror them into
                // the saved defaults and let the frame-end flush write them.
                self.wizard_prefs = WizardPreferences::from_options(options);
                self.settings_dirty = true;
            }
            return;
        }

        match self.tab {
            Tab::Applications => self.app_table(ui),
            Tab::Hidden => {
                self.hidden_header(ui);
                self.app_table(ui);
            }
            Tab::Startup => {
                let mut actions = Vec::new();
                let mut context = ui::startup::StartupContext {
                    elevated: self.elevated,
                    model: &self.model,
                    icons: &mut self.icons,
                    requests: &self.icon_service.requests,
                    commands: &self.command_tx,
                    sidebar_collapsed: self.sidebar_collapsed,
                };
                let ctx = ui.ctx().clone();
                ui::startup::show(ui, &mut self.startup, &mut context, &mut actions);
                self.apply_startup_actions(&ctx, actions);
            }
        }
    }

    /// Folds the Startup view's requests back into app state.
    ///
    /// Both the table and the docked Inspector hand their actions here, so the
    /// clipboard, status bar, worker and navigation plumbing lives in one place.
    pub(super) fn apply_startup_actions(
        &mut self,
        ctx: &egui::Context,
        actions: Vec<ui::startup::StartupAction>,
    ) {
        for action in actions {
            match action {
                ui::startup::StartupAction::Copy { label, text } => {
                    ctx.copy_text(text);
                    self.set_status(format!("Copied {label} to clipboard"));
                }
                ui::startup::StartupAction::OpenLocation { command } => {
                    let _ = self
                        .command_tx
                        .send(GuiCommand::OpenStartupLocation { command });
                }
                ui::startup::StartupAction::GoToApp { app_id } => self.go_to_app(&app_id),
                ui::startup::StartupAction::UninstallApp { app_id } => {
                    if self.scanning || self.startup.busy || self.startup.loading {
                        self.set_status("Wait for the scan to finish before uninstalling");
                    } else if !self.wizard.open && !self.model.is_protected(&app_id) {
                        if let Some(app) = self.model.app(&app_id) {
                            // Preserve the independent Applications selection on cancel.
                            self.wizard
                                .open_with_options(vec![app.clone()], self.wizard_options());
                        }
                    }
                }
                ui::startup::StartupAction::Status(text) => self.set_status(text),
                ui::startup::StartupAction::RestartAsAdmin => self.restart_elevated(),
                ui::startup::StartupAction::ToggleSidebar => {
                    self.sidebar_collapsed = !self.sidebar_collapsed;
                    self.settings_dirty = true;
                }
            }
        }
    }

    /// Search bar, warnings, empty states, and the virtualized table shared by the
    /// Applications and Hidden views.
    pub(super) fn app_table(&mut self, ui: &mut egui::Ui) {
        let tokens = *theme::tokens(ui);
        let selected = self.model.selected_count();
        let force_eligible = self
            .model
            .selected
            .iter()
            .filter_map(|id| self.model.app(id))
            .filter(|app| {
                rbu_core::force_eligibility(app, self.model.is_protected(&app.id)).is_ok()
            })
            .count();
        let hidden_empty = self.tab == Tab::Hidden && self.model.hidden_count() == 0;
        if !hidden_empty {
            // Own id scope: the action bar keeps the same widget ids whatever
            // the footprint panel above it is doing (its visibility depends on
            // the filters).
            let toolbar = ui
                .push_id("applications-toolbar", |ui| {
                    ui::toolbar::show(
                        ui,
                        ui::toolbar::CommandBar {
                            scanning: self.scanning,
                            selected,
                            selected_size_bytes: self.model.selected_size_bytes(),
                            actions: self.tab == Tab::Applications,
                            sidebar_collapsed: self.sidebar_collapsed,
                            force_eligible,
                            target_armed: self.target_drag_active,
                            selected_popover_open: self.selected_popover.is_open(),
                        },
                    )
                })
                .inner;
            if toolbar.toggle_sidebar {
                self.sidebar_collapsed = !self.sidebar_collapsed;
                self.settings_dirty = true;
            }
            if toolbar.toggle_selected_popover {
                if let Some(anchor) = toolbar.selected_popover_rect {
                    self.selected_popover.toggle(anchor);
                }
            }
            if toolbar.rescan {
                self.request_rescan();
            }
            if toolbar.uninstall {
                self.open_uninstall(None);
            }
            if toolbar.uninstall_quietly {
                self.open_uninstall_quietly(None);
            }
            if toolbar.force_uninstall {
                self.open_force_uninstall(None);
            }
            if toolbar.target_window {
                if self.target_drag_active {
                    self.target_drag_active = false;
                    self.set_status("Target Window cancelled");
                } else {
                    self.target_drag_active = true;
                    self.set_status(
                        "Target Window armed — move over a window and press Space, or drag and release",
                    );
                }
            }
            if toolbar.target_drag_started {
                self.target_drag_active = true;
            }
            if toolbar.target_release && self.target_drag_active {
                self.capture_window_target();
            }
            if toolbar.export {
                self.open_export();
            }
        }
        ui.add_space(6.0);
        if self.tab == Tab::Applications {
            self.show_warnings(ui);
        }
        let chips = self.model.filters.active_chips();
        if !chips.is_empty() {
            let labels: Vec<String> = chips.iter().map(|chip| chip.label()).collect();
            let bar = ui::active_filter_bar(ui, &labels);
            let mut changed = false;
            if let Some(index) = bar.dismissed {
                if let Some(chip) = chips.get(index) {
                    self.model.filters.clear_chip(*chip);
                    changed = true;
                }
            }
            if bar.clear_all {
                self.model.filters = Default::default();
                changed = true;
            }
            if changed {
                self.model.recompute();
                self.settings_dirty = true;
            }
            ui.add_space(6.0);
        }

        if !self.engine_ready && self.model.apps.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.spinner();
                ui.label(
                    egui::RichText::new("Starting engine…")
                        .size(12.0)
                        .color(tokens.text_muted),
                );
            });
            return;
        }
        if self.model.apps.is_empty() {
            if self.scanning {
                // An empty list that is being rescanned must still say so: a blank
                // workspace reads as a failed scan.
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    ui.spinner();
                    ui.label(
                        egui::RichText::new("Scanning installed applications…")
                            .size(12.0)
                            .color(tokens.text_muted),
                    );
                });
                return;
            }
            if Self::empty_state(
                ui,
                "No applications found",
                "The scan did not return any installed applications.",
                "Rescan",
            ) {
                self.request_rescan();
            }
            return;
        }
        if self.tab == Tab::Hidden && self.model.hidden_count() == 0 {
            if Self::empty_state(
                ui,
                "No hidden apps",
                "Right-click any application or use the Inspector to hide it from the main list.",
                "Back to Applications",
            ) {
                self.change_tab(Tab::Applications);
            }
            return;
        }
        if self.model.visible_count() == 0 {
            if let Some(tag) = self.model.filters.tag_filter {
                if self.model.tag_count(tag) == 0 {
                    let (title, body) = tag_empty_state(tag);
                    if Self::empty_state(ui, &title, body, "Reset filters") {
                        self.model.filters = Default::default();
                        self.model.set_search(String::new());
                        self.settings_dirty = true;
                    }
                    return;
                }
            }
            if Self::empty_state(
                ui,
                "No apps match these filters",
                "Adjust the filters or clear the search to see more apps.",
                "Reset filters",
            ) {
                self.model.filters = Default::default();
                self.model.set_search(String::new());
                self.settings_dirty = true;
            }
            return;
        }

        let mut actions = Vec::new();
        // Thin enrichment indicator: reserves a 2px slot so the table below does
        // not shift when background signature/size results start or finish.
        let (bar_rect, bar_response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 2.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(bar_rect, 1.0, tokens.surface_subtle);
        if self.enrichment_active && !self.scanning && bar_rect.width() > 1.0 {
            ui.painter().rect_filled(bar_rect, 1.0, tokens.accent);
        }
        let _ =
            bar_response.on_hover_text("Checking signatures and folder sizes in the background");
        if self.windows_features_loading || self.windows_updates_loading {
            let label = match (self.windows_features_loading, self.windows_updates_loading) {
                (true, true) => "Loading Windows features and updates…",
                (true, false) => "Loading Windows features…",
                (false, true) => "Loading Windows updates…",
                (false, false) => "",
            };
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(10.0));
                ui.label(
                    egui::RichText::new(label)
                        .size(11.0)
                        .color(tokens.text_muted),
                );
            });
        }
        ui.add_space(4.0);
        let inspector_open = self.tab != Tab::Startup
            && (self.model.focused_app().is_some() || self.inspector_last_app.is_some());
        self.refresh_flat_rows();
        self.storage_table_rect = Some(ui.available_rect_before_wrap());
        ui::table::show(
            ui,
            &self.model,
            &mut self.icons,
            &self.icon_service.requests,
            self.scroll_to_focused.as_ref(),
            self.apps_loaded && !self.scanning,
            ui::table::TableOptions {
                group_by: self.group_by,
                collapsed_groups: &self.collapsed_groups,
                column_visibility: self.column_visibility,
                inspector_open,
                hover_sync: &mut self.hover_sync,
                classic_row_tint: self.classic_bcu_row_tint,
                flat_rows: Some(self.flat_rows.rows()),
            },
            &mut actions,
        );
        let ctx = ui.ctx().clone();
        self.scroll_to_focused = None;
        self.apply_actions(&ctx, actions);
    }

    /// Header and bulk actions for the Hidden tab.
    pub(super) fn hidden_header(&mut self, ui: &mut egui::Ui) {
        let tokens = *theme::tokens(ui);
        let hidden_count = self.model.hidden_count();
        // Empty Hidden owns no header actions; the empty-state card already
        // explains how to hide an app, so never paint disabled Unhide buttons.
        if hidden_count == 0 {
            return;
        }
        let all_hidden: Vec<String> = self
            .model
            .apps
            .iter()
            .filter(|app| self.model.is_hidden(&app.id))
            .map(|app| app.id.clone())
            .collect();
        ui.horizontal(|ui| {
            ui.label(theme::semibold("Hidden apps", 13.0));
            ui.label(
                egui::RichText::new(if hidden_count == 1 {
                    "1 app".to_owned()
                } else {
                    format!("{hidden_count} apps")
                })
                .size(11.0)
                .color(tokens.text_faint),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let selected = self.model.selected_count();
                let label = if selected > 1 {
                    format!("Unhide selected ({selected})")
                } else {
                    "Unhide selected".to_owned()
                };
                let unhide_selected = ui
                    .add_enabled_ui(selected > 0, |ui| ui::secondary_button(ui, label))
                    .inner;
                if unhide_selected
                    .on_hover_text("Return the selected apps to Applications")
                    .clicked()
                {
                    let ids: Vec<String> = self.model.selected.iter().cloned().collect();
                    self.apply_unhide(ids);
                }
                let unhide_all = ui
                    .add_enabled_ui(!all_hidden.is_empty(), |ui| {
                        ui::ghost_button(ui, "Unhide all")
                    })
                    .inner;
                if unhide_all
                    .on_hover_text("Return every hidden app to Applications")
                    .clicked()
                {
                    self.apply_unhide(all_hidden);
                }
            });
        });
        ui.add_space(6.0);
    }

    pub(super) fn show_warnings(&self, ui: &mut egui::Ui) {
        let mut warnings: Vec<String> = self.warnings.clone();
        warnings.extend(
            self.provider_failures
                .iter()
                .map(|failure| format!("{}: {}", failure.provider, failure.message)),
        );
        if warnings.is_empty() {
            return;
        }
        let tokens = *theme::tokens(ui);
        egui::Frame::new()
            .fill(tokens.warning_soft)
            .stroke(egui::Stroke::new(1.0, tokens.warning_border))
            .corner_radius(4)
            .inner_margin(egui::Margin::symmetric(10, 5))
            .show(ui, |ui| {
                egui::CollapsingHeader::new(
                    egui::RichText::new(format!("Warnings ({})", warnings.len()))
                        .size(12.0)
                        .color(tokens.warning),
                )
                .default_open(false)
                .show(ui, |ui| {
                    for warning in warnings {
                        ui.label(egui::RichText::new(warning).size(12.0).color(tokens.text));
                    }
                });
            });
        ui.add_space(8.0);
    }

    /// Collapsible left sidebar for the Applications and non-empty Hidden views.
    /// At narrow widths the Inspector keeps the table floor by forcing the
    /// sidebar closed for layout only; the persisted collapse preference is not
    /// overwritten by that automatic collapse.
    pub(super) fn sidebar(&mut self, root: &mut egui::Ui) {
        const TABLE_FLOOR_AND_GUTTERS: f32 = 480.0 + 24.0 + 24.0;
        let inspector_active = matches!(self.tab, Tab::Applications | Tab::Hidden)
            && (self.model.focused_app().is_some() || self.inspector_last_app.is_some());
        let viewport_width = root.ctx().content_rect().width();
        let force_collapsed = inspector_active
            && viewport_width
                < crate::state::settings::SIDEBAR_WIDTH_DEFAULT
                    + crate::state::settings::INSPECTOR_WIDTH_MIN
                    + TABLE_FLOOR_AND_GUTTERS;
        let output = ui::sidebar::show_panel(
            root,
            &mut self.model,
            self.search_id,
            &mut self.focus_search,
            &mut self.sidebar_width,
            &mut self.sidebar_collapsed,
            force_collapsed,
            &mut self.group_by,
        );
        if output.filters_changed || output.layout_changed || output.group_by_changed {
            self.settings_dirty = true;
        }
        if output.filters_changed {
            self.sync_windows_component_filters();
        }
    }

    /// Collapsible left sidebar for the Startup tab, sharing the Applications
    /// shell width, animation, persistence, and narrow-view inspector rule.
    pub(super) fn startup_sidebar(&mut self, root: &mut egui::Ui) {
        const TABLE_FLOOR_AND_GUTTERS: f32 = 480.0 + 24.0 + 24.0;
        let inspector_active = self.startup.focused_entry().is_some();
        let viewport_width = root.ctx().content_rect().width();
        let force_collapsed = inspector_active
            && viewport_width
                < crate::state::settings::SIDEBAR_WIDTH_DEFAULT
                    + crate::state::settings::INSPECTOR_WIDTH_MIN
                    + TABLE_FLOOR_AND_GUTTERS;
        if ui::startup::sidebar::show_panel(
            root,
            &mut self.startup,
            &mut self.sidebar_width,
            &mut self.sidebar_collapsed,
            force_collapsed,
        ) {
            self.settings_dirty = true;
        }
    }

    pub(super) fn footprint(&mut self, root: &mut egui::Ui) {
        let tokens = *theme::tokens(root);
        let ctx = root.ctx().clone();
        let frame = egui::Frame::new()
            .fill(tokens.canvas)
            .inner_margin(egui::Margin {
                left: 12,
                right: 12,
                top: 0,
                bottom: 4,
            });
        let expanded = self.show_treemap;
        let min_height = ui::treemap::TREEMAP_MIN_HEIGHT;
        let max_height = ui::treemap::TREEMAP_MAX_HEIGHT;
        let header_height = ui::treemap::TREEMAP_HEADER_HEIGHT;
        let target_height = if expanded {
            self.treemap_height.clamp(min_height, max_height)
        } else {
            header_height
        };
        let animation_id = egui::Id::new(ui::treemap::HEIGHT_ANIM_ID);
        let resize_id = egui::Id::new("disk-footprint").with("__resize");
        let resizing = ctx
            .read_response(resize_id)
            .is_some_and(|response| response.dragged() || response.drag_stopped());
        let animation_time = ctx.global_style().animation_time;
        // Mirror the sidebar/inspector splitter guardrail: a live drag bypasses
        // the height animation so the release frame never springs back.
        let animated_height = if resizing {
            ctx.animate_value_with_time(animation_id, target_height, 0.0)
        } else if animation_time <= 0.0 {
            // egui returns the pre-toggle value on the frame a zero-duration
            // animation is toggled; a second same-frame call snaps it now so
            // reduced-motion preferences never wait an extra frame.
            let _ = ctx.animate_value_with_time(animation_id, target_height, 0.0);
            ctx.animate_value_with_time(animation_id, target_height, 0.0)
        } else {
            ctx.animate_value_with_time(animation_id, target_height, 0.16)
        };
        let settled = (animated_height - target_height).abs() <= 0.5;
        let animating = !settled;
        // A resizable egui Panel restores its size from PanelState rather than
        // `default_size`. After a collapsed->expanded snap (or first launch)
        // that stored state can still be the header/zero height, which would
        // clamp the restored Treemap to its 96px minimum. Render one exact
        // layout frame to refresh PanelState before re-enabling the handle.
        let syncing_panel_state = expanded
            && !animating
            && !resizing
            && (self.treemap_panel_height - target_height).abs() > 0.5;
        let panel = egui::Panel::bottom("disk-footprint")
            .frame(frame)
            .show_separator_line(false);
        let panel = if animating || syncing_panel_state {
            panel
                .resizable(false)
                .min_size(0.0)
                .exact_size(animated_height.max(0.0))
        } else if expanded {
            panel
                .resizable(true)
                .min_size(min_height)
                .max_size(max_height)
                .default_size(target_height)
        } else {
            panel
                .resizable(false)
                .min_size(header_height)
                .max_size(header_height)
                .default_size(header_height)
        };
        let mut output = ui::treemap::TreemapOutput::default();
        let response = panel.show(root, |ui| {
            // egui's resizable panels size to their content: fill the available
            // height so the panel honours the exact height persisted/dragged
            // instead of shrinking to the Treemap card's natural height.
            ui.set_min_height(ui.available_height());
            // Own id scope so the panel content never shares ids with the toolbar.
            ui.push_id("disk-footprint-content", |ui| {
                output = ui::treemap::show(
                    ui,
                    &self.model,
                    &mut self.treemap,
                    self.show_treemap,
                    self.treemap_scale,
                    self.treemap_hide_games,
                    animated_height,
                    &mut self.hover_sync,
                    Some((&mut self.icons, &self.icon_service.requests)),
                );
            });
        });
        self.storage_map_rect = Some(response.response.rect);
        let panel_height = response.response.rect.height();
        if panel_height.is_finite() && panel_height > 0.0 {
            self.treemap_panel_height = panel_height;
        }
        if expanded && settled && resizing && panel_height.is_finite() && panel_height > 0.0 {
            let next = panel_height.clamp(min_height, max_height);
            if (next - self.treemap_height).abs() > 0.5 {
                self.treemap_height = next;
                self.settings_dirty = true;
            }
            // Keep the animation value on the live splitter height so the
            // release frame starts from where the drag actually ended.
            ctx.animate_value_with_time(animation_id, next, 0.0);
        }
        if animating || syncing_panel_state {
            ctx.request_repaint();
        }
        if output.toggled {
            self.show_treemap = !self.show_treemap;
            self.settings_dirty = true;
        }
        if let Some(scale) = output.set_scale {
            if self.treemap_scale != scale {
                self.treemap_scale = scale;
                self.settings_dirty = true;
            }
        }
        if output.toggle_games {
            self.treemap_hide_games = !self.treemap_hide_games;
            self.settings_dirty = true;
        }
        match output.action {
            Some(ui::treemap::TreemapAction::Focus(id)) => {
                self.model.focus(&id);
                self.scroll_to_focused = Some(ScrollRequest::centered(id));
            }
            Some(ui::treemap::TreemapAction::Toggle(id)) => self.model.toggle_selection(&id),
            None => {}
        }
    }
    pub(super) fn inspector_panel(&mut self, root: &mut egui::Ui) {
        let ctx = root.ctx().clone();
        if let Some(app) = self.model.focused_app() {
            if self.inspector_last_app.as_deref() != Some(app.id.as_str()) {
                self.inspector_last_app = Some(app.id.clone());
            }
        }
        let open = self.model.focused_app().is_some();
        let reveal = ui::inspector::reveal_progress(&ctx, open).clamp(0.0, 1.0);
        if !open && reveal <= 0.001 {
            self.inspector_last_app = None;
            return;
        }
        let Some(app_id) = self.inspector_last_app.as_deref() else {
            return;
        };
        let Some(app) = self.model.app(app_id) else {
            self.inspector_last_app = None;
            return;
        };
        // Re-seed the flags editor whenever focus moves; a stale draft must not
        // follow the selection into another app.
        self.quiet_edit.seed(app, &self.model);
        // Use the viewport, not the width left over after the sidebar: the
        // sidebar force-collapses during this same transition on narrow
        // windows, and a moving range would retarget the reveal mid-animation.
        let range = ui::inspector::width_range(ctx.content_rect().width());
        let min = *range.start();
        let max = *range.end();
        let target = self.inspector_width.clamp(min, max);
        let eased = 1.0 - (1.0 - reveal).powi(3);
        let animated_width = target * eased;
        let animating = reveal < 0.99;
        if animated_width <= 0.5 {
            ctx.request_repaint();
            return;
        }
        let tokens = *theme::tokens(root);
        let frame = egui::Frame::new()
            .fill(tokens.canvas)
            .inner_margin(egui::Margin {
                left: 0,
                right: 12,
                top: 8,
                bottom: 8,
            });
        let mut actions = Vec::new();
        let panel = egui::Panel::right("inspector-panel");
        // egui 0.35 Panel clamps to min_size even when not resizable: during the
        // reveal/slide we must keep min_size at 0 and pin exact_size, then
        // restore the normal resizable bounds once the animation settles.
        let panel = if animating {
            panel
                .resizable(false)
                .min_size(0.0)
                .exact_size(animated_width)
        } else {
            panel
                .resizable(true)
                .min_size(min)
                .max_size(max)
                .default_size(target)
        };
        let resize_id = egui::Id::new("inspector-panel").with("__resize");
        let resizing = ctx
            .read_response(resize_id)
            .is_some_and(|response| response.dragged() || response.drag_stopped());
        let response = panel
            .frame(frame)
            .show_separator_line(false)
            .show(root, |ui| {
                let mut context = ui::inspector::InspectorContext {
                    quiet_edit: &mut self.quiet_edit,
                    icons: &mut self.icons,
                    requests: &self.icon_service.requests,
                    can_remove: self.apps_loaded && !self.scanning,
                };
                ui::inspector::show(ui, app, &self.model, &mut context, &mut actions);
            });
        if !animating && open && resizing {
            let actual = response.response.rect.width();
            if actual.is_finite() {
                let next = actual.clamp(min, max);
                if (next - self.inspector_width).abs() > 0.5 {
                    self.inspector_width = next;
                    self.settings_dirty = true;
                }
            }
        }
        if animating {
            ctx.request_repaint();
        }
        if !open && reveal <= 0.001 {
            self.inspector_last_app = None;
        }
        self.apply_actions(&ctx, actions);
    }

    /// The docked right Startup Inspector, sharing the Applications panel's
    /// geometry and card.
    ///
    /// The focused row is the open state: a row click or a keyboard step opens
    /// it, the `×` closes it, and a rescan that drops the entry collapses it.
    pub(super) fn startup_inspector_panel(&mut self, root: &mut egui::Ui) {
        let ctx = root.ctx().clone();
        let Some(entry) = self.startup.focused_entry().cloned() else {
            return;
        };
        let owner = self
            .model
            .startup_links()
            .owner_for_entry(&entry.id)
            .map(|(app_id, name)| (app_id.to_owned(), name.to_owned()));
        let range = ui::inspector::width_range(ctx.content_rect().width());
        let min = *range.start();
        let max = *range.end();
        let target = self.inspector_width.clamp(min, max);
        let tokens = *theme::tokens(root);
        let frame = egui::Frame::new()
            .fill(tokens.canvas)
            .inner_margin(egui::Margin {
                left: 0,
                right: 12,
                top: 8,
                bottom: 8,
            });
        let mut actions = Vec::new();
        let resize_id = egui::Id::new("startup-inspector-panel").with("__resize");
        let resizing = ctx
            .read_response(resize_id)
            .is_some_and(|response| response.dragged() || response.drag_stopped());
        let response = egui::Panel::right("startup-inspector-panel")
            .resizable(true)
            .min_size(min)
            .max_size(max)
            .default_size(target)
            .frame(frame)
            .show_separator_line(false)
            .show(root, |ui| {
                let mut context = ui::startup::StartupContext {
                    elevated: self.elevated,
                    model: &self.model,
                    icons: &mut self.icons,
                    requests: &self.icon_service.requests,
                    commands: &self.command_tx,
                    sidebar_collapsed: self.sidebar_collapsed,
                };
                ui::startup::inspector::show(
                    ui,
                    &entry,
                    owner
                        .as_ref()
                        .map(|(app_id, name)| (app_id.as_str(), name.as_str())),
                    &mut self.startup,
                    &mut context,
                    &mut actions,
                );
            });
        let actual = response.response.rect.width();
        if resizing && actual.is_finite() {
            let next = actual.clamp(min, max);
            if (next - self.inspector_width).abs() > 0.5 {
                self.inspector_width = next;
                self.settings_dirty = true;
            }
        }
        self.apply_startup_actions(&ctx, actions);
    }
}

#[cfg(test)]
mod tests {
    use super::tag_empty_state;
    use crate::state::filters::AppTag;
    use crate::state::settings::ThemeSetting;
    use crate::test_support::{paint, texts};

    #[test]
    fn zero_catalog_tag_empty_state_is_contextual_in_both_themes() {
        let (title, body) = tag_empty_state(AppTag::Safe);
        assert_eq!(title, "No apps tagged as Safe yet");
        assert!(body.contains("Right-click any app"));
        assert!(body.contains("Inspector"));
        for theme in [ThemeSetting::Light, ThemeSetting::Dark] {
            let shapes = paint(700.0, 400.0, theme, |ui| {
                let _ = super::RbuApp::empty_state(ui, &title, body, "Reset filters");
            });
            let painted = texts(&shapes);
            for expected in [title.as_str(), body, "Reset filters"] {
                assert!(
                    painted.iter().any(|(text, _)| text == expected),
                    "{theme:?}: missing {expected:?}"
                );
            }
        }
    }
}

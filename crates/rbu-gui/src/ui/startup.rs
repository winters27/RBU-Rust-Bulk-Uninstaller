use std::collections::BTreeSet;
use std::sync::mpsc::Sender;

// Imports are the shared prelude for `chrome`, `table`, and `confirm`: each
// panel module starts with `use super::*;` so the three see one vocabulary.
use egui::{
    Align, Context, CornerRadius, Key, Layout, Margin, Modifiers, Rect, RichText, Sense, Ui, Vec2,
};
use egui_extras::{Column, TableBuilder};
use rbu_core::{StartupEntry, StartupListing, StartupScope, StartupSource};

use crate::state::startup::{
    matches_search_query, plan_bulk, retain_present_delete_targets, scope_label, source_label,
    startup_warning_ids, BulkAction, BulkPlan, StartupFilters, StartupSelection, StartupSort,
    StartupSortColumn, StartupView,
};
use crate::state::view_model::AppListModel;
use crate::theme;
use crate::ui::{
    danger_button, fluent_checkbox, ghost_button, notice, secondary_button, sort_chevron,
    startup_icon, Tone,
};
use crate::worker::icons::{IconCache, IconRequest};
use crate::worker::GuiCommand;

/// Row cell height. `egui_extras` adds `item_spacing.y`, which the table scope
/// zeroes, so this is the exact 34px pitch the Applications table uses.
mod chrome;
mod confirm;
pub(crate) mod inspector;
pub(crate) mod sidebar;
mod table;

pub use confirm::show_delete_confirm;

const ROW_HEIGHT: f32 = 34.0;
const HEADER_HEIGHT: f32 = 32.0;
/// Multi-select column: the 16px box centered in its own 42px gutter, matching
/// the Applications table's Col 0.
const SELECT_WIDTH: f32 = 42.0;
/// Icon column, matching the Applications table's Col 1.
const ICON_WIDTH: f32 = 26.0;
const ICON_SIZE: f32 = 20.0;
const COLUMN_GAP: f32 = 8.0;
const NAME_MIN: f32 = 132.0;
/// Name is bounded so Command absorbs the window's extra width instead of
/// leaving a wide empty gulf after short app names.
const NAME_MAX: f32 = 260.0;
const COMMAND_MIN: f32 = 132.0;
/// Owning application, shown when a startup command resolves into an install.
const APP_MIN: f32 = 72.0;
const APP_MAX: f32 = 220.0;
const SOURCE_MIN: f32 = 64.0;
const SOURCE_MAX: f32 = 180.0;
const SCOPE_MIN: f32 = 64.0;
const SCOPE_MAX: f32 = 160.0;
const STATUS_MIN: f32 = 82.0;
const STATUS_MAX: f32 = 140.0;
/// Narrowest table this layout needs with every column shown, inter-column gaps
/// included. Fits the 936px central panel at the 960px minimum window.
pub const MIN_TABLE_WIDTH: f32 = SELECT_WIDTH
    + ICON_WIDTH
    + NAME_MIN
    + COMMAND_MIN
    + APP_MIN
    + SOURCE_MIN
    + SCOPE_MIN
    + STATUS_MIN
    + 7.0 * COLUMN_GAP;

/// Why a machine-wide entry cannot be changed while RBU runs unelevated.
pub const MACHINE_ELEVATION_REASON: &str =
    "Restart RBU as administrator to change machine-wide entries";

/// Actions the Startup view hands back to `App` so this module stays free of
/// clipboard, status-bar and worker plumbing.
#[derive(Debug)]
pub enum StartupAction {
    Copy {
        label: String,
        text: String,
    },
    OpenLocation {
        command: String,
    },
    /// Switch to Applications, reveal the app and open it in the Inspector.
    GoToApp {
        app_id: String,
    },
    UninstallApp {
        app_id: String,
    },
    /// Put a bulk-action summary in the status bar.
    Status(String),
    /// Relaunch RBU elevated so machine-wide entries become reachable.
    RestartAsAdmin,
    /// Flip the persisted sidebar collapse state from the action toolbar.
    ToggleSidebar,
}

/// Result of revealing one Startup entry: its display name and whether the
/// current search or chips had to be relaxed to bring it back on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupReveal {
    pub name: String,
    pub adjusted_filters: bool,
}

/// The non-state inputs the view needs, bundled so the signature stays readable.
pub struct StartupContext<'a> {
    /// RBU runs elevated, so machine-wide entries are editable.
    pub elevated: bool,
    /// Installed applications: ownership links, icons, and the Inspector.
    pub model: &'a AppListModel,
    pub icons: &'a mut IconCache,
    pub requests: &'a Sender<IconRequest>,
    pub commands: &'a Sender<GuiCommand>,
    pub sidebar_collapsed: bool,
}

/// Row-level requests collected during a paint, applied once the table is done.
#[derive(Default)]
struct RowOutcome {
    focus: Option<String>,
    toggle: Option<(String, bool)>,
    /// Selection checkbox click. `extend` is the `Shift` state at click time.
    select: Option<(String, bool)>,
    select_all: bool,
    clear_selection: bool,
    /// "Go to app" from the ownership cell or the context menu.
    go_to_app: Option<String>,
    /// Entries the row control asked to delete.
    delete: Vec<String>,
    refresh: bool,
    sort: Option<StartupSortColumn>,
}

#[derive(Default)]
pub struct StartupUiState {
    pub listing: Option<StartupListing>,
    pub loading: bool,
    pub busy: bool,
    /// A bulk batch is in flight: `set_listing` must not unlock the table,
    /// only the batch's own completion event does.
    pub batch_pending: bool,
    pub error: Option<String>,
    /// Entries the delete confirmation covers: one from a row, many from the bar.
    pub delete_targets: Vec<String>,
    pub query: String,
    pub filters: StartupFilters,
    pub sort: StartupSort,
    pub focus_search: bool,
    /// Multi-select over the rows, driving the bulk action bar.
    pub selection: StartupSelection,
    /// Keyboard row focus. Distinct from the search field's `focus_search`.
    pub focused: Option<String>,
    /// One-shot request to scroll the table to this row, set by keyboard stepping
    /// so a mouse scroll is never fought.
    pub scroll_to: Option<String>,
    /// Bumped whenever the listing is replaced so [`StartupView`] invalidates.
    revision: u64,
    view: StartupView,
    /// Entry ids whose local startup target is missing (amber warning state).
    warnings: BTreeSet<String>,
}

impl StartupUiState {
    /// Installs a freshly loaded listing and invalidates the cached row order.
    pub fn set_listing(&mut self, listing: StartupListing) {
        // A refresh can drop entries a pending delete confirmation covers:
        // prune stale ids so counts, labels and commands only ever name
        // entries still in the listing (empty prunes to a dismissed dialog).
        retain_present_delete_targets(&mut self.delete_targets, &listing.entries);
        self.warnings = startup_warning_ids(&listing.entries);
        self.listing = Some(listing);
        self.revision += 1;
        self.loading = false;
        if !self.batch_pending {
            self.busy = false;
        }
        self.error = None;
    }

    /// Applies a bulk batch's completion: clears the pending flag first so
    /// `set_listing` unlocks. The caller applies any aggregated error after,
    /// since `set_listing` clears it.
    pub fn apply_batch_finished(&mut self, listing: StartupListing) {
        self.batch_pending = false;
        self.set_listing(listing);
    }

    /// Re-filters and re-sorts only when the listing, query, chips or sort
    /// changed; a plain repaint reuses the cached row order.
    fn sync_view(&mut self) {
        let entries: &[StartupEntry] = self
            .listing
            .as_ref()
            .map_or(&[], |listing| listing.entries.as_slice());
        self.view.sync(
            self.revision,
            entries,
            &self.query,
            self.filters,
            self.sort,
            &self.warnings,
        );
    }

    pub fn warning_count(&self) -> usize {
        self.warnings.len()
    }

    pub fn sidebar_counts(&self) -> crate::state::startup::StartupSidebarCounts {
        let entries: &[StartupEntry] = self
            .listing
            .as_ref()
            .map_or(&[], |listing| listing.entries.as_slice());
        crate::state::startup::sidebar_counts(entries, &self.query, self.filters, &self.warnings)
    }

    /// Rows that survive the chips and the search.
    pub fn row_count(&mut self) -> usize {
        self.sync_view();
        self.view.indices().len()
    }

    /// Row position of the keyboard-focused entry inside the visible order.
    pub fn focused_row(&mut self) -> Option<usize> {
        self.sync_view();
        let id = self.focused.as_deref()?;
        self.view
            .indices()
            .iter()
            .position(|index| self.entry_id(*index) == Some(id))
    }

    fn entry_id(&self, index: usize) -> Option<&str> {
        self.listing
            .as_ref()?
            .entries
            .get(index)
            .map(|entry| entry.id.as_str())
    }

    /// Ids of the rows the chips and the search left on screen, in table order.
    fn visible_ids(&self) -> Vec<String> {
        let Some(listing) = &self.listing else {
            return Vec::new();
        };
        self.view
            .indices()
            .iter()
            .filter_map(|index| listing.entries.get(*index))
            .map(|entry| entry.id.clone())
            .collect()
    }

    /// What a bulk action may change right now, split by elevation.
    pub fn bulk_plan(&self, elevated: bool) -> BulkPlan {
        let Some(listing) = &self.listing else {
            return BulkPlan::default();
        };
        plan_bulk(listing.entries.iter(), &self.selection, elevated)
    }

    /// `Ctrl+A`: selects every row the chips and the search left on screen.
    pub fn select_all_visible(&mut self) {
        self.sync_view();
        let visible = self.visible_ids();
        self.selection.select_all(&visible);
    }

    /// Reveal one Startup row for a Boot/Inspector jump. Only filters that
    /// actually exclude the target are relaxed; the entry is then focused and
    /// the table receives a one-shot scroll-to-row request.
    pub fn reveal_entry(&mut self, entry_id: &str) -> Option<StartupReveal> {
        let entry = self
            .listing
            .as_ref()?
            .entries
            .iter()
            .find(|entry| entry.id == entry_id)?
            .clone();
        let warning = self.warnings.contains(entry_id);
        let mut adjusted = false;

        if !matches_search_query(&entry, &self.query) {
            self.query.clear();
            adjusted = true;
        }
        if self
            .filters
            .enabled
            .is_some_and(|enabled| enabled != entry.enabled)
        {
            self.filters.enabled = None;
            adjusted = true;
        }
        if self.filters.warnings_only && !warning {
            self.filters.warnings_only = false;
            adjusted = true;
        }
        if self.filters.scope.is_some_and(|scope| scope != entry.scope) {
            self.filters.scope = None;
            adjusted = true;
        }
        if !self.filters.matches_source(entry.source) {
            self.filters.clear_sources();
            adjusted = true;
        }

        self.sync_view();
        if !self.view.indices().iter().any(|index| {
            self.listing
                .as_ref()
                .and_then(|listing| listing.entries.get(*index))
                .is_some_and(|candidate| candidate.id == entry_id)
        }) {
            // Safety net for any future Startup filter: guarantee the jump
            // target is visible rather than landing on a filtered-empty table.
            self.query.clear();
            self.filters = StartupFilters::default();
            self.sync_view();
            adjusted = true;
        }
        let visible = self.view.indices().iter().any(|index| {
            self.listing
                .as_ref()
                .and_then(|listing| listing.entries.get(*index))
                .is_some_and(|candidate| candidate.id == entry_id)
        });
        if !visible {
            return None;
        }
        self.focused = Some(entry_id.to_owned());
        self.scroll_to = Some(entry_id.to_owned());
        Some(StartupReveal {
            name: entry.name,
            adjusted_filters: adjusted,
        })
    }

    /// The entry the docked Inspector shows, if it is still listed.
    ///
    /// The focus is the Inspector's open state: a row click or a keyboard step
    /// sets it, the `×` clears it, and a rescan that drops the entry leaves this
    /// returning `None`, so the panel collapses instead of painting a stale row.
    pub fn focused_entry(&self) -> Option<&StartupEntry> {
        let id = self.focused.as_deref()?;
        self.listing
            .as_ref()?
            .entries
            .iter()
            .find(|entry| entry.id == id)
    }

    pub fn clear_focus(&mut self) {
        self.focused = None;
    }

    /// Entries the shared icon cache must keep alive across a rescan.
    pub fn entries(&self) -> &[StartupEntry] {
        self.listing
            .as_ref()
            .map_or(&[], |listing| listing.entries.as_slice())
    }

    /// Move the keyboard focus by `delta` visible rows.
    ///
    /// Returns the new entry id; `scroll_to` is set so the caller's frame scrolls
    /// exactly once. Stepping clamps at both ends, matching the app table.
    pub fn step_focus(&mut self, delta: i32) -> Option<String> {
        self.sync_view();
        let indices: Vec<usize> = self.view.indices().to_vec();
        let current = self.focused.as_deref().and_then(|id| {
            indices
                .iter()
                .position(|index| self.entry_id(*index) == Some(id))
        });
        let row = crate::state::table_nav::step_row(current, indices.len(), delta)?;
        let id = self.entry_id(*indices.get(row)?)?.to_owned();
        self.focused = Some(id.clone());
        self.scroll_to = Some(id.clone());
        Some(id)
    }

    /// Drop a focus target that the current filter no longer shows.
    fn prune_focus(&mut self) {
        if self.focused.is_some() && self.focused_row().is_none() {
            self.focused = None;
            self.scroll_to = None;
        }
    }
}

fn send_startup_load(state: &mut StartupUiState, commands: &Sender<GuiCommand>) {
    state.loading = true;
    if commands.send(GuiCommand::LoadStartup).is_err() {
        state.loading = false;
        state.error = Some("The engine worker is not running.".to_owned());
    }
}

fn send_startup_toggle(
    state: &mut StartupUiState,
    commands: &Sender<GuiCommand>,
    id: String,
    enabled: bool,
) {
    state.busy = true;
    state.error = None;
    if commands
        .send(GuiCommand::SetStartup { id, enabled })
        .is_err()
    {
        state.busy = false;
        state.error = Some("The engine worker is not running.".to_owned());
    }
}

fn uninstall_label(name: &str) -> String {
    if name.chars().count() <= 20 {
        format!("Uninstall {name}…")
    } else {
        "Uninstall app…".to_owned()
    }
}

/// Only offer review for a verified file under one unambiguous install root.
/// A startup name or a launcher argument alone never identifies an app.
fn uninstall_owner<'a>(
    entry: &StartupEntry,
    model: &'a AppListModel,
) -> Option<&'a rbu_core::AppEntry> {
    let path = entry.launch_path.as_ref()?;
    if entry.missing_target.is_some() || entry.is_shared_host(path) {
        return None;
    }
    let (id, _) = model.install_owners().unique_owner_of(path)?;
    model.app(id).filter(|app| {
        !model.is_protected(id)
            && (app.uninstaller_command().is_some() || app.source == rbu_core::AppSource::AppX)
    })
}

/// The Startup tab: the unified command bar, the table card, and the docked
/// Inspector's target.
pub fn show(
    ui: &mut Ui,
    state: &mut StartupUiState,
    context: &mut StartupContext<'_>,
    actions: &mut Vec<StartupAction>,
) {
    let tokens = *theme::tokens(ui);
    let elevated = context.elevated;
    // A refresh or a chip change re-derives the row set: drop the ids and the
    // anchor it no longer shows so the bar can never act on an unseen entry.
    state.sync_view();
    if !state.selection.is_empty() {
        let visible = state.visible_ids();
        state.selection.retain_visible(&visible);
    }
    state.prune_focus();

    let plan = state.bulk_plan(elevated);
    let owner = if state.selection.count() == 1 {
        state
            .entries()
            .iter()
            .find(|e| state.selection.contains(&e.id))
            .and_then(|entry| uninstall_owner(entry, context.model))
    } else {
        None
    };
    let bar = chrome::toolbar(
        ui,
        state,
        &plan,
        context.sidebar_collapsed,
        owner.map(|app| app.display_name.as_str()),
    );
    if let Some(app) = owner.filter(|_| bar.uninstall) {
        actions.push(StartupAction::UninstallApp {
            app_id: app.id.clone(),
        });
    }
    if bar.rescan && !state.busy {
        send_startup_load(state, context.commands);
    }
    if let Some(action) = bar.action {
        match action {
            BulkAction::Delete => state.delete_targets = plan.ids.clone(),
            BulkAction::Enable | BulkAction::Disable => {
                if !plan.is_empty() {
                    state.busy = true;
                    state.batch_pending = true;
                    state.error = None;
                    if context
                        .commands
                        .send(GuiCommand::SetStartupBatch {
                            ids: plan.ids.clone(),
                            enabled: action == BulkAction::Enable,
                        })
                        .is_err()
                    {
                        state.busy = false;
                        state.batch_pending = false;
                        state.error = Some("The engine worker is not running.".to_owned());
                    }
                }
            }
        }
    }
    if bar.restart_as_admin {
        actions.push(StartupAction::RestartAsAdmin);
    }
    if bar.toggle_sidebar {
        actions.push(StartupAction::ToggleSidebar);
    }

    ui.add_space(6.0);
    if let Some(error) = &state.error {
        notice(ui, Tone::Danger, error);
        ui.add_space(8.0);
    }

    let Some(total) = state.listing.as_ref().map(|listing| listing.entries.len()) else {
        chrome::loading_card(ui, &tokens);
        return;
    };
    let warnings_shown = state
        .listing
        .as_ref()
        .is_some_and(|listing| chrome::warnings(ui, listing, &state.warnings, &tokens));
    if warnings_shown {
        ui.add_space(8.0);
    }
    let chips = state.filters.active_chips();
    if !chips.is_empty() {
        let labels: Vec<String> = chips.iter().map(|chip| chip.label()).collect();
        let bar = crate::ui::active_filter_bar(ui, &labels);
        let mut changed = false;
        if let Some(index) = bar.dismissed {
            if let Some(chip) = chips.get(index) {
                state.filters.clear_chip(*chip);
                changed = true;
            }
        }
        if bar.clear_all {
            state.filters = StartupFilters::default();
            changed = true;
        }
        if changed {
            state.sync_view();
            let visible = state.visible_ids();
            state.selection.retain_visible(&visible);
            state.prune_focus();
        }
        ui.add_space(6.0);
    }
    if total == 0 {
        chrome::empty_hint(ui);
        return;
    }
    if state.view.indices().is_empty() {
        chrome::filtered_empty(ui, state, &tokens);
        return;
    }

    let indices = state.view.indices();
    let entries: &[StartupEntry] = state
        .listing
        .as_ref()
        .map_or(&[], |listing| listing.entries.as_slice());
    // One-shot: a keyboard step scrolls this frame and never again, so a manual
    // mouse scroll is not immediately undone.
    let scroll_to = state.scroll_to.take();
    let focused = state.focused.clone();
    let outcome = table::table(
        ui,
        TableView {
            model: context.model,
            indices,
            entries,
            sort: state.sort,
            busy: state.busy,
            elevated,
            selection: &state.selection,
            focused: focused.as_deref(),
            scroll_to: scroll_to.as_deref(),
            warnings: &state.warnings,
        },
        context.icons,
        context.requests,
        actions,
    );

    if let Some(id) = outcome.focus {
        state.focused = Some(id);
    }
    if let Some(column) = outcome.sort {
        state.sort.toggle(column);
    }
    if outcome.refresh {
        send_startup_load(state, context.commands);
    }
    if let Some((id, extend)) = outcome.select {
        if extend {
            let visible = state.visible_ids();
            state.selection.extend_to(&id, &visible);
        } else {
            state.selection.toggle(&id);
        }
    }
    if outcome.select_all {
        let visible = state.visible_ids();
        state.selection.select_all(&visible);
    }
    if outcome.clear_selection {
        state.selection.clear();
    }
    if let Some(app_id) = outcome.go_to_app {
        actions.push(StartupAction::GoToApp { app_id });
    }
    if let Some((id, enabled)) = outcome.toggle {
        send_startup_toggle(state, context.commands, id, enabled);
    }
    if !outcome.delete.is_empty() {
        state.delete_targets = outcome.delete;
    }
}

/// Startup-tab keyboard dispatch.
///
/// `Up`/`Down` step the focused row, request a minimal scroll and sync the
/// Inspector target; `Space` toggles the focused row's selection checkbox;
/// `Ctrl+A` selects the shown rows; `Delete` opens the confirmation for the
/// selected rows this run may remove and is a no-op when none are permitted.
/// Enable/disable stays on the status cell and the Inspector, so a stray
/// keypress never changes what starts with Windows.
pub fn handle_keys(state: &mut StartupUiState, ctx: &Context, elevated: bool) {
    if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::ArrowDown)) {
        let _ = state.step_focus(1);
    }
    if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::ArrowUp)) {
        let _ = state.step_focus(-1);
    }
    if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Space)) {
        if let Some(id) = state.focused.clone() {
            state.selection.toggle(&id);
        }
    }
    if ctx.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::A)) {
        state.select_all_visible();
    }
    if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Delete)) {
        let plan = state.bulk_plan(elevated);
        if !plan.is_empty() {
            state.delete_targets = plan.ids.clone();
        }
    }
}

struct TableView<'a> {
    model: &'a AppListModel,
    indices: &'a [usize],
    entries: &'a [StartupEntry],
    sort: StartupSort,
    busy: bool,
    elevated: bool,
    selection: &'a StartupSelection,
    focused: Option<&'a str>,
    scroll_to: Option<&'a str>,
    warnings: &'a BTreeSet<String>,
}

#[cfg(test)]
mod tests {
    use super::{
        handle_keys, show, show_delete_confirm, StartupAction, StartupContext, StartupUiState,
        MIN_TABLE_WIDTH, NAME_MAX,
    };
    use crate::state::settings::ThemeSetting;
    use crate::state::startup::{
        startup_source_index, StartupFilters, StartupSort, StartupSortColumn,
    };
    use crate::state::view_model::AppListModel;
    use crate::theme;
    use crate::worker::icons::{IconCache, IconRequest};
    use crate::worker::GuiCommand;
    use rbu_core::{
        AppEntry, AppSource, StartupEntry, StartupFailure, StartupListing, StartupScope,
        StartupSource,
    };
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Receiver, Sender};

    /// Central panel inner width at the 960px minimum window (two 12px margins).
    const NARROWEST: f32 = 960.0 - 24.0;

    fn listing() -> StartupListing {
        let rows = [
            (
                "Spotify",
                r#""C:\__rbu_missing__\Spotify\Spotify.exe" --autostart"#,
                StartupSource::Run,
                StartupScope::User,
                true,
            ),
            (
                "OneDrive",
                r#""C:\__rbu_missing__\OneDrive\OneDrive.exe" /background"#,
                StartupSource::RunOnce,
                StartupScope::Machine,
                true,
            ),
            (
                "Teams",
                r#""C:\__rbu_missing__\Teams\Update.exe" --processStart Teams.exe"#,
                StartupSource::StartupFolder,
                StartupScope::User,
                false,
            ),
            (
                // Unquoted path with spaces: the tokenizer must not split it.
                "Adobe Update",
                r#"C:\__rbu_missing__\Adobe ARM\1.0\AdobeARM.exe"#,
                StartupSource::ScheduledTask,
                StartupScope::Machine,
                false,
            ),
        ];
        StartupListing {
            entries: rows
                .into_iter()
                .map(|(name, command, source, scope, enabled)| {
                    let location = format!("{}:{}", source.tag(), name);
                    StartupEntry::new(name, command, source, scope, enabled, location)
                })
                .collect(),
            failures: Vec::new(),
        }
    }

    /// Installed-application index for the fixture: Spotify owns its autostart
    /// command and nothing owns the rest.
    fn app_model() -> AppListModel {
        let mut spotify = AppEntry::new("Spotify", "app:spotify", AppSource::Registry);
        spotify.uninstall_string = Some("uninstall.exe".into());
        spotify.install_location = Some(PathBuf::from(r"C:\__rbu_missing__\Spotify"));
        let mut model = AppListModel::default();
        model.set_apps(vec![spotify]);
        model
    }

    struct Painted {
        available: f32,
        rows: usize,
        /// Text runs painted outside the panel, with no clip to stop them.
        escaped: Vec<String>,
        /// Text runs a clip box cuts short: the zero-clipping check.
        clipped: Vec<String>,
        labels: Vec<String>,
        shapes: Vec<egui::epaint::ClippedShape>,
    }

    /// One headless view frame. The theme, icon cache and request channels live
    /// as long as the harness so widget ids and texture lookups stay stable.
    struct Harness {
        ctx: egui::Context,
        state: StartupUiState,
        model: AppListModel,
        icons: IconCache,
        requests: Sender<IconRequest>,
        _request_rx: Receiver<IconRequest>,
        commands: Sender<GuiCommand>,
        sent: Option<Receiver<GuiCommand>>,
        actions: Vec<StartupAction>,
        elevated: bool,
        sidebar_width: f32,
        sidebar_collapsed: bool,
    }

    impl Harness {
        fn new(state: StartupUiState, theme_setting: ThemeSetting, elevated: bool) -> Self {
            let ctx = egui::Context::default();
            theme::install_fonts(&ctx);
            let mut applied_theme = None;
            let mut applied_dark = None;
            theme::apply(&ctx, theme_setting, &mut applied_theme, &mut applied_dark);
            let active = ctx.theme();
            let mut style = (*ctx.style_of(active)).clone();
            style.animation_time = 0.0;
            ctx.set_style_of(active, style);
            let (requests, _request_rx) = mpsc::channel();
            let (commands, sent) = mpsc::channel();
            Self {
                ctx,
                state,
                model: app_model(),
                icons: IconCache::default(),
                requests,
                _request_rx,
                commands,
                sent: Some(sent),
                actions: Vec::new(),
                elevated,
                sidebar_width: crate::state::settings::SIDEBAR_WIDTH_DEFAULT,
                sidebar_collapsed: false,
            }
        }

        fn run(&mut self, events: Vec<egui::Event>, width: f32, height: f32) -> egui::FullOutput {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, height),
                )),
                events,
                ..Default::default()
            };
            let Self {
                ctx,
                state,
                model,
                icons,
                requests,
                commands,
                actions,
                elevated,
                ..
            } = self;
            ctx.run_ui(input, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        let mut context = StartupContext {
                            elevated: *elevated,
                            model,
                            icons,
                            requests,
                            commands,
                            sidebar_collapsed: false,
                        };
                        show(ui, state, &mut context, actions);
                    });
            })
        }

        /// One frame of the full Startup tab shell: collapsible sidebar plus
        /// the central action toolbar and table.
        fn run_shell(
            &mut self,
            events: Vec<egui::Event>,
            width: f32,
            height: f32,
        ) -> egui::FullOutput {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, height),
                )),
                events,
                ..Default::default()
            };
            let Self {
                ctx,
                state,
                model,
                icons,
                requests,
                commands,
                actions,
                elevated,
                sidebar_width,
                sidebar_collapsed,
                ..
            } = self;
            let output = ctx.run_ui(input, |ui| {
                let tokens = *theme::tokens(ui);
                super::sidebar::show_panel(ui, state, sidebar_width, sidebar_collapsed, false);
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .fill(tokens.canvas)
                            .inner_margin(egui::Margin::symmetric(12, 10)),
                    )
                    .show(ui, |ui| {
                        let mut context = StartupContext {
                            elevated: *elevated,
                            model,
                            icons,
                            requests,
                            commands,
                            sidebar_collapsed: *sidebar_collapsed,
                        };
                        show(ui, state, &mut context, actions);
                    });
            });
            // Mirror `RbuApp::apply_startup_actions` for the collapse toggle.
            let mut toggle = false;
            actions.retain(|action| {
                if matches!(action, StartupAction::ToggleSidebar) {
                    toggle = true;
                    false
                } else {
                    true
                }
            });
            if toggle {
                *sidebar_collapsed = !*sidebar_collapsed;
            }
            output
        }

        fn paint_shell(&mut self, width: f32, height: f32) -> Painted {
            let _ = self.run_shell(Vec::new(), width, height);
            let output = self.run_shell(Vec::new(), width, height);
            assert!(
                self.actions.is_empty(),
                "a static render requests no actions: {:?}",
                self.actions
            );
            let panel_right = width - 12.0;
            let mut escaped = Vec::new();
            let mut clipped = Vec::new();
            for shape in &output.shapes {
                let egui::Shape::Text(text) = &shape.shape else {
                    continue;
                };
                let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                let label = text.galley.text().to_owned();
                if rect.right() > panel_right + 0.5 && shape.clip_rect.right() > panel_right + 0.5 {
                    escaped.push(format!("{label:?} at {:.1}", rect.right()));
                }
                if rect.right() > shape.clip_rect.right() + 0.5
                    || rect.bottom() > shape.clip_rect.bottom() + 0.5
                {
                    clipped.push(format!(
                        "{label:?} at ({:.1}, {:.1}) past clip ({:.1}, {:.1})",
                        rect.right(),
                        rect.bottom(),
                        shape.clip_rect.right(),
                        shape.clip_rect.bottom()
                    ));
                }
            }
            let labels = crate::test_support::texts(&output.shapes)
                .into_iter()
                .map(|(label, _)| label)
                .collect();
            Painted {
                available: width - 24.0,
                rows: self.state.row_count(),
                escaped,
                clipped,
                labels,
                shapes: output.shapes,
            }
        }

        fn click_shell(&mut self, label: &str, nth: usize, width: f32, height: f32) {
            let output = self.run_shell(Vec::new(), width, height);
            let position = crate::test_support::texts(&output.shapes)
                .into_iter()
                .filter(|(text, _)| text == label)
                .nth(nth)
                .map(|(_, rect)| rect.center())
                .unwrap_or_else(|| panic!("the shell paints {label:?}"));
            let _ = self.run_shell(vec![egui::Event::PointerMoved(position)], width, height);
            for pressed in [true, false] {
                let _ = self.run_shell(
                    vec![egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    width,
                    height,
                );
            }
        }

        fn click_shell_at(&mut self, position: egui::Pos2, width: f32, height: f32) {
            let _ = self.run_shell(vec![egui::Event::PointerMoved(position)], width, height);
            for pressed in [true, false] {
                let _ = self.run_shell(
                    vec![egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    width,
                    height,
                );
            }
        }

        /// Two passes paint the view, then the last output is audited.
        fn paint(&mut self, width: f32, height: f32) -> Painted {
            let _ = self.run(Vec::new(), width, height);
            let output = self.run(Vec::new(), width, height);
            assert!(
                self.actions.is_empty(),
                "a static render requests no actions: {:?}",
                self.actions
            );
            let panel_right = width - 12.0;
            let mut escaped = Vec::new();
            let mut clipped = Vec::new();
            for shape in &output.shapes {
                let egui::Shape::Text(text) = &shape.shape else {
                    continue;
                };
                let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                let label = text.galley.text().to_owned();
                if rect.right() > panel_right + 0.5 && shape.clip_rect.right() > panel_right + 0.5 {
                    escaped.push(format!("{label:?} at {:.1}", rect.right()));
                }
                if rect.right() > shape.clip_rect.right() + 0.5 {
                    clipped.push(format!(
                        "{label:?} ends {:.1} past its clip at {:.1}",
                        rect.right() - shape.clip_rect.right(),
                        shape.clip_rect.right()
                    ));
                }
            }
            let labels = crate::test_support::texts(&output.shapes)
                .into_iter()
                .map(|(label, _)| label)
                .collect();
            Painted {
                available: width - 24.0,
                rows: self.state.row_count(),
                escaped,
                clipped,
                labels,
                shapes: output.shapes,
            }
        }

        /// Clicks the `nth` painted run labelled `label` and reports what the
        /// view pushed and which worker commands it sent.
        fn click(&mut self, label: &str, nth: usize) {
            let output = self.run(Vec::new(), 960.0, 600.0);
            let position = crate::test_support::texts(&output.shapes)
                .into_iter()
                .filter(|(text, _)| text == label)
                .nth(nth)
                .map(|(_, rect)| rect.center())
                .unwrap_or_else(|| panic!("the view paints {label:?}"));
            self.run(vec![egui::Event::PointerMoved(position)], 960.0, 600.0);
            for pressed in [true, false] {
                self.run(
                    vec![egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    960.0,
                    600.0,
                );
            }
        }

        fn commands(&self) -> Vec<GuiCommand> {
            self.sent
                .as_ref()
                .map_or_else(Vec::new, |sent| sent.try_iter().collect())
        }

        /// Drops the receiving end, as a dead engine worker would.
        fn disconnect_commands(&mut self) {
            self.sent.take();
        }
    }

    fn state() -> StartupUiState {
        let mut state = StartupUiState::default();
        state.set_listing(listing());
        state
    }

    fn painted(
        width: f32,
        height: f32,
        theme_setting: ThemeSetting,
        state: StartupUiState,
    ) -> Painted {
        Harness::new(state, theme_setting, false).paint(width, height)
    }

    #[test]
    fn startup_starts_with_the_shared_command_bar() {
        for theme_setting in [ThemeSetting::Light, ThemeSetting::Dark] {
            let painted = painted(960.0, 600.0, theme_setting, state());
            // No tab-local title and no enabled/disabled count line.
            assert!(
                !painted
                    .labels
                    .iter()
                    .any(|label| label == "Startup Manager"),
                "{theme_setting:?} still paints the old header: {:?}",
                painted.labels
            );
            for expected in ["Rescan", "Remove entries"] {
                assert!(
                    painted.labels.iter().any(|label| label == expected),
                    "{theme_setting:?} does not paint the command bar {expected:?}: {:?}",
                    painted.labels
                );
            }
            // The bar is the first row: no tall title band above it.
            let top = crate::test_support::texts(&painted.shapes)
                .into_iter()
                .filter(|(label, _)| label == "Rescan")
                .map(|(_, rect)| rect.top())
                .next()
                .expect("Rescan paints");
            assert!(
                top < 30.0,
                "{theme_setting:?} pushed the command bar down to {top:.1}px"
            );
            assert!(
                painted.escaped.is_empty(),
                "{theme_setting:?}: {:?}",
                painted.escaped
            );
        }
    }

    #[test]
    fn minimum_columns_fit_the_narrowest_window() {
        let painted = painted(960.0, 600.0, ThemeSetting::Light, state());
        assert_eq!(painted.available, NARROWEST);
        assert!(
            MIN_TABLE_WIDTH <= painted.available,
            "startup table needs {MIN_TABLE_WIDTH} but the window gives {}",
            painted.available
        );
        assert_eq!(painted.rows, 4);
    }

    #[test]
    fn nothing_paints_outside_the_panel_at_either_window_size() {
        for theme_setting in [ThemeSetting::Light, ThemeSetting::Dark] {
            for (width, height) in [(1280.0, 800.0), (960.0, 600.0)] {
                let painted = painted(width, height, theme_setting, state());
                assert!(
                    painted.escaped.is_empty(),
                    "{theme_setting:?} {width}x{height} painted outside the panel: {:?}",
                    painted.escaped
                );
                assert!(
                    painted.clipped.is_empty(),
                    "{theme_setting:?} {width}x{height} clipped text: {:?}",
                    painted.clipped
                );
                assert_eq!(painted.rows, 4);
            }
        }
    }

    #[test]
    fn nothing_clips_with_search_and_chips_active() {
        for theme_setting in [ThemeSetting::Light, ThemeSetting::Dark] {
            let mut state = state();
            state.query = "adobe".to_owned();
            state.filters = StartupFilters {
                enabled: Some(false),
                scope: Some(StartupScope::Machine),
                ..StartupFilters::default()
            };
            state.sort = StartupSort {
                column: StartupSortColumn::Command,
                direction: crate::state::sort::SortDirection::Desc,
            };
            let painted = painted(960.0, 600.0, theme_setting, state);
            assert!(
                painted.escaped.is_empty(),
                "{theme_setting:?} painted outside the panel with filters active: {:?}",
                painted.escaped
            );
            assert!(
                painted.clipped.is_empty(),
                "{theme_setting:?} clipped text with filters active: {:?}",
                painted.clipped
            );
            // One Machine + disabled row survives the chips and matches "adobe".
            assert_eq!(painted.rows, 1);
        }
    }

    #[test]
    fn a_query_that_matches_nothing_paints_the_empty_state() {
        let mut state = state();
        state.query = "no-such-entry".to_owned();
        let painted = painted(960.0, 600.0, ThemeSetting::Light, state);
        assert_eq!(painted.rows, 0);
        assert!(painted.escaped.is_empty());
    }

    fn select_first(state: &mut StartupUiState, count: usize) -> Vec<String> {
        let ids: Vec<String> = state
            .listing
            .as_ref()
            .expect("a listing")
            .entries
            .iter()
            .take(count)
            .map(|entry| entry.id.clone())
            .collect();
        for id in &ids {
            state.selection.toggle(id);
        }
        ids
    }

    #[test]
    fn bulk_actions_live_in_the_command_bar() {
        for theme_setting in [ThemeSetting::Light, ThemeSetting::Dark] {
            let mut state = state();
            // Spotify (User) and OneDrive (Machine): the skip notice is live.
            select_first(&mut state, 2);
            let painted = painted(960.0, 600.0, theme_setting, state);
            for expected in [
                "Remove entries (2)",
                "Enable",
                "Disable",
                "Restart as admin",
            ] {
                assert!(
                    painted.labels.iter().any(|label| label == expected),
                    "{theme_setting:?} did not paint {expected:?}: {:?}",
                    painted.labels
                );
            }
            assert!(
                painted
                    .labels
                    .iter()
                    .any(|label| label == "1 machine-wide entry needs administrator"),
                "{theme_setting:?} did not state the elevation skip: {:?}",
                painted.labels
            );
            assert!(
                painted.labels.iter().any(|label| label == "Spotify"),
                "{theme_setting:?} did not paint the owning app: {:?}",
                painted.labels
            );
            // The old floating banner is gone.
            assert!(
                !painted.labels.iter().any(|label| label == "2 selected"),
                "{theme_setting:?} still paints the bulk banner"
            );
            assert!(
                painted.escaped.is_empty(),
                "{theme_setting:?}: {:?}",
                painted.escaped
            );
        }
    }

    #[test]
    fn reveal_entry_relaxes_only_conflicting_startup_filters() {
        let mut state = state();
        let id = state.listing.as_ref().expect("listing").entries[0]
            .id
            .clone();
        let run = 1 << startup_source_index(StartupSource::Run);
        let folder = 1 << startup_source_index(StartupSource::StartupFolder);
        state.query = "spotify".to_owned();
        state.filters = StartupFilters {
            enabled: Some(true),
            warnings_only: false,
            scope: Some(StartupScope::User),
            sources: run,
        };
        let reveal = state.reveal_entry(&id).expect("Spotify is listed");
        assert!(!reveal.adjusted_filters, "nothing hid the target");
        assert_eq!(state.query, "spotify");
        assert_eq!(state.filters.enabled, Some(true));
        assert_eq!(state.filters.scope, Some(StartupScope::User));
        assert_eq!(state.filters.sources, run);

        state.query = "zzz".to_owned();
        state.filters = StartupFilters {
            enabled: Some(false),
            // Spotify's fixture target is missing, so warnings_only is not a conflict.
            warnings_only: true,
            scope: Some(StartupScope::Machine),
            sources: folder,
        };
        let reveal = state
            .reveal_entry(&id)
            .expect("relaxed filters reveal Spotify");
        assert!(reveal.adjusted_filters);
        assert!(state.query.is_empty());
        assert_eq!(state.filters.enabled, None);
        assert_eq!(state.filters.scope, None);
        assert_eq!(state.filters.sources, 0);
        assert!(
            state.filters.warnings_only,
            "non-conflicting filter stays set"
        );
        assert_eq!(state.focused.as_deref(), Some(id.as_str()));
        assert_eq!(state.scroll_to.as_deref(), Some(id.as_str()));
        assert!(state.focused_row().is_some());
    }

    #[test]
    fn enabling_the_selection_sends_one_batch_command() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        // Spotify is enabled, OneDrive is machine-wide: select Spotify + OneDrive so
        // one enable is permitted and one machine-wide row is skipped.
        let entries = harness.state.listing.clone().expect("listing").entries;
        harness.state.selection.toggle(&entries[0].id);
        harness.state.selection.toggle(&entries[1].id);
        harness.click("Enable", 0);
        let commands = harness.commands();
        match commands.as_slice() {
            [GuiCommand::SetStartupBatch { ids, enabled }] => {
                assert_eq!(ids, &vec![entries[0].id.clone()]);
                assert!(*enabled, "Enable must ask for enabled = true");
            }
            _ => panic!("a bulk enable sends exactly one batch command for the permitted rows"),
        }
        assert!(
            harness.state.busy && harness.state.batch_pending,
            "the bar locks the rows until the batch finishes"
        );
        assert!(
            !harness
                .actions
                .iter()
                .any(|action| matches!(action, StartupAction::Status(_))),
            "no optimistic status: the completion event reports the outcome: {:?}",
            harness.actions
        );
    }

    #[test]
    fn bulk_enable_with_a_disconnected_worker_resets_busy_and_sets_error() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        let entries = harness.state.listing.clone().expect("listing").entries;
        harness.state.selection.toggle(&entries[0].id);
        harness.disconnect_commands();
        harness.click("Enable", 0);
        assert!(!harness.state.busy);
        assert!(!harness.state.batch_pending);
        let error = harness.state.error.as_ref().expect("the failure is shown");
        assert!(error.contains("engine worker"), "{error}");
    }

    #[test]
    fn stray_listing_does_not_unlock_a_pending_batch_but_completion_does() {
        let mut state = state();
        state.busy = true;
        state.batch_pending = true;
        state.loading = true;
        state.set_listing(listing());
        assert!(
            state.busy && state.batch_pending,
            "the batch still owns the lock"
        );
        assert!(!state.loading);
        state.apply_batch_finished(listing());
        assert!(!state.busy);
        assert!(!state.batch_pending);
        assert!(!state.loading);
    }

    #[test]
    fn deleting_the_selection_asks_the_confirmation_for_permitted_rows_only() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        let ids = select_first(&mut harness.state, 2);
        harness.click("Remove entries (2)", 0);
        // OneDrive is machine-wide, so an unelevated RBU asks for Spotify alone.
        assert_eq!(
            harness.state.delete_targets,
            vec![ids[0].clone()],
            "the confirmation covers only the rows this run may delete"
        );
    }

    #[test]
    fn an_empty_listing_paints_the_empty_hint() {
        let mut state = StartupUiState::default();
        state.set_listing(StartupListing::default());
        let painted = painted(960.0, 600.0, ThemeSetting::Dark, state);
        assert_eq!(painted.rows, 0);
        assert!(painted.escaped.is_empty());
    }

    #[test]
    fn startup_uninstall_requires_a_unique_verified_owner() {
        let mut state = state();
        let entry = &mut state.listing.as_mut().unwrap().entries[0];
        let mut model = app_model();
        assert!(super::uninstall_owner(entry, &model).is_none());
        entry.launch_path = Some(r"C:\__rbu_missing__\Spotify\Spotify.exe".into());
        let app_path = entry.launch_path.clone();
        entry.launch_path = Some(r"C:\__rbu_missing__\Spotify\pwsh.exe".into());
        assert!(super::uninstall_owner(entry, &model).is_none());
        entry.launch_path = app_path;
        let id = super::uninstall_owner(entry, &model).unwrap().id.clone();
        model.toggle_protected(&id);
        assert!(super::uninstall_owner(entry, &model).is_none());
        let mut duplicate = model.apps[0].clone();
        duplicate.id = "second".into();
        model.toggle_protected(&id);
        model.set_apps(vec![model.apps[0].clone(), duplicate]);
        assert!(super::uninstall_owner(entry, &model).is_none());
        let mut harness = Harness::new(state, ThemeSetting::Dark, false);
        select_first(&mut harness.state, 1);
        let docked = harness.paint(560., 620.);
        assert!(docked.escaped.is_empty(), "{:?}", docked.escaped);
        assert!(docked.labels.iter().any(|label| label == "Uninstall app…"));
        harness.click("Uninstall app…", 0);
        assert!(
            matches!(&harness.actions[..], [StartupAction::UninstallApp {app_id}] if app_id == &id)
        );
        assert!(harness.commands().is_empty());
    }

    #[test]
    fn startup_missing_target_is_visible_and_only_the_entry_is_removable() {
        let mut state = state();
        let entry = &mut state.listing.as_mut().unwrap().entries[0];
        entry.missing_target = Some(r"C:\Missing.exe".into());
        select_first(&mut state, 1);
        let mut harness = Harness::new(state, ThemeSetting::Light, false);
        let painted = harness.paint(960., 600.);
        assert!(painted.labels.iter().any(|text| text == "Target missing"));
        assert!(!painted.labels.iter().any(|text| text == "Uninstall app…"));
        harness.click("Remove entry", 0);
        assert_eq!(harness.state.delete_targets.len(), 1);
        assert!(harness.commands().is_empty());
    }

    #[test]
    fn clicking_a_row_focuses_it_for_the_inspector() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        harness.click("Spotify", 0);
        let spotify = harness
            .state
            .focused
            .clone()
            .expect("the row click focuses");
        assert!(
            harness.state.focused_entry().is_some(),
            "the Inspector target resolves to the clicked entry"
        );
        harness.state.clear_focus();
        assert!(harness.state.focused_entry().is_none());
        let _ = spotify;
    }

    #[test]
    fn keyboard_focus_walks_the_visible_rows_and_clamps() {
        let mut state = state();

        // Down from no focus starts on the first row and asks for a scroll each
        // step; four rows means four distinct landings.
        let mut seen = Vec::new();
        for _ in 0..4 {
            let id = state.step_focus(1).expect("a visible startup row");
            assert_eq!(
                state.scroll_to.as_deref(),
                Some(id.as_str()),
                "every keyboard step requests a one-shot scroll"
            );
            assert_eq!(state.focused.as_deref(), Some(id.as_str()));
            if seen.last() != Some(&id) {
                seen.push(id);
            }
        }
        assert_eq!(seen.len(), 4, "each step landed on a new row");

        let last = state.step_focus(1);
        assert_eq!(last, state.focused, "Down clamps on the last row");
        assert_eq!(
            state.focused_row(),
            Some(3),
            "the focus stays on the last of the four rows"
        );

        // Up clamps at the top the same way.
        for _ in 0..6 {
            state.step_focus(-1);
        }
        let top = state.focused.clone();
        assert_eq!(state.step_focus(-1), top, "Up clamps on the first row");
        assert_eq!(state.focused_row(), Some(0));
    }

    #[test]
    fn keyboard_focus_restarts_when_a_filter_hides_the_target() {
        let mut state = state();
        state.step_focus(1).expect("first row focused");

        // Only the Adobe entry survives this query.
        state.query = "adobe".into();
        let id = state.step_focus(1).expect("the remaining row");
        assert_eq!(state.focused.as_deref(), Some(id.as_str()));
        assert_eq!(state.focused_row(), Some(0));
    }

    #[test]
    fn keyboard_focus_on_an_empty_listing_stays_absent() {
        let mut state = StartupUiState::default();
        assert_eq!(state.step_focus(1), None);
        state.set_listing(StartupListing::default());
        state.step_focus(1);
        assert_eq!(state.focused, None);
        assert_eq!(state.scroll_to, None);
    }

    #[test]
    fn the_keyboard_scroll_request_is_consumed_by_one_paint() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        let id = harness.state.step_focus(1).expect("row");
        assert_eq!(harness.state.scroll_to.as_deref(), Some(id.as_str()));

        let _ = harness.paint(960.0, 600.0);

        assert_eq!(
            harness.state.scroll_to, None,
            "a manual scroll after the keyboard step must not be fought"
        );
        assert_eq!(harness.state.focused.as_deref(), Some(id.as_str()));
    }

    #[test]
    fn space_toggles_selection_and_delete_targets_only_permitted_rows() {
        let mut state = state();
        let entries = state.listing.clone().expect("listing").entries;
        // Space toggles the focused row's checkbox without touching Windows.
        let user = entries
            .iter()
            .find(|entry| entry.scope == StartupScope::User)
            .expect("a user fixture row");
        state.focused = Some(user.id.clone());
        state.selection.toggle(&user.id);
        assert!(state.selection.contains(&user.id));

        // The focused row is a user entry, so Delete is permitted for it.
        let plan = state.bulk_plan(false);
        assert_eq!(plan.ids, vec![user.id.clone()]);
        assert_eq!(plan.skipped, 0);

        // A machine-wide selection an unelevated run cannot touch is a no-op.
        let machine = entries
            .iter()
            .find(|entry| entry.scope == StartupScope::Machine)
            .expect("a machine-wide fixture row");
        state.selection.clear();
        state.selection.toggle(&machine.id);
        assert!(
            state.bulk_plan(false).is_empty(),
            "delete must be a no-op when no selected row is permitted"
        );
    }

    fn text_tops(shapes: &[egui::epaint::ClippedShape], label: &str) -> Vec<f32> {
        crate::test_support::texts(shapes)
            .into_iter()
            .filter(|(text, _)| text == label)
            .map(|(_, rect)| rect.top())
            .collect()
    }

    #[test]
    fn action_bar_keeps_commands_right_aligned_without_inline_search() {
        let narrow = painted(960.0, 600.0, ThemeSetting::Light, state());
        assert!(!narrow
            .labels
            .iter()
            .any(|label| label == "Search startup entries…"));
        let rescan = text_tops(&narrow.shapes, "Rescan");
        let delete = text_tops(&narrow.shapes, "Remove entries");
        assert!(!rescan.is_empty() && !delete.is_empty());
        assert!(
            (rescan[0] - delete[0]).abs() < 6.0,
            "commands share one row"
        );
        assert!(narrow.escaped.is_empty(), "{:?}", narrow.escaped);
        assert!(narrow.clipped.is_empty(), "{:?}", narrow.clipped);
        let rescan = crate::test_support::texts(&narrow.shapes)
            .into_iter()
            .find(|(text, _)| text == "Rescan")
            .map(|(_, rect)| rect)
            .expect("Rescan paints");
        assert!(rescan.left() > 960.0 * 0.5, "actions stay on the right");
    }

    /// The row's 16px select box, skipping the header's select-all box.
    fn row_checkbox_x(shapes: &[egui::epaint::ClippedShape]) -> f32 {
        for shape in shapes {
            let egui::Shape::Rect(rect) = &shape.shape else {
                continue;
            };
            let size = rect.rect.size();
            if (14.0..=18.0).contains(&size.x)
                && (14.0..=18.0).contains(&size.y)
                && rect.rect.center().y > 32.0
            {
                return rect.rect.center().x;
            }
        }
        panic!("the row selector paints a 16px box");
    }

    #[test]
    fn table_columns_align_and_survive_the_inspector_width() {
        // Full width: Col 0 select at 42, Col 1 icon at 26, then plain
        // Source/Scope and the clickable Status cell.
        let full = painted(960.0, 600.0, ThemeSetting::Light, state());
        for expected in ["Source", "Scope", "Status", "User", "Machine"] {
            assert!(
                full.labels.iter().any(|label| label == expected),
                "the full-width table does not paint {expected:?}: {:?}",
                full.labels
            );
        }
        let checkbox = row_checkbox_x(&full.shapes);
        // The panel adds a 12px margin and the card a 1px stroke, so the 42px
        // gutter centres its 16px box at 34.
        assert!(
            (32.0..=36.0).contains(&checkbox),
            "the select box is not centred in the 42px gutter: {checkbox:.1}"
        );
        let names = crate::test_support::texts(&full.shapes);
        let name_left = names
            .iter()
            .find(|(label, _)| label == "Spotify")
            .map(|(_, rect)| rect.left())
            .expect("the row paints its name");
        let status_left = names
            .iter()
            .filter(|(label, _)| label == "Enabled")
            .map(|(_, rect)| rect.left())
            // The bar's `Enabled` chip shares the label; the status column is
            // the rightmost run.
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(status_left.is_finite(), "the row paints its status");
        assert!(
            status_left > name_left,
            "Status must sit after Name: {status_left:.1} vs {name_left:.1}"
        );

        // With the docked Inspector open the 960px window leaves the table
        // 504px; Name and Command survive and nothing paints outside the panel.
        let narrow = painted(528.0, 600.0, ThemeSetting::Light, state());
        assert!(narrow.escaped.is_empty(), "{:?}", narrow.escaped);
        assert!(narrow.clipped.is_empty(), "{:?}", narrow.clipped);
        for expected in ["Name", "Command", "Spotify"] {
            assert!(
                narrow.labels.iter().any(|label| label == expected),
                "the inspector-width table dropped {expected:?}: {:?}",
                narrow.labels
            );
        }
    }

    fn header_left(shapes: &[egui::epaint::ClippedShape], label: &str) -> f32 {
        crate::test_support::texts(shapes)
            .into_iter()
            .find(|(text, _)| text == label)
            .map(|(_, rect)| rect.left())
            .unwrap_or_else(|| panic!("the table paints the {label:?} header"))
    }

    #[test]
    fn name_stays_bounded_while_command_absorbs_extra_width() {
        // One harness, so the resize reflow sees the width change the way a
        // live window resize does instead of building a fresh table.
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        let narrow = harness.paint(960.0, 600.0);
        let wide = harness.paint(1400.0, 600.0);
        let narrow_name =
            header_left(&narrow.shapes, "Command") - header_left(&narrow.shapes, "Name");
        let wide_name = header_left(&wide.shapes, "Command") - header_left(&wide.shapes, "Name");
        assert!(
            wide_name <= NAME_MAX + 12.0,
            "Name must stay bounded at {NAME_MAX}px: {wide_name:.1}"
        );
        assert!(
            wide_name >= narrow_name,
            "Name may grow only until its bound: {narrow_name:.1} vs {wide_name:.1}"
        );
        let narrow_command =
            header_left(&narrow.shapes, "App") - header_left(&narrow.shapes, "Command");
        let wide_command = header_left(&wide.shapes, "App") - header_left(&wide.shapes, "Command");
        assert!(
            wide_command > narrow_command + 150.0,
            "Command must absorb the extra width: {narrow_command:.1} -> {wide_command:.1}"
        );
        assert!(
            narrow_command >= 120.0 && wide_command >= 260.0,
            "Command gets flexible room: {narrow_command:.1} / {wide_command:.1}"
        );
        assert!(narrow.escaped.is_empty(), "{:?}", narrow.escaped);
        assert!(wide.escaped.is_empty(), "{:?}", wide.escaped);
    }

    #[test]
    fn startup_source_drag_resizes_only_source_and_preserves_scope_width() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        let _ = harness.run(Vec::new(), 1280.0, 600.0);
        let output = harness.run(Vec::new(), 1280.0, 600.0);
        let header_left = |output: &egui::FullOutput, label: &str| {
            crate::test_support::texts(&output.shapes)
                .into_iter()
                .find(|(text, _)| text == label)
                .map(|(_, rect)| rect.left())
                .unwrap_or_else(|| panic!("the Startup table paints the {label:?} header"))
        };
        let before_source = header_left(&output, "Scope") - header_left(&output, "Source");
        let before_scope = header_left(&output, "Status") - header_left(&output, "Scope");
        let scope = crate::test_support::texts(&output.shapes)
            .into_iter()
            .find(|(text, _)| text == "Scope")
            .expect("Scope header")
            .1;
        let y = scope.center().y;
        let separator = (1..=24)
            .map(|offset| scope.left() - offset as f32)
            .find(|&x| {
                harness
                    .run(
                        vec![egui::Event::PointerMoved(egui::pos2(x, y))],
                        1280.0,
                        600.0,
                    )
                    .platform_output
                    .cursor_icon
                    == egui::CursorIcon::ResizeHorizontal
            })
            .expect("Startup Source resize handle");
        let start = egui::pos2(separator, y);
        let end = egui::pos2(start.x + 50.0, y);
        for events in [
            vec![egui::Event::PointerMoved(start)],
            vec![egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerMoved(end)],
            vec![egui::Event::PointerMoved(end)],
            vec![egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            Vec::new(),
        ] {
            let _ = harness.run(events, 1280.0, 600.0);
        }
        let dragged = harness.run(Vec::new(), 1280.0, 600.0);
        let after_source = header_left(&dragged, "Scope") - header_left(&dragged, "Source");
        let after_scope = header_left(&dragged, "Status") - header_left(&dragged, "Scope");
        assert!(
            after_source > before_source + 35.0,
            "Startup Source did not follow the drag: {before_source:.1} -> {after_source:.1}"
        );
        assert!(
            (after_scope - before_scope).abs() <= 0.75 && after_scope >= super::SCOPE_MIN,
            "Startup Source drag shifted Scope: {before_scope:.1} -> {after_scope:.1}"
        );
    }

    #[test]
    fn keyboard_scroll_survives_resize_and_is_consumed_once() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        let _ = harness.paint(960.0, 600.0);
        let _ = harness.paint(1400.0, 600.0);
        let id = harness.state.step_focus(1).expect("row");
        assert_eq!(harness.state.scroll_to.as_deref(), Some(id.as_str()));

        // Inspector-width repaint after the resize consumes the one-shot
        // scroll request exactly once.
        let _ = harness.paint(528.0, 600.0);
        assert_eq!(harness.state.scroll_to, None);
        assert_eq!(harness.state.focused.as_deref(), Some(id.as_str()));
    }

    fn press(
        state: &mut StartupUiState,
        elevated: bool,
        key: egui::Key,
        modifiers: egui::Modifiers,
    ) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |_ui| handle_keys(state, &ctx, elevated));
    }

    #[test]
    fn keyboard_space_selects_and_delete_confirms_only_permitted_rows() {
        let mut state = state();
        let entries = state.listing.clone().expect("listing").entries;

        // Name ascending puts "Adobe Update" (machine, disabled) first.
        press(
            &mut state,
            false,
            egui::Key::ArrowDown,
            egui::Modifiers::NONE,
        );
        let first = state.focused.clone().expect("Down focuses the first row");
        assert_eq!(first, entries[3].id);

        // Space is selection only: it must not send any worker command.
        press(&mut state, false, egui::Key::Space, egui::Modifiers::NONE);
        assert!(state.selection.contains(&first));
        assert!(state.delete_targets.is_empty(), "Space never arms a delete");

        // Delete on a machine-wide row an unelevated RBU cannot touch is a no-op.
        press(&mut state, false, egui::Key::Delete, egui::Modifiers::NONE);
        assert!(
            state.delete_targets.is_empty(),
            "Delete must not confirm rows this run may not remove"
        );

        // Walk to the user row and select it: now Delete arms exactly one row.
        press(
            &mut state,
            false,
            egui::Key::ArrowDown,
            egui::Modifiers::NONE,
        );
        press(
            &mut state,
            false,
            egui::Key::ArrowDown,
            egui::Modifiers::NONE,
        );
        let spotify = state.focused.clone().expect("a focused user row");
        assert_ne!(spotify, first);
        press(&mut state, false, egui::Key::Space, egui::Modifiers::NONE);
        press(&mut state, false, egui::Key::Delete, egui::Modifiers::NONE);
        assert!(
            state.delete_targets.contains(&spotify),
            "the permitted row is confirmed"
        );
        assert!(
            !state.delete_targets.contains(&first),
            "the machine-wide row stays out of the confirmation"
        );
    }

    #[test]
    fn refresh_prunes_stale_delete_confirmation_targets() {
        let mut state = state();
        let ids = select_first(&mut state, 2);
        state.delete_targets = ids.clone();

        // The first target vanishes mid-confirmation: only the second remains.
        let mut refreshed = listing();
        refreshed.entries.remove(0);
        state.set_listing(refreshed);
        assert_eq!(
            state.delete_targets,
            vec![ids[1].clone()],
            "the vanished target is gone and the survivor stays"
        );

        // An empty refresh removes every target, dismissing the dialog.
        state.set_listing(StartupListing::default());
        assert!(state.delete_targets.is_empty());
    }

    #[test]
    fn confirm_prunes_stale_targets_defensively_without_sending() {
        let mut state = state();
        let ids = select_first(&mut state, 2);
        // Bypass `set_listing` pruning, as a mutation elsewhere would.
        state.delete_targets = vec![ids[0].clone(), "run:gone".to_owned(), ids[1].clone()];
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let (commands, sent) = mpsc::channel();
        let _ = ctx.run_ui(egui::RawInput::default(), |_ui| {
            show_delete_confirm(&ctx, &mut state, &commands);
        });
        assert_eq!(state.delete_targets, vec![ids[0].clone(), ids[1].clone()]);
        assert!(
            sent.try_iter().collect::<Vec<_>>().is_empty(),
            "pruning alone sends no delete command"
        );

        // All stale: the confirm early-returns with no targets left.
        state.delete_targets = vec!["run:gone".to_owned()];
        let _ = ctx.run_ui(egui::RawInput::default(), |_ui| {
            show_delete_confirm(&ctx, &mut state, &commands);
        });
        assert!(state.delete_targets.is_empty());
    }

    #[test]
    fn confirmation_enter_never_deletes_and_escape_waits_while_busy() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut state = state();
        let ids = select_first(&mut state, 2);
        state.delete_targets = ids.clone();
        let (commands, sent) = mpsc::channel();
        for _ in 0..3 {
            let _ = paint_confirm(&ctx, &mut state, &commands, Vec::new());
        }
        let enter = vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }];
        let _ = paint_confirm(&ctx, &mut state, &commands, enter);
        assert!(
            sent.try_iter().collect::<Vec<_>>().is_empty(),
            "Enter must never send DeleteStartupBatch"
        );
        assert_eq!(state.delete_targets, ids);

        state.busy = true;
        let escape = vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }];
        let _ = paint_confirm(&ctx, &mut state, &commands, escape.clone());
        assert_eq!(
            state.delete_targets, ids,
            "Esc must not clear the targets while the batch is busy"
        );

        state.busy = false;
        let _ = paint_confirm(&ctx, &mut state, &commands, escape);
        assert!(
            state.delete_targets.is_empty(),
            "Esc dismisses the confirmation when idle"
        );
        assert!(sent.try_iter().collect::<Vec<_>>().is_empty());
    }

    fn paint_confirm(
        ctx: &egui::Context,
        state: &mut StartupUiState,
        commands: &Sender<GuiCommand>,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(960.0, 600.0),
                )),
                events,
                ..Default::default()
            },
            |_ui| show_delete_confirm(ctx, state, commands),
        )
    }

    fn click_delete_confirm(
        ctx: &egui::Context,
        state: &mut StartupUiState,
        commands: &Sender<GuiCommand>,
        label: &str,
    ) {
        // The modal area settles over the first frames; paint a few warm-up
        // frames (as the table harness does) before looking for the button.
        let mut output = paint_confirm(ctx, state, commands, Vec::new());
        for _ in 0..3 {
            output = paint_confirm(ctx, state, commands, Vec::new());
        }
        let painted = crate::test_support::texts(&output.shapes);
        let position = painted
            .iter()
            .filter(|(text, _)| text == label)
            .map(|(_, rect)| rect.center())
            .next()
            .unwrap_or_else(|| {
                panic!(
                    "the confirmation paints {label:?}; it paints: {:?}",
                    painted
                        .iter()
                        .map(|(text, _)| text.as_str())
                        .collect::<Vec<_>>()
                )
            });
        paint_confirm(
            ctx,
            state,
            commands,
            vec![egui::Event::PointerMoved(position)],
        );
        for pressed in [true, false] {
            paint_confirm(
                ctx,
                state,
                commands,
                vec![egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    }

    #[test]
    fn confirming_delete_sends_one_batch_command_with_all_targets() {
        let mut state = state();
        let ids = select_first(&mut state, 2);
        state.delete_targets = ids.clone();
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let (commands, sent) = mpsc::channel();
        click_delete_confirm(&ctx, &mut state, &commands, "Remove 2");
        let sent_commands: Vec<GuiCommand> = sent.try_iter().collect();
        match sent_commands.as_slice() {
            [GuiCommand::DeleteStartupBatch { entries }] => {
                let sent_ids: Vec<_> = entries.iter().map(|entry| entry.id.clone()).collect();
                assert_eq!(
                    sent_ids, ids,
                    "one batch command covers every confirmed target"
                );
            }
            _ => panic!("confirming delete sends exactly one batch command"),
        }
        assert!(state.busy && state.batch_pending);
        assert!(state.delete_targets.is_empty());
        assert!(state.error.is_none());
    }

    #[test]
    fn confirming_delete_with_a_disconnected_worker_resets_busy_and_sets_error() {
        let mut state = state();
        let ids = select_first(&mut state, 2);
        state.delete_targets = ids;
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let (commands, sent) = mpsc::channel();
        drop(sent);
        click_delete_confirm(&ctx, &mut state, &commands, "Remove 2");
        assert!(!state.busy);
        assert!(!state.batch_pending);
        assert!(state.delete_targets.is_empty());
        let error = state.error.as_ref().expect("the failure is shown");
        assert!(error.contains("engine worker"), "{error}");
    }

    #[test]
    fn delete_confirmation_uses_the_shared_modal_chrome() {
        let mut state = state();
        let ids = select_first(&mut state, 2);
        state.delete_targets = ids;
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        // A modal fades in over `animation_time`; headless frames have no
        // clock, so disable the animation or the scrim alpha is partial.
        let active = ctx.theme();
        let mut style = (*ctx.style_of(active)).clone();
        style.animation_time = 0.0;
        ctx.set_style_of(active, style);
        let (commands, _sent) = mpsc::channel();
        let mut output = paint_confirm(&ctx, &mut state, &commands, Vec::new());
        for _ in 0..3 {
            output = paint_confirm(&ctx, &mut state, &commands, Vec::new());
        }
        let shapes = output.shapes;
        assert!(
            shapes.iter().any(|clipped| matches!(
                &clipped.shape,
                egui::Shape::Rect(rect)
                    if rect.fill == egui::Color32::from_black_alpha(128)
            )),
            "the confirmation modal uses the shared 128-alpha backdrop"
        );
        let hairlines = crate::test_support::hairline_rects(&shapes);
        assert!(
            !hairlines.is_empty(),
            "the confirmation footer sits above an opaque hairline"
        );
        for (rect, color) in hairlines {
            assert!(
                crate::test_support::is_opaque(color),
                "translucent confirmation hairline {color:?} at {rect:?}"
            );
        }
        let title = crate::test_support::texts(&shapes)
            .into_iter()
            .find(|(text, _)| text == "Remove 2 startup entries?")
            .expect("confirmation title painted");
        assert!(
            title.1.height() > 16.0,
            "confirmation title is 16px, {:.1}px tall",
            title.1.height()
        );
    }

    fn painted_pills_for_label(
        shapes: &[egui::epaint::ClippedShape],
        label: &str,
    ) -> Vec<(egui::Rect, theme::PillColors)> {
        let mut pills = Vec::new();
        for clipped in shapes {
            let egui::Shape::Text(text) = &clipped.shape else {
                continue;
            };
            if text.galley.text() != label {
                continue;
            }
            let text_rect = egui::Rect::from_min_size(text.pos, text.galley.size());
            let Some(rect) = shapes.iter().find_map(|candidate| match &candidate.shape {
                egui::Shape::Rect(rect)
                    if rect.corner_radius.nw == 9
                        && (rect.rect.height() - 20.0).abs() < 0.1
                        && rect.fill != egui::Color32::TRANSPARENT
                        && rect.rect.contains(text_rect.center()) =>
                {
                    Some(rect.rect)
                }
                _ => None,
            }) else {
                continue;
            };
            let fill = shapes
                .iter()
                .find_map(|candidate| match &candidate.shape {
                    egui::Shape::Rect(shape) if shape.rect == rect && shape.stroke.width == 0.0 => {
                        Some(shape.fill)
                    }
                    _ => None,
                })
                .unwrap_or(egui::Color32::TRANSPARENT);
            let border = shapes
                .iter()
                .find_map(|candidate| match &candidate.shape {
                    egui::Shape::Rect(shape)
                        if shape.rect == rect
                            && (shape.stroke.width - 1.0).abs() < f32::EPSILON =>
                    {
                        Some(shape.stroke.color)
                    }
                    _ => None,
                })
                .unwrap_or(egui::Color32::TRANSPARENT);
            let color = text
                .galley
                .job
                .sections
                .first()
                .map(|section| section.format.color)
                .unwrap_or(text.fallback_color);
            pills.push((
                rect,
                theme::PillColors {
                    fill,
                    border,
                    text: color,
                },
            ));
        }
        pills
    }

    fn clean_listing() -> StartupListing {
        let exe = std::env::current_exe().expect("current exe");
        let command = format!("\"{}\" --autostart", exe.display());
        let entries = [
            ("Present", StartupSource::Run, StartupScope::User, true),
            (
                "Present Task",
                StartupSource::ScheduledTask,
                StartupScope::Machine,
                false,
            ),
        ]
        .into_iter()
        .map(|(name, source, scope, enabled)| {
            StartupEntry::new(
                name,
                command.clone(),
                source,
                scope,
                enabled,
                format!("{}:{}", source.tag(), name),
            )
        })
        .collect();
        StartupListing {
            entries,
            failures: Vec::new(),
        }
    }

    #[test]
    fn startup_sidebar_renders_all_sections_without_clipping_in_both_themes() {
        for theme_setting in [ThemeSetting::Light, ThemeSetting::Dark] {
            for (width, height) in [(1280.0, 800.0), (960.0, 600.0)] {
                let mut harness = Harness::new(state(), theme_setting, false);
                let painted = harness.paint_shell(width, height);
                assert!(
                    painted.escaped.is_empty(),
                    "{theme_setting:?} {width}x{height} escaped: {:?}",
                    painted.escaped
                );
                assert!(
                    painted.clipped.is_empty(),
                    "{theme_setting:?} {width}x{height} clipped: {:?}",
                    painted.clipped
                );
                for expected in [
                    "Search startup entries…",
                    "STATUS",
                    "SCOPE",
                    "SOURCES",
                    "COLOR LEGEND",
                    "Enabled 2",
                    "Disabled 2",
                    "Warnings 4",
                    "User 2",
                    "Machine 2",
                    "Run",
                    "RunOnce",
                    "Folder",
                    "Task",
                ] {
                    assert!(
                        painted.labels.iter().any(|label| label == expected),
                        "{theme_setting:?} {width}x{height}: missing {expected:?}: {:?}",
                        painted.labels
                    );
                }
                assert_eq!(
                    painted
                        .labels
                        .iter()
                        .filter(|label| *label == "Only")
                        .count(),
                    4,
                    "{theme_setting:?} {width}x{height}: one Only action per source row"
                );
                assert_eq!(painted.rows, 4);
                assert!(!painted
                    .labels
                    .iter()
                    .any(|label| label == "Clear filters (0)"));
            }
        }

        // With every filter group active, Clear filters and the active pills
        // still fit at the minimum viewport.
        for theme_setting in [ThemeSetting::Light, ThemeSetting::Dark] {
            let mut state = state();
            state.filters.enabled = Some(true);
            state.filters.warnings_only = true;
            state.filters.scope = Some(StartupScope::User);
            state.filters.only_source(StartupSource::Run);
            let mut harness = Harness::new(state, theme_setting, false);
            let painted = harness.paint_shell(960.0, 600.0);
            assert!(painted.escaped.is_empty(), "{:?}", painted.escaped);
            assert!(painted.clipped.is_empty(), "{:?}", painted.clipped);
            assert!(
                painted
                    .labels
                    .iter()
                    .any(|label| label == "Clear filters (4)"),
                "{theme_setting:?}: Clear filters count missing: {:?}",
                painted.labels
            );
        }
    }

    #[test]
    fn startup_active_filter_chips_remove_filters_and_stay_visible_when_sidebar_collapsed() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        harness.state.filters.enabled = Some(true);
        harness.state.filters.only_source(StartupSource::Run);
        let painted = harness.paint_shell(960.0, 600.0);
        for expected in [
            "Active filters",
            "Enabled  ×",
            "Source: Run  ×",
            "Clear all",
        ] {
            assert!(
                painted.labels.iter().any(|label| label == expected),
                "missing pinned startup chip {expected:?}: {:?}",
                painted.labels
            );
        }
        assert!(painted.escaped.is_empty(), "{:?}", painted.escaped);
        assert!(painted.clipped.is_empty(), "{:?}", painted.clipped);

        harness.sidebar_collapsed = true;
        let collapsed = harness.paint_shell(960.0, 600.0);
        assert!(collapsed
            .labels
            .iter()
            .any(|label| label == "Active filters"));
        assert!(collapsed.labels.iter().any(|label| label == "Enabled  ×"));
        assert!(!collapsed.labels.iter().any(|label| label == "STATUS"));

        harness.click_shell("Enabled  ×", 0, 960.0, 600.0);
        assert_eq!(harness.state.filters.enabled, None);
        assert!(harness.state.filters.source_is_only(StartupSource::Run));
        let after_chip = harness.paint_shell(960.0, 600.0);
        assert!(!after_chip.labels.iter().any(|label| label == "Enabled  ×"));
        assert!(after_chip
            .labels
            .iter()
            .any(|label| label == "Source: Run  ×"));

        harness.click_shell("Clear all", 0, 960.0, 600.0);
        assert_eq!(harness.state.filters, StartupFilters::default());
        let cleared = harness.paint_shell(960.0, 600.0);
        assert!(!cleared.labels.iter().any(|label| label == "Active filters"));
        assert_eq!(harness.state.row_count(), 4);
    }

    #[test]
    fn startup_sidebar_only_scope_status_and_clear_filters_drive_the_table() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        let _ = harness.paint_shell(960.0, 600.0);
        assert_eq!(harness.state.row_count(), 4);

        harness.click_shell("Only", 0, 960.0, 600.0);
        assert!(harness.state.filters.source_is_only(StartupSource::Run));
        let _ = harness.paint_shell(960.0, 600.0);
        assert_eq!(harness.state.row_count(), 1, "Only Run keeps one row");

        harness.click_shell("Only", 0, 960.0, 600.0);
        assert_eq!(harness.state.filters.sources, 0);
        let _ = harness.paint_shell(960.0, 600.0);
        assert_eq!(harness.state.row_count(), 4);

        harness.click_shell("Enabled 2", 0, 960.0, 600.0);
        assert_eq!(harness.state.filters.enabled, Some(true));
        let filtered = harness.paint_shell(960.0, 600.0);
        assert_eq!(harness.state.row_count(), 2);
        assert!(filtered
            .labels
            .iter()
            .any(|label| label == "Clear filters (1)"));

        harness.click_shell("Clear filters (1)", 0, 960.0, 600.0);
        assert_eq!(harness.state.filters, StartupFilters::default());
        let _ = harness.paint_shell(960.0, 600.0);
        assert_eq!(harness.state.row_count(), 4);
    }

    #[test]
    fn active_scope_marks_the_selected_pill_and_dims_the_excluded_one() {
        for theme_setting in [ThemeSetting::Light, ThemeSetting::Dark] {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let mut harness = Harness::new(state(), theme_setting, false);
            harness.state.filters.scope = Some(StartupScope::User);
            let painted = harness.paint_shell(960.0, 600.0);

            let user = painted_pills_for_label(&painted.shapes, "User 2")
                .into_iter()
                .find(|(rect, _)| rect.center().x < crate::state::settings::SIDEBAR_WIDTH_DEFAULT)
                .expect("sidebar User scope pill");
            assert_eq!(
                user.1,
                tokens.startup_scope_pill(StartupScope::User),
                "{theme_setting:?}: active scope pill must use its bright token triplet"
            );
            let user_checks = painted
                .shapes
                .iter()
                .filter(|clipped| match &clipped.shape {
                    egui::Shape::LineSegment { points, stroke }
                        if stroke.color == user.1.text && (stroke.width - 1.4).abs() < 0.01 =>
                    {
                        user.0.contains(points[0]) && user.0.contains(points[1])
                    }
                    _ => false,
                })
                .count();
            assert!(
                user_checks >= 2,
                "{theme_setting:?}: active scope pill lacks its check indicator"
            );

            let machine = painted_pills_for_label(&painted.shapes, "Machine 2")
                .into_iter()
                .find(|(rect, _)| rect.center().x < crate::state::settings::SIDEBAR_WIDTH_DEFAULT)
                .expect("sidebar Machine scope pill");
            assert_eq!(
                machine.1,
                theme::PillColors {
                    fill: tokens.surface_subtle,
                    border: tokens.border,
                    text: tokens.text_faint,
                },
                "{theme_setting:?}: excluded scope pill must be visibly muted"
            );

            harness.click_shell("User 2", 0, 960.0, 600.0);
            assert_eq!(
                harness.state.filters.scope, None,
                "{theme_setting:?}: clicking the active scope must clear it"
            );
        }
    }

    #[test]
    fn startup_sidebar_collapse_toggle_collapses_and_restores_the_panel() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        let expanded = harness.paint_shell(960.0, 600.0);
        assert!(expanded.labels.iter().any(|label| label == "STATUS"));
        assert!(!harness.sidebar_collapsed);

        // The 28x28 toggle is the first control of the central action bar.
        let sidebar = crate::state::settings::SIDEBAR_WIDTH_DEFAULT;
        let toggle = egui::pos2(sidebar + 12.0 + 14.0, 10.0 + 14.0);
        harness.click_shell_at(toggle, 960.0, 600.0);
        assert!(harness.sidebar_collapsed, "clicking the toggle collapses");
        let collapsed = harness.paint_shell(960.0, 600.0);
        assert!(!collapsed.labels.iter().any(|label| label == "STATUS"));
        assert!(!collapsed
            .labels
            .iter()
            .any(|label| label == "Search startup entries…"));
        assert!(collapsed.labels.iter().any(|label| label == "Rescan"));
        assert!(collapsed.escaped.is_empty(), "{:?}", collapsed.escaped);
        assert!(collapsed.clipped.is_empty(), "{:?}", collapsed.clipped);

        harness.click_shell_at(egui::pos2(12.0 + 14.0, 10.0 + 14.0), 960.0, 600.0);
        assert!(!harness.sidebar_collapsed, "clicking again expands");
        let restored = harness.paint_shell(960.0, 600.0);
        assert!(restored.labels.iter().any(|label| label == "STATUS"));
        assert!(restored.clipped.is_empty(), "{:?}", restored.clipped);
    }

    #[test]
    fn startup_sidebar_and_table_pills_resolve_identical_triplets_in_both_themes() {
        for theme_setting in [ThemeSetting::Light, ThemeSetting::Dark] {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let mut harness = Harness::new(state(), theme_setting, false);
            let painted = harness.paint_shell(960.0, 600.0);
            for source in crate::state::startup::STARTUP_SOURCES {
                let label = crate::state::startup::source_label(source);
                let pills = painted_pills_for_label(&painted.shapes, label);
                let (sidebar, table): (Vec<_>, Vec<_>) =
                    pills.into_iter().partition(|(rect, _)| {
                        rect.center().x < crate::state::settings::SIDEBAR_WIDTH_DEFAULT
                    });
                assert_eq!(sidebar.len(), 1, "{theme_setting:?} sidebar {label}");
                assert_eq!(table.len(), 1, "{theme_setting:?} table {label}");
                let expected = tokens.startup_source_pill(source);
                assert_eq!(
                    sidebar[0].1, expected,
                    "{theme_setting:?} sidebar {label} Source triplet"
                );
                assert_eq!(
                    table[0].1, expected,
                    "{theme_setting:?} table {label} Source triplet"
                );
                assert_eq!(sidebar[0].1, table[0].1);
            }

            for (scope, active_tokens) in [
                (StartupScope::User, Some(StartupScope::User)),
                (StartupScope::Machine, Some(StartupScope::Machine)),
            ] {
                harness.state.filters.scope = active_tokens;
                let painted = harness.paint_shell(960.0, 600.0);
                let label = crate::state::startup::scope_label(scope);
                // The sidebar pill includes its live count; the table pill is
                // the bare scope label. They must still resolve the same triplet.
                let pills = painted_pills_for_label(&painted.shapes, &format!("{label} 2"));
                let (sidebar, _): (Vec<_>, Vec<_>) = pills.into_iter().partition(|(rect, _)| {
                    rect.center().x < crate::state::settings::SIDEBAR_WIDTH_DEFAULT
                });
                let table = painted_pills_for_label(&painted.shapes, label);
                assert_eq!(sidebar.len(), 1, "{theme_setting:?} sidebar {label}");
                assert!(
                    table.len() >= 2,
                    "{theme_setting:?} table {label} pills: {}",
                    table.len()
                );
                let expected = tokens.startup_scope_pill(scope);
                assert_eq!(
                    sidebar[0].1, expected,
                    "{theme_setting:?} active sidebar {label} Scope triplet"
                );
                for (_, pill) in &table {
                    assert_eq!(
                        *pill, expected,
                        "{theme_setting:?} table {label} Scope triplet"
                    );
                    assert_eq!(sidebar[0].1, *pill);
                }
            }
        }
    }

    #[test]
    fn startup_warnings_banner_renders_full_width_and_hides_when_empty() {
        for theme_setting in [ThemeSetting::Light, ThemeSetting::Dark] {
            let dark = theme_setting == ThemeSetting::Dark;
            let tokens = theme::tokens_for(dark);

            let mut clean_state = StartupUiState::default();
            clean_state.set_listing(clean_listing());
            assert_eq!(clean_state.warning_count(), 0);
            let mut clean_harness = Harness::new(clean_state, theme_setting, false);
            let clean = clean_harness.paint_shell(960.0, 600.0);
            assert!(
                !clean
                    .labels
                    .iter()
                    .any(|label| label.starts_with("Startup warnings")),
                "{theme_setting:?}: clean listing must hide the banner"
            );
            assert!(
                !clean
                    .labels
                    .iter()
                    .any(|label| label.starts_with("Warnings ")),
                "{theme_setting:?}: clean listing must hide the Warnings quick filter"
            );

            let mut listing = clean_listing();
            listing.failures.push(StartupFailure {
                source: StartupSource::Run,
                message: "Denied".to_owned(),
            });
            listing.failures.push(StartupFailure {
                source: StartupSource::ScheduledTask,
                message: "Timed out".to_owned(),
            });
            let mut warn_state = StartupUiState::default();
            warn_state.set_listing(listing);
            let mut warn_harness = Harness::new(warn_state, theme_setting, false);
            let painted = warn_harness.paint_shell(960.0, 600.0);
            assert!(painted.escaped.is_empty(), "{:?}", painted.escaped);
            assert!(painted.clipped.is_empty(), "{:?}", painted.clipped);
            let title = crate::test_support::texts(&painted.shapes)
                .into_iter()
                .find(|(label, _)| label == "Startup warnings (2)")
                .expect("warnings banner title paints")
                .1;
            let banner = painted
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == tokens.warning_soft
                            && rect.stroke.color == tokens.warning_border
                            && (rect.stroke.width - 1.0).abs() < f32::EPSILON
                            && rect.rect.width() > 300.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("full-width warning surface paints");
            assert!(
                banner.width() > 960.0 - 240.0 - 60.0,
                "{theme_setting:?}: banner must span the right pane: {banner:?}"
            );
            assert!(
                banner.left() > 240.0,
                "{theme_setting:?}: banner must sit inside the right pane: {banner:?}"
            );
            let name_header = crate::test_support::texts(&painted.shapes)
                .into_iter()
                .find(|(label, _)| label == "Name")
                .expect("table header paints")
                .1;
            assert!(
                banner.bottom() < name_header.top() + 1.0,
                "{theme_setting:?}: banner must sit above the table card: {banner:?} vs {name_header:?}"
            );
            assert!(title.top() > banner.top() && title.bottom() < banner.bottom());

            warn_harness.click_shell("Startup warnings (2)", 0, 960.0, 600.0);
            let expanded = warn_harness.paint_shell(960.0, 600.0);
            assert!(
                expanded.labels.iter().any(|label| label == "Run: Denied"),
                "{theme_setting:?}: warning details expand: {:?}",
                expanded.labels
            );
            assert!(
                expanded
                    .labels
                    .iter()
                    .any(|label| label == "Scheduled task: Timed out"),
                "{theme_setting:?}: second warning detail expands"
            );
        }
    }
}

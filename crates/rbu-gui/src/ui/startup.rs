use std::sync::mpsc::Sender;

// Imports are the shared prelude for `chrome`, `table`, and `confirm`: each
// panel module starts with `use super::*;` so the three see one vocabulary.
use egui::{
    Align, Context, CornerRadius, Key, Layout, Margin, Modifiers, Rect, RichText, Sense, Ui, Vec2,
};
use egui_extras::{Column, TableBuilder};
use rbu_core::{StartupEntry, StartupListing, StartupScope, StartupSource};

use crate::state::startup::{
    plan_bulk, retain_present_delete_targets, scope_label, source_label, BulkAction, BulkPlan,
    StartupFilters, StartupSelection, StartupSort, StartupSortColumn, StartupView,
};
use crate::state::view_model::AppListModel;
use crate::theme;
use crate::ui::toolbar::search_field;
use crate::ui::{
    danger_button, fluent_checkbox, ghost_button, neutral_toggle_chip, notice, secondary_button,
    sort_chevron, startup_icon, Tone,
};
use crate::worker::icons::{IconCache, IconRequest};
use crate::worker::GuiCommand;

/// Row cell height. `egui_extras` adds `item_spacing.y`, which the table scope
/// zeroes, so this is the exact 34px pitch the Applications table uses.
mod chrome;
mod confirm;
pub(crate) mod inspector;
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
const NAME_MIN: f32 = 180.0;
const COMMAND_MIN: f32 = 220.0;
/// Command is user-resizable but capped so it never crushes App names.
const COMMAND_MAX: f32 = 320.0;
/// Owning application, shown when a startup command resolves into an install.
const APP_MIN: f32 = 96.0;
const SOURCE_MIN: f32 = 72.0;
const SCOPE_MIN: f32 = 82.0;
const STATUS_MIN: f32 = 96.0;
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
}

impl StartupUiState {
    /// Installs a freshly loaded listing and invalidates the cached row order.
    pub fn set_listing(&mut self, listing: StartupListing) {
        // A refresh can drop entries a pending delete confirmation covers:
        // prune stale ids so counts, labels and commands only ever name
        // entries still in the listing (empty prunes to a dismissed dialog).
        retain_present_delete_targets(&mut self.delete_targets, &listing.entries);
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
        self.view
            .sync(self.revision, entries, &self.query, self.filters, self.sort);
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
    let bar = chrome::toolbar(ui, state, &plan, owner.map(|app| app.display_name.as_str()));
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

    ui.add_space(6.0);
    if let Some(error) = &state.error {
        notice(ui, Tone::Danger, error);
        ui.add_space(8.0);
    }

    let Some(total) = state.listing.as_ref().map(|listing| listing.entries.len()) else {
        chrome::loading_card(ui, &tokens);
        return;
    };
    let has_warnings = state
        .listing
        .as_ref()
        .is_some_and(|listing| !listing.failures.is_empty());
    if has_warnings {
        if let Some(listing) = state.listing.as_ref() {
            chrome::warnings(ui, listing, &tokens);
        }
        ui.add_space(8.0);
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
}

#[cfg(test)]
mod tests {
    use super::{
        handle_keys, show, show_delete_confirm, StartupAction, StartupContext, StartupUiState,
        COMMAND_MAX, COMMAND_MIN, MIN_TABLE_WIDTH, NAME_MIN,
    };
    use crate::state::settings::ThemeSetting;
    use crate::state::startup::{StartupFilters, StartupSort, StartupSortColumn};
    use crate::state::view_model::AppListModel;
    use crate::theme;
    use crate::worker::icons::{IconCache, IconRequest};
    use crate::worker::GuiCommand;
    use rbu_core::{
        AppEntry, AppSource, StartupEntry, StartupListing, StartupScope, StartupSource,
    };
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Receiver, Sender};

    /// Central panel inner width at the 960px minimum window (two 12px margins).
    const NARROWEST: f32 = 960.0 - 24.0;

    fn listing() -> StartupListing {
        let rows = [
            (
                "Spotify",
                r#""C:\Users\Example\AppData\Roaming\Spotify\Spotify.exe" --autostart"#,
                StartupSource::Run,
                StartupScope::User,
                true,
            ),
            (
                "OneDrive",
                r#""C:\Program Files\Microsoft OneDrive\OneDrive.exe" /background"#,
                StartupSource::RunOnce,
                StartupScope::Machine,
                true,
            ),
            (
                "Teams",
                r#""C:\Program Files\Teams\Update.exe" --processStart Teams.exe"#,
                StartupSource::StartupFolder,
                StartupScope::User,
                false,
            ),
            (
                // Unquoted path with spaces: the tokenizer must not split it.
                "Adobe Update",
                r#"C:\Program Files (x86)\Common Files\Adobe\ARM\1.0\AdobeARM.exe"#,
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
        spotify.install_location = Some(PathBuf::from(r"C:\Users\Example\AppData\Roaming\Spotify"));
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
    }

    impl Harness {
        fn new(state: StartupUiState, theme_setting: ThemeSetting, elevated: bool) -> Self {
            let ctx = egui::Context::default();
            theme::install_fonts(&ctx);
            let mut applied_theme = None;
            let mut applied_dark = None;
            theme::apply(&ctx, theme_setting, &mut applied_theme, &mut applied_dark);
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
                        };
                        show(ui, state, &mut context, actions);
                    });
            })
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

        /// Drags the separator immediately before `next_header` by `delta` px.
        fn drag_header_boundary(&mut self, next_header: &str, delta: f32, width: f32, height: f32) {
            let painted = self.paint(width, height);
            let header = crate::test_support::texts(&painted.shapes)
                .into_iter()
                .find(|(text, _)| text == next_header)
                .map(|(_, rect)| rect)
                .unwrap_or_else(|| panic!("the table paints the {next_header:?} header"));
            // Locate the resize handle by its hover cursor: the painted text
            // origin includes cell padding, and sort-header padding differs
            // between the plain and button headers.
            let y = header.center().y;
            let separator = (1..=24)
                .map(|offset| header.left() - offset as f32)
                .find(|&x| {
                    let output = self.run(
                        vec![egui::Event::PointerMoved(egui::pos2(x, y))],
                        width,
                        height,
                    );
                    output.platform_output.cursor_icon == egui::CursorIcon::ResizeColumn
                })
                .unwrap_or_else(|| panic!("no resize handle before {next_header:?}"));
            let start = egui::pos2(separator, y);
            let end = egui::pos2(start.x + delta, start.y);
            let _ = self.run(vec![egui::Event::PointerMoved(start)], width, height);
            let _ = self.run(
                vec![egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
                width,
                height,
            );
            let _ = self.run(vec![egui::Event::PointerMoved(end)], width, height);
            let _ = self.run(vec![egui::Event::PointerMoved(end)], width, height);
            let _ = self.run(
                vec![egui::Event::PointerButton {
                    pos: end,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                width,
                height,
            );
            let _ = self.paint(width, height);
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
        entry.launch_path = Some(r"C:\Users\Example\AppData\Roaming\Spotify\Spotify.exe".into());
        let app_path = entry.launch_path.clone();
        entry.launch_path = Some(r"C:\Users\Example\AppData\Roaming\Spotify\pwsh.exe".into());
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
    fn the_command_bar_wraps_at_960_and_collapses_to_one_row_when_wide() {
        // At 960 the bar is two rows: the search field and the right-hand
        // commands above, the chip groups below.
        let narrow = painted(960.0, 600.0, ThemeSetting::Light, state());
        let search = text_tops(&narrow.shapes, "Search startup entries…");
        let chips = text_tops(&narrow.shapes, "Enabled");
        assert!(!search.is_empty() && !chips.is_empty());
        assert!(
            chips[0] > search[0] + 20.0,
            "the chip row must wrap below the search field"
        );
        assert!(narrow.escaped.is_empty(), "{:?}", narrow.escaped);
        assert!(narrow.clipped.is_empty(), "{:?}", narrow.clipped);

        // At the shared worst-case threshold, the chips sit beside the field.
        // The harness applies a 24px horizontal frame margin, so add it back to
        // give the toolbar exactly the shared single-row threshold.
        let wide = painted(
            crate::ui::toolbar::SINGLE_ROW_WIDTH + 24.0,
            600.0,
            ThemeSetting::Light,
            state(),
        );
        let search = text_tops(&wide.shapes, "Search startup entries…");
        let chips = text_tops(&wide.shapes, "Enabled");
        assert!(
            (chips[0] - search[0]).abs() < 6.0,
            "the wide bar must stay on one row"
        );
        assert!(wide.escaped.is_empty(), "{:?}", wide.escaped);
        assert!(wide.clipped.is_empty(), "{:?}", wide.clipped);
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
    fn name_column_grows_with_the_window_while_command_stays_capped() {
        // One harness, so the resize reflow sees the width change the way a
        // live window resize does instead of building a fresh table.
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        let narrow = harness.paint(960.0, 600.0);
        let wide = harness.paint(1400.0, 600.0);
        let narrow_name =
            header_left(&narrow.shapes, "Command") - header_left(&narrow.shapes, "Name");
        let wide_name = header_left(&wide.shapes, "Command") - header_left(&wide.shapes, "Name");
        assert!(
            wide_name > narrow_name + 100.0,
            "Name must take the leftover width: {narrow_name:.1} vs {wide_name:.1}"
        );
        let narrow_command =
            header_left(&narrow.shapes, "App") - header_left(&narrow.shapes, "Command");
        let wide_command = header_left(&wide.shapes, "App") - header_left(&wide.shapes, "Command");
        assert!(
            wide_command <= COMMAND_MAX + 2.0,
            "Command must stay capped at {COMMAND_MAX}px: {wide_command:.1}"
        );
        assert!(
            wide_command >= COMMAND_MIN - 2.0 && narrow_command >= COMMAND_MIN - 2.0,
            "Command keeps its {COMMAND_MIN}px minimum: {narrow_command:.1} / {wide_command:.1}"
        );
        assert!(narrow.escaped.is_empty(), "{:?}", narrow.escaped);
        assert!(wide.escaped.is_empty(), "{:?}", wide.escaped);
    }

    #[test]
    fn user_resized_column_survives_a_window_width_change() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        let initial = harness.paint(1400.0, 600.0);
        let default_width =
            header_left(&initial.shapes, "Source") - header_left(&initial.shapes, "App");

        harness.drag_header_boundary("Source", 70.0, 1400.0, 600.0);
        let dragged = harness.paint(1400.0, 600.0);
        let dragged_width =
            header_left(&dragged.shapes, "Source") - header_left(&dragged.shapes, "App");
        assert!(
            dragged_width > default_width + 40.0,
            "the App column should follow the drag: {default_width:.1} -> {dragged_width:.1}"
        );

        // Shrinking the same table must keep the user's width instead of
        // resetting it to the DESIGN.md defaults.
        let narrow = harness.paint(960.0, 600.0);
        let preserved_width =
            header_left(&narrow.shapes, "Source") - header_left(&narrow.shapes, "App");
        assert!(
            preserved_width > default_width + 40.0,
            "resizing reset the dragged App column: {default_width:.1} -> {preserved_width:.1}"
        );
        assert!(narrow.escaped.is_empty(), "{:?}", narrow.escaped);
        assert!(narrow.clipped.is_empty(), "{:?}", narrow.clipped);
        assert!(narrow.labels.iter().any(|label| label == "Command"));
    }

    #[test]
    fn oversized_drag_clamps_at_the_narrow_table_edge() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        let _ = harness.paint(1400.0, 600.0);
        harness.drag_header_boundary("Source", 900.0, 1400.0, 600.0);
        let narrow = harness.paint(960.0, 600.0);
        assert!(narrow.escaped.is_empty(), "{:?}", narrow.escaped);
        assert!(narrow.clipped.is_empty(), "{:?}", narrow.clipped);
        assert!(
            narrow.labels.iter().any(|label| label == "Command"),
            "Command must stay visible after an oversized column drag: {:?}",
            narrow.labels
        );
    }

    #[test]
    fn dragging_command_wide_stays_capped_and_cannot_starve_name() {
        let mut harness = Harness::new(state(), ThemeSetting::Light, false);
        let _ = harness.paint(1400.0, 600.0);
        // Dragging the Command/App boundary widens Command; the column cap
        // must stop it before it can crush the Name remainder.
        harness.drag_header_boundary("App", 900.0, 1400.0, 600.0);
        let painted = harness.paint(1400.0, 600.0);
        assert!(painted.escaped.is_empty(), "{:?}", painted.escaped);
        assert!(painted.clipped.is_empty(), "{:?}", painted.clipped);
        assert!(
            painted.labels.iter().any(|label| label == "Command"),
            "Command must survive a wide drag: {:?}",
            painted.labels
        );
        let command_width =
            header_left(&painted.shapes, "App") - header_left(&painted.shapes, "Command");
        // Header text origins include cell padding, so allow a few px on the
        // measured boundary differences.
        assert!(
            (COMMAND_MIN - 8.0..=COMMAND_MAX + 8.0).contains(&command_width),
            "Command must stay inside its {COMMAND_MIN}-{COMMAND_MAX}px band: {command_width:.1}"
        );
        let name_width =
            header_left(&painted.shapes, "Command") - header_left(&painted.shapes, "Name");
        assert!(
            name_width >= NAME_MIN - 30.0,
            "Name fell below its minimum after a wide Command drag: {name_width:.1}"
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
}

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use rbu_core::util::{format_bytes, InstallOwnerIndex};
use rbu_core::{
    AppEntry, AppSource, Architecture, CertificateStatus, InstallerType, QuietSupport,
    RegistryHive, RegistryView,
};
use time::Date;

use crate::state::filters::{
    invalid_uninstaller, source_filter_index, AppTag, Filters, SOURCE_FILTERS,
};
use crate::state::search_query::{PreparedSearchFields, SearchOptions, SearchQuery};
use crate::state::settings::SearchEngine;
use crate::state::sort::{sort_indices_prepared, source_label, SortKey, SortSpec};
use crate::state::startup::{StartupLinkIndex, StartupPresence};
use crate::state::table_nav::{range_bounds, step_row};

/// Which rule a `Shift+Click` used, so the caller can report or log it.
///
/// Defined beside the range math in [`crate::state::table_nav`] so the Startup
/// table reports the same three outcomes.
pub use crate::state::table_nav::RangeSelection;

#[derive(Default)]
pub struct AppListModel {
    pub apps: Vec<AppEntry>,
    pub search: String,
    /// Session-scoped advanced search controls (never persisted).
    pub search_options: SearchOptions,
    /// Last parse error; the previous valid query stays active while set.
    pub search_error: Option<String>,
    /// Compiled form of the last valid search; `None` before the first parse.
    compiled_search: Option<SearchQuery>,
    /// Input the compiled query was last built from, so unchanged searches do
    /// not re-run regex compilation or query parsing during `recompute`.
    compiled_search_input: Option<(String, SearchOptions)>,
    /// Case-folded searchable fields per app, rebuilt only with the catalog data.
    search_index: Vec<PreparedSearchFields>,
    pub filters: Filters,
    pub sort: SortSpec,
    pub filtered_indices: Vec<usize>,
    /// Apps passing every non-search predicate (ignoring the source whitelist).
    /// Reused across search keystrokes; rebuilt only when filter state changes.
    candidates: Vec<usize>,
    candidates_valid: bool,
    candidate_filters: Filters,
    candidate_show_hidden: bool,
    candidate_data_version: u64,
    data_version: u64,
    pub selected: BTreeSet<String>,
    /// Session-only view filter: show just the selected apps. Never persisted.
    pub selected_only: bool,
    /// Row shown in the inspector. Distinct from the uninstall selection.
    pub focused: Option<String>,
    /// Last clicked or toggled app id: the fixed end of a `Shift+Click` range.
    pub anchor: Option<String>,
    pub notes: BTreeMap<String, String>,
    /// Local-only per-app safety/bloatware tags, mirrored from persisted state.
    app_tags: BTreeMap<String, BTreeSet<AppTag>>,
    /// Registry-sourced apps whose uninstaller is missing; drives the removal action.
    dead_registry: BTreeSet<String>,
    /// Worker-computed install-folder presence per dead-registry app id, so the
    /// confirmation modal never stats the filesystem from the UI thread.
    dead_registry_install_locations: BTreeMap<String, bool>,
    /// Apps the user hid from the Applications list.
    hidden: BTreeSet<String>,
    /// Apps the user protected: never selected in bulk and never queued.
    protected: BTreeSet<String>,
    /// Extra silent flags per app id, mirrored from the persisted settings.
    pub quiet_overrides: BTreeMap<String, String>,
    /// Apps whose Authenticode check is running on the worker.
    pub verifying: BTreeSet<String>,
    /// Uninstaller executables that resolved at scan time, so row actions can be
    /// enabled without touching the filesystem from the UI thread.
    pub uninstaller_paths: BTreeMap<String, PathBuf>,
    /// `true` while the Hidden tab owns the table: the filter flips to hidden-only.
    pub show_hidden: bool,
    /// Bumped whenever the visible/ordered set changes, so derived views can cache.
    pub revision: u64,
    /// Hidden apps that are still installed; drives the tab label and count.
    hidden_installed: usize,
    /// Visible apps that report a size, so the footprint panel needs no scan.
    sized_visible: usize,
    /// Sum of known estimated sizes across the current visible rows.
    visible_total_bytes: u64,
    /// App id -> catalog index, built once per scan for O(1) id lookups.
    app_index: HashMap<String, usize>,
    /// Visibility bit per catalog index, rebuilt without cloning ids.
    visible_flags: Vec<bool>,
    /// Live per-source counts under the current search/visibility filters,
    /// ignoring the source whitelist itself so the sidebar can offer every
    /// source with a meaningful count.
    source_counts: [usize; SOURCE_FILTERS.len()],
    /// Resolved drive letter per catalog index, computed once per scan.
    app_drives: Vec<Option<char>>,
    /// Sorted unique drives present in the catalog, computed once per scan.
    known_drives: Vec<char>,
    /// Live per-drive counts under the current search/visibility filters,
    /// ignoring the drive whitelist itself (matching `source_counts`).
    drive_counts: [usize; 26],
    /// Live known-size totals per drive under the same filters.
    drive_bytes: [u64; 26],
    /// Pre-formatted size and date per app. Both are pure functions of the
    /// scan data, and the table repaints far more often than a scan lands, so
    /// the strings are built once with the haystacks instead of per row/frame.
    size_texts: Vec<String>,
    date_texts: Vec<String>,
    /// Install locations of the last scan, for linking startup entries to the app
    /// that owns their executable.
    install_owners: InstallOwnerIndex,
    /// Bidirectional Startup ↔ App link index. Built from the Startup listing
    /// plus `install_owners`, so it stays in sync after rescans even when the
    /// Startup tab was never opened; Boot cells and Startup owner cells are
    /// lookups only.
    pub startup_links: StartupLinkIndex,
}

/// Result of revealing one app: `adjusted_filters` is true when search,
/// visibility, or filter state had to be relaxed to bring the row on screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RevealOutcome {
    pub adjusted_filters: bool,
}

impl AppListModel {
    /// Bump the filter-data generation and drop the cached candidate set.
    fn invalidate_candidates(&mut self) {
        self.candidates_valid = false;
        self.data_version = self.data_version.wrapping_add(1);
    }

    pub fn hidden_ids(&self) -> &BTreeSet<String> {
        &self.hidden
    }

    pub fn protected_ids(&self) -> &BTreeSet<String> {
        &self.protected
    }

    pub fn dead_registry_ids(&self) -> &BTreeSet<String> {
        &self.dead_registry
    }

    pub fn app_tags_map(&self) -> &BTreeMap<String, BTreeSet<AppTag>> {
        &self.app_tags
    }

    pub fn set_apps(&mut self, apps: Vec<AppEntry>) {
        self.apps = apps;
        self.app_index = self
            .apps
            .iter()
            .enumerate()
            .map(|(index, app)| (app.id.clone(), index))
            .collect();
        // Install owners may change with a new scan; the app rebuilds the
        // bidirectional link index right after this call from the current listing.
        self.startup_links = StartupLinkIndex::default();
        self.apply_persisted_notes();
        self.rebuild_haystacks();
        self.app_drives = self.apps.iter().map(AppEntry::install_drive).collect();
        let mut known_drives: Vec<char> = self.app_drives.iter().flatten().copied().collect();
        known_drives.sort_unstable();
        known_drives.dedup();
        self.known_drives = known_drives;
        self.install_owners = InstallOwnerIndex::build(self.apps.iter().map(|app| {
            (
                app.id.clone(),
                app.display_name.clone(),
                app.install_location.clone(),
            )
        }));
        let existing: BTreeSet<&str> = self.apps.iter().map(|app| app.id.as_str()).collect();
        self.selected.retain(|id| existing.contains(id.as_str()));
        self.dead_registry
            .retain(|id| existing.contains(id.as_str()));
        self.dead_registry_install_locations
            .retain(|id, _| existing.contains(id.as_str()));
        self.verifying.retain(|id| existing.contains(id.as_str()));
        self.anchor = self
            .anchor
            .take()
            .filter(|id| existing.contains(id.as_str()));
        self.invalidate_candidates();
        self.recompute();
    }

    pub fn set_dead_registry(&mut self, entries: BTreeMap<String, bool>) {
        let existing: BTreeSet<&str> = self.apps.iter().map(|app| app.id.as_str()).collect();
        self.dead_registry_install_locations = entries
            .into_iter()
            .filter(|(id, _)| existing.contains(id.as_str()))
            .collect();
        self.dead_registry = self
            .dead_registry_install_locations
            .keys()
            .cloned()
            .collect();
        self.invalidate_candidates();
        self.recompute();
    }

    pub fn is_dead_registry(&self, id: &str) -> bool {
        self.dead_registry.contains(id)
    }

    /// Install-folder presence the worker computed for a dead-registry app.
    pub fn dead_registry_install_exists(&self, id: &str) -> bool {
        self.dead_registry_install_locations
            .get(id)
            .copied()
            .unwrap_or(false)
    }

    pub fn set_hidden(&mut self, hidden: BTreeSet<String>) {
        self.hidden = hidden;
        self.invalidate_candidates();
        self.recompute();
    }

    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden.contains(id)
    }

    pub fn set_protected(&mut self, protected: BTreeSet<String>) {
        self.protected = protected;
        self.selected.retain(|id| !self.protected.contains(id));
        self.invalidate_candidates();
        self.recompute();
    }

    pub fn is_protected(&self, id: &str) -> bool {
        self.protected.contains(id)
    }

    /// Toggles protection and reports the new state. Protecting an app also
    /// drops it from the uninstall selection, so a bulk action armed before the
    /// toggle cannot reach it.
    pub fn toggle_protected(&mut self, id: &str) -> bool {
        let protected = if self.protected.contains(id) {
            self.protected.remove(id);
            false
        } else {
            self.protected.insert(id.to_owned());
            self.selected.remove(id);
            if self.anchor.as_deref() == Some(id) {
                self.anchor = None;
            }
            true
        };
        self.invalidate_candidates();
        self.recompute();
        protected
    }

    pub fn set_quiet_overrides(&mut self, overrides: BTreeMap<String, String>) {
        self.quiet_overrides = overrides
            .into_iter()
            .filter(|(_, value)| !value.trim().is_empty())
            .collect();
    }

    /// The saved silent flags for `id`, or `None` when the app is unprotected
    /// from an override or the entry is blank.
    pub fn quiet_override_for(&self, id: &str) -> Option<&str> {
        self.quiet_overrides
            .get(id)
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
    }

    pub fn set_quiet_override(&mut self, id: &str, text: String) {
        let trimmed = text.trim().to_owned();
        if trimmed.is_empty() {
            self.quiet_overrides.remove(id);
        } else {
            self.quiet_overrides.insert(id.to_owned(), trimmed);
        }
    }

    pub fn clear_quiet_override(&mut self, id: &str) {
        self.quiet_overrides.remove(id);
    }

    /// Selected apps that are currently visible.
    pub fn selected_visible(&self) -> usize {
        self.selected
            .iter()
            .filter(|id| self.is_visible_id(id))
            .count()
    }

    /// Whether the current search/filter/selected-only view hides `id`.
    pub fn is_filtered_out(&self, id: &str) -> bool {
        !self.is_visible_id(id)
    }

    fn is_visible_id(&self, id: &str) -> bool {
        self.app_index
            .get(id)
            .is_some_and(|index| self.visible_flags.get(*index).copied().unwrap_or(false))
    }

    /// Pre-formatted size for `apps[index]`, or an em dash when unmeasured.
    pub fn size_text(&self, index: usize) -> &str {
        self.size_texts.get(index).map_or("—", String::as_str)
    }

    /// Pre-formatted install date for `apps[index]`, or an em dash when unset.
    pub fn date_text(&self, index: usize) -> &str {
        self.date_texts.get(index).map_or("—", String::as_str)
    }

    /// Hides installed apps and drops them from the selection so a bulk uninstall
    /// can never reach an app the user just removed from the list.
    pub fn hide_apps(&mut self, ids: &[String]) {
        let existing: BTreeSet<&str> = self.apps.iter().map(|app| app.id.as_str()).collect();
        for id in ids.iter().filter(|id| existing.contains(id.as_str())) {
            self.hidden.insert(id.clone());
            self.selected.remove(id);
        }
        self.invalidate_candidates();
        self.recompute();
    }

    pub fn unhide_apps(&mut self, ids: &[String]) {
        for id in ids {
            self.hidden.remove(id);
        }
        self.invalidate_candidates();
        self.recompute();
    }

    /// Hidden apps that are currently installed; drives the tab count.
    ///
    /// Cached in [`Self::recompute`]: the top bar, the Hidden tab and the empty
    /// state all read it, and `hidden` only changes through methods that
    /// recompute.
    pub fn hidden_count(&self) -> usize {
        self.hidden_installed
    }

    /// Visible apps that report a size; the footprint panel's visibility test.
    pub fn has_sized(&self) -> bool {
        self.sized_visible > 0
    }

    pub fn set_search(&mut self, search: String) {
        self.search = search;
        self.recompute();
    }

    pub fn set_search_options(&mut self, options: SearchOptions) {
        if self.search_options != options {
            self.search_options = options;
            self.recompute();
        }
    }

    fn recompile_search(&mut self) {
        let unchanged = self
            .compiled_search_input
            .as_ref()
            .is_some_and(|(input, options)| {
                input == &self.search && options == &self.search_options
            });
        if unchanged {
            return;
        }
        match SearchQuery::parse(&self.search, self.search_options.clone()) {
            Ok(query) => {
                self.compiled_search = Some(query);
                self.search_error = None;
            }
            Err(error) => {
                // Keep the previous compiled query so a half-typed regex does
                // not blank the table or drop the user's selection.
                self.search_error = Some(error.0);
            }
        }
        self.compiled_search_input = Some((self.search.clone(), self.search_options.clone()));
    }

    fn search_matches_at(&self, index: usize, app: &AppEntry) -> bool {
        self.compiled_search
            .as_ref()
            .is_none_or(|query| match self.search_index.get(index) {
                Some(fields) => query.matches_prepared(app, fields),
                None => {
                    let registry = registry_path(app);
                    query.matches(
                        app,
                        registry.as_deref(),
                        self.note_for(app),
                        source_label(app.source),
                    )
                }
            })
    }

    pub fn sort_by(&mut self, key: SortKey) {
        self.sort.toggle(key);
        self.recompute();
    }

    pub fn recompute(&mut self) {
        self.recompile_search();
        if !self.show_hidden {
            let hidden = &self.hidden;
            self.selected.retain(|id| !hidden.contains(id));
        }
        if self.selected.is_empty() {
            self.selected_only = false;
        }
        self.hidden_installed = if self.hidden.is_empty() {
            0
        } else {
            self.apps
                .iter()
                .filter(|app| self.hidden.contains(&app.id))
                .count()
        };
        let reuse_candidates = !self.selected_only
            && self.candidates_valid
            && self.candidate_data_version == self.data_version
            && self.candidate_show_hidden == self.show_hidden
            && self.candidate_filters == self.filters;
        let mut candidates = std::mem::take(&mut self.candidates);
        if !reuse_candidates {
            candidates.clear();
            for (index, app) in self.apps.iter().enumerate() {
                if self.hidden.contains(&app.id) != self.show_hidden {
                    continue;
                }
                if self.filters.protected_only && !self.protected.contains(&app.id) {
                    continue;
                }
                let is_dead = self.filters.invalid_only && self.dead_registry.contains(&app.id);
                if !self.filters.matches_except_sources(app, is_dead) {
                    continue;
                }
                if self.filters.tag_filter.is_some_and(|tag| {
                    !self
                        .app_tags
                        .get(&app.id)
                        .is_some_and(|tags| tags.contains(&tag))
                }) {
                    continue;
                }
                if self.selected_only && !self.selected.contains(&app.id) {
                    continue;
                }
                candidates.push(index);
            }
            if self.selected_only {
                self.candidates_valid = false;
            } else {
                self.candidates_valid = true;
                self.candidate_filters = self.filters.clone();
                self.candidate_show_hidden = self.show_hidden;
                self.candidate_data_version = self.data_version;
            }
        }
        let mut filtered = std::mem::take(&mut self.filtered_indices);
        filtered.clear();
        self.source_counts = [0; SOURCE_FILTERS.len()];
        self.drive_counts = [0; 26];
        self.drive_bytes = [0; 26];
        let mut sized_visible = 0usize;
        let mut visible_total_bytes = 0u64;
        for &index in &candidates {
            let Some(app) = self.apps.get(index) else {
                continue;
            };
            if !self.search_matches_at(index, app) {
                continue;
            }
            let drive = self.app_drives.get(index).copied().flatten();
            if let Some(position) = source_filter_index(app.source) {
                self.source_counts[position] += 1;
            }
            if let Some(position) = drive.and_then(drive_index) {
                self.drive_counts[position] += 1;
                if let Some(bytes) = app.footprint_bytes() {
                    self.drive_bytes[position] = self.drive_bytes[position].saturating_add(bytes);
                }
            }
            if !self.filters.sources.is_empty() && !self.filters.sources.contains(&app.source) {
                continue;
            }
            if !self.filters.matches_drive(drive) {
                continue;
            }
            filtered.push(index);
            if app.footprint_bytes().unwrap_or(0) > 0 {
                sized_visible += 1;
            }
            if let Some(bytes) = app.footprint_bytes() {
                visible_total_bytes = visible_total_bytes.saturating_add(bytes);
            }
        }
        self.candidates = candidates;
        self.filtered_indices = filtered;
        self.sized_visible = sized_visible;
        self.visible_total_bytes = visible_total_bytes;
        sort_indices_prepared(
            &self.apps,
            &mut self.filtered_indices,
            &self.sort,
            &self.notes,
            &self.startup_links,
            &self.search_index,
        );
        self.visible_flags.clear();
        self.visible_flags.resize(self.apps.len(), false);
        for index in &self.filtered_indices {
            if let Some(visible) = self.visible_flags.get_mut(*index) {
                *visible = true;
            }
        }
        if self.focused.is_some() || self.anchor.is_some() {
            let focused = self.focused.take().filter(|id| self.is_visible_id(id));
            // A filtered-out anchor can no longer extend a range: Shift+Click then
            // falls back to a plain toggle.
            let anchor = self.anchor.take().filter(|id| self.is_visible_id(id));
            self.focused = focused;
            self.anchor = anchor;
        }
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn focus(&mut self, id: &str) {
        self.focused = Some(id.to_owned());
    }

    /// Install locations of the last scan, for "Go to app" matching.
    pub fn install_owners(&self) -> &InstallOwnerIndex {
        &self.install_owners
    }

    /// Replace the unified Startup ↔ App index (after a startup load, batch,
    /// toggle, delete, or rescan). Unknown app ids never surface in the table.
    pub fn set_startup_links(&mut self, links: StartupLinkIndex) {
        let changed = self.startup_links != links;
        self.startup_links = links;
        if changed && self.sort.key == SortKey::Boot {
            self.recompute();
        }
    }

    pub fn startup_links(&self) -> &StartupLinkIndex {
        &self.startup_links
    }

    /// Boot-column state for one app; apps without a linked entry are `None`.
    pub fn startup_presence(&self, app_id: &str) -> StartupPresence {
        self.startup_links.presence(app_id)
    }

    /// Apply one background Authenticode result without touching the manual
    /// `verifying` spinner. Returns `true` when the visible state changed.
    pub fn apply_background_signature(&mut self, app_id: &str, status: CertificateStatus) -> bool {
        let Some(index) = self.apps.iter().position(|app| app.id == app_id) else {
            return false;
        };
        if self.apps[index].certificate_status == status {
            return false;
        }
        self.apps[index].certificate_status = status;
        self.invalidate_candidates();
        if self.filters.unsigned_only || self.sort.key == SortKey::Certificate {
            self.recompute();
        } else {
            self.revision = self.revision.wrapping_add(1);
        }
        true
    }

    /// Update all affected rows in one pass. Re-sort only once per batch.
    pub fn apply_storage(&mut self, sizes: Vec<(String, rbu_core::model::DiskUsage)>) -> bool {
        let mut changed = false;
        for (id, usage) in sizes {
            let Some(&index) = self.app_index.get(&id) else {
                continue;
            };
            let app = &mut self.apps[index];
            if app.disk_usage == Some(usage) {
                continue;
            }
            app.disk_usage = Some(usage);
            self.size_texts[index] = storage_text(app);
            changed = true;
        }
        if changed {
            self.recompute();
        }
        changed
    }

    /// Brings `id` back on screen for "Go to app" without disturbing filters
    /// that do not hide it.
    ///
    /// Returns `None` when the app is no longer installed, leaving the current
    /// view untouched so the caller can report the dead end.
    pub fn reveal(&mut self, id: &str) -> Option<RevealOutcome> {
        let (is_system, source, is_orphaned, is_invalid, drive, unsigned, tags_match) = {
            let app = self.app(id)?;
            let is_dead = self.dead_registry.contains(id);
            let tags_match = self.filters.tag_filter.is_none_or(|tag| {
                self.app_tags
                    .get(id)
                    .is_some_and(|tags| tags.contains(&tag))
            });
            (
                app.is_system_component,
                app.source,
                app.is_orphaned || app.source == AppSource::Orphaned,
                invalid_uninstaller(app) || is_dead,
                app.install_drive(),
                app.certificate_status == CertificateStatus::Unsigned,
                tags_match,
            )
        };

        let mut adjusted = false;
        if self.show_hidden {
            self.show_hidden = false;
            adjusted = true;
        }
        if self.hidden.remove(id) {
            adjusted = true;
        }
        if self.selected_only && !self.selected.contains(id) {
            self.selected_only = false;
            adjusted = true;
        }
        if self.filters.hide_system && is_system {
            self.filters.hide_system = false;
            adjusted = true;
        }
        if !self.filters.show_store && source == AppSource::AppX {
            self.filters.show_store = true;
            adjusted = true;
        }
        if !self.filters.show_orphaned && is_orphaned {
            self.filters.show_orphaned = true;
            adjusted = true;
        }
        if !self.filters.show_windows_features && source == AppSource::WindowsFeature {
            self.filters.show_windows_features = true;
            adjusted = true;
        }
        if !self.filters.show_windows_updates && source == AppSource::WindowsUpdate {
            self.filters.show_windows_updates = true;
            adjusted = true;
        }
        if self.filters.invalid_only && !(is_orphaned || is_invalid) {
            self.filters.invalid_only = false;
            adjusted = true;
        }
        if self.filters.unsigned_only && !unsigned {
            self.filters.unsigned_only = false;
            adjusted = true;
        }
        if self.filters.protected_only && !self.protected.contains(id) {
            self.filters.protected_only = false;
            adjusted = true;
        }
        if !self.filters.sources.is_empty() && !self.filters.sources.contains(&source) {
            self.filters.sources.clear();
            adjusted = true;
        }
        if !self.filters.drives.is_empty() && !self.filters.matches_drive(drive) {
            self.filters.clear_drives();
            adjusted = true;
        }
        if self.filters.tag_filter.is_some() && !tags_match {
            self.filters.tag_filter = None;
            adjusted = true;
        }

        if adjusted {
            self.invalidate_candidates();
            self.recompute();
        }
        if !self.is_visible_id(id) && !self.search.is_empty() {
            self.search.clear();
            adjusted = true;
            self.invalidate_candidates();
            self.recompute();
        }
        if !self.is_visible_id(id) {
            // Safety net for any future visibility predicate: never strand a
            // navigation target behind a filter this function did not model.
            self.filters = Filters::default();
            self.search.clear();
            self.show_hidden = false;
            self.selected_only = false;
            self.hidden.remove(id);
            self.invalidate_candidates();
            self.recompute();
            adjusted = true;
        }
        if !self.is_visible_id(id) {
            return None;
        }
        self.focused = Some(id.to_owned());
        Some(RevealOutcome {
            adjusted_filters: adjusted,
        })
    }

    pub fn focused_app(&self) -> Option<&AppEntry> {
        self.focused.as_deref().and_then(|id| self.app(id))
    }

    /// Row position of the focused app inside the current visible order.
    pub fn focused_index(&self) -> Option<usize> {
        let id = self.focused.as_deref()?;
        self.row_index(id)
    }

    /// Row position of an app inside the current visible order.
    pub fn row_index(&self, id: &str) -> Option<usize> {
        self.filtered_indices
            .iter()
            .position(|index| self.apps[*index].id == id)
    }

    /// App id for a visible row, so keyboard stepping can mirror the table.
    pub fn row_app(&self, row: usize) -> Option<&AppEntry> {
        let index = *self.filtered_indices.get(row)?;
        self.apps.get(index)
    }

    /// Move the inspector target by `delta` visible rows.
    ///
    /// Returns the new target, or `None` when the table is empty. The caller
    /// decides whether to scroll, so mouse scrolling is never fought.
    pub fn step_focus(&mut self, delta: i32) -> Option<String> {
        let order = self.filtered_indices.clone();
        self.step_focus_in(&order, delta)
    }

    /// Move focus by `delta` rows through an explicit visible app-index order.
    ///
    /// Grouped tables pass the flattened leaf rows (group headers and apps in a
    /// collapsed group are absent), while ungrouped callers keep the plain
    /// filtered order via [`Self::step_focus`].
    pub fn step_focus_in(&mut self, order: &[usize], delta: i32) -> Option<String> {
        let current = self.focused.as_deref().and_then(|id| {
            order
                .iter()
                .position(|index| self.apps.get(*index).is_some_and(|app| app.id == id))
        });
        let row = step_row(current, order.len(), delta)?;
        let app = self.apps.get(*order.get(row)?)?;
        let id = app.id.clone();
        self.focused = Some(id.clone());
        Some(id)
    }

    pub fn toggle_selection(&mut self, id: &str) {
        // Every plain click or toggle re-seats the range anchor.
        self.anchor = Some(id.to_owned());
        if self.selected.contains(id) {
            self.selected.remove(id);
        } else {
            self.selected.insert(id.to_owned());
        }
        self.selection_changed();
    }

    /// `Shift+Click` selection over the visible slice between the anchor and `id`.
    ///
    /// Adds every row in the range to the selection and moves the inspector there.
    /// When the anchor is missing or filtered out the click degrades to the normal
    /// single-row toggle; the return value reports which rule ran.
    pub fn extend_selection_to(&mut self, id: &str) -> RangeSelection {
        let order = self.filtered_indices.clone();
        self.extend_selection_in(&order, id)
    }

    /// `Shift+Click` selection over an explicit visible app-index order.
    ///
    /// Grouped tables pass the flattened leaf rows so the range spans visible
    /// rows across groups and never includes collapsed apps or group headers.
    pub fn extend_selection_in(&mut self, order: &[usize], id: &str) -> RangeSelection {
        let id_of = |index: &usize| self.apps.get(*index).map(|app| app.id.as_str());
        let Some(target) = order.iter().position(|index| id_of(index) == Some(id)) else {
            return RangeSelection::Ignored;
        };
        let anchor = self.anchor.as_deref().and_then(|anchor_id| {
            order
                .iter()
                .position(|index| id_of(index) == Some(anchor_id))
        });
        let len = order.len();
        let Some(bounds) = range_bounds(anchor, target, len) else {
            self.toggle_selection(id);
            return RangeSelection::Single;
        };
        for row in bounds {
            if let Some(app) = order.get(row).and_then(|index| self.apps.get(*index)) {
                if !self.protected.contains(&app.id) {
                    self.selected.insert(app.id.clone());
                }
            }
        }
        self.focused = Some(id.to_owned());
        // A range keeps the original anchor so repeated Shift+Clicks pivot on it.
        self.selection_changed();
        RangeSelection::Range
    }

    pub fn select_only(&mut self, id: &str) {
        self.selected.clear();
        self.selected.insert(id.to_owned());
        self.selection_changed();
    }

    pub fn selection_state_in(&self, indices: impl Iterator<Item = usize>) -> (bool, bool) {
        let mut selected = false;
        let mut unchecked = false;
        for index in indices {
            let id = &self.apps[index].id;
            if self.protected.contains(id) {
                continue;
            }
            if self.selected.contains(id) {
                selected = true;
            } else {
                unchecked = true;
            }
            if selected && unchecked {
                break;
            }
        }
        (selected && !unchecked, selected && unchecked)
    }

    pub fn set_selection_in(&mut self, indices: &[usize], select: bool) {
        let mut changed = false;
        for &index in indices {
            let id = &self.apps[index].id;
            if !select || !self.protected.contains(id) {
                changed |= if select {
                    self.selected.insert(id.clone())
                } else {
                    self.selected.remove(id)
                };
            }
        }
        if changed {
            self.selection_changed();
        }
    }

    pub fn select_all_filtered(&mut self) {
        self.set_selection_in(&self.filtered_indices.clone(), true);
    }

    pub fn toggle_select_all_filtered(&mut self) {
        let all = self
            .selection_state_in(self.filtered_indices.iter().copied())
            .0;
        self.set_selection_in(&self.filtered_indices.clone(), !all);
    }

    pub fn deselect(&mut self, id: &str) {
        if self.selected.remove(id) {
            self.selection_changed();
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.selection_changed();
    }

    pub fn set_selected_only(&mut self, enabled: bool) {
        let next = enabled && !self.selected.is_empty();
        if self.selected_only != next {
            self.selected_only = next;
            self.recompute();
        }
    }

    fn selection_changed(&mut self) {
        if self.selected_only {
            self.recompute();
        }
    }

    /// Record the uninstaller executables resolved by the last scan.
    pub fn set_uninstaller_paths(&mut self, paths: BTreeMap<String, PathBuf>) {
        self.uninstaller_paths = paths;
    }

    /// Whether an on-demand signature check or digest has a local file to read.
    pub fn has_uninstaller(&self, id: &str) -> bool {
        self.uninstaller_paths.contains_key(id)
    }

    pub fn mark_verifying(&mut self, id: &str) {
        self.verifying.insert(id.to_owned());
    }

    pub fn is_verifying(&self, id: &str) -> bool {
        self.verifying.contains(id)
    }

    pub fn finish_verifying(&mut self, id: &str) {
        self.verifying.remove(id);
    }

    /// Apply one on-demand Authenticode result without rescanning the list.
    pub fn set_certificate_status(&mut self, id: &str, status: CertificateStatus) -> bool {
        self.verifying.remove(id);
        {
            let Some(app) = self.apps.iter_mut().find(|app| app.id == id) else {
                return false;
            };
            app.certificate_status = status;
        }
        self.invalidate_candidates();
        if self.filters.unsigned_only || self.sort.key == SortKey::Certificate {
            self.recompute();
        }
        true
    }

    pub fn visible_count(&self) -> usize {
        self.filtered_indices.len()
    }

    pub fn visible_total_bytes(&self) -> u64 {
        self.visible_total_bytes
    }

    pub fn sized_visible(&self) -> usize {
        self.sized_visible
    }

    pub fn source_counts(&self) -> [usize; SOURCE_FILTERS.len()] {
        self.source_counts
    }

    /// Detected catalog drives in ascending alphabetical order.
    pub fn detected_drives(&self) -> &[char] {
        &self.known_drives
    }

    pub fn drive_count(&self, drive: char) -> usize {
        drive_index(drive)
            .and_then(|index| self.drive_counts.get(index))
            .copied()
            .unwrap_or(0)
    }

    pub fn drive_bytes(&self, drive: char) -> u64 {
        drive_index(drive)
            .and_then(|index| self.drive_bytes.get(index))
            .copied()
            .unwrap_or(0)
    }

    pub fn selected_count(&self) -> usize {
        self.selected.len()
    }

    pub fn selected_size_bytes(&self) -> u64 {
        self.apps
            .iter()
            .filter(|app| self.selected.contains(&app.id))
            .filter_map(|app| app.footprint_bytes())
            .sum()
    }

    pub fn selected_apps(&self) -> Vec<AppEntry> {
        self.apps
            .iter()
            .filter(|app| self.selected.contains(&app.id))
            .cloned()
            .collect()
    }

    pub fn selected_entries(&self) -> impl Iterator<Item = &AppEntry> {
        self.apps
            .iter()
            .filter(|app| self.selected.contains(&app.id))
    }

    /// Selected apps an uninstall queue may run, plus the display names of the
    /// protected apps that were skipped.
    ///
    /// Protection is enforced here, where every uninstall path reads its queue
    /// from, instead of at each call site.
    pub fn uninstall_candidates(&self) -> (Vec<AppEntry>, Vec<String>) {
        let mut apps = Vec::new();
        let mut skipped = Vec::new();
        for app in &self.apps {
            if !self.selected.contains(&app.id) {
                continue;
            }
            if self.protected.contains(&app.id) {
                skipped.push(app.display_name.clone());
            } else {
                apps.push(app.clone());
            }
        }
        (apps, skipped)
    }

    pub fn app(&self, id: &str) -> Option<&AppEntry> {
        self.app_index
            .get(id)
            .and_then(|index| self.apps.get(*index))
    }

    pub fn note_for<'a>(&'a self, app: &'a AppEntry) -> Option<&'a str> {
        self.notes
            .get(&app.id)
            .map(String::as_str)
            .or(app.custom_note.as_deref())
            .filter(|value| !value.trim().is_empty())
    }

    pub fn load_notes(&mut self, notes: BTreeMap<String, String>) {
        self.notes = notes;
        self.apply_persisted_notes();
        self.rebuild_haystacks();
        self.recompute();
    }

    pub fn load_tags(&mut self, tags: BTreeMap<String, BTreeSet<AppTag>>) {
        self.app_tags = tags;
        self.invalidate_candidates();
        self.recompute();
    }

    pub fn tags_for(&self, app_id: &str) -> BTreeSet<AppTag> {
        self.app_tags.get(app_id).cloned().unwrap_or_default()
    }

    /// Apps currently in the catalog that carry `tag`.
    pub fn tag_count(&self, tag: AppTag) -> usize {
        self.apps
            .iter()
            .filter(|app| {
                self.app_tags
                    .get(&app.id)
                    .is_some_and(|tags| tags.contains(&tag))
            })
            .count()
    }

    pub fn set_tags(&mut self, app_id: &str, tags: BTreeSet<AppTag>) {
        if tags.is_empty() {
            self.app_tags.remove(app_id);
        } else {
            self.app_tags.insert(app_id.to_owned(), tags);
        }
        self.invalidate_candidates();
        self.recompute();
    }

    pub fn set_note(&mut self, app_id: &str, note: String) {
        let trimmed = note.trim().to_owned();
        if trimmed.is_empty() {
            self.notes.remove(app_id);
        } else {
            self.notes.insert(app_id.to_owned(), trimmed.clone());
        }
        if let Some(app) = self.apps.iter_mut().find(|app| app.id == app_id) {
            app.custom_note = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            };
        }
        self.rebuild_haystacks();
        self.recompute();
    }

    fn apply_persisted_notes(&mut self) {
        for app in &mut self.apps {
            if let Some(note) = self.notes.get(&app.id) {
                app.custom_note = if note.trim().is_empty() {
                    None
                } else {
                    Some(note.clone())
                };
            }
        }
    }

    fn rebuild_haystacks(&mut self) {
        // Search now compiles its own matcher; keep only the preformatted
        // display strings that used to share this rebuild point.
        let size_texts = self.apps.iter().map(storage_text).collect();
        let date_texts = self
            .apps
            .iter()
            .map(|app| {
                let mut text = format_date(app.install_date);
                if app.install_date_estimated {
                    text.insert(0, '~');
                }
                text
            })
            .collect();
        let search_index = self
            .apps
            .iter()
            .map(|app| PreparedSearchFields::new(app, registry_path(app), self.note_for(app)))
            .collect();
        self.size_texts = size_texts;
        self.date_texts = date_texts;
        self.search_index = search_index;
    }
}

fn storage_text(app: &AppEntry) -> String {
    let text = format_size(app.footprint_bytes());
    match app.disk_usage {
        Some(u) if u.partial && app.estimated_size_bytes.is_some_and(|v| v > u.private()) => {
            format!("~{text}")
        }
        Some(u) if u.partial => format!("≥{text}"),
        None if app.estimated_size_bytes.is_some() => format!("~{text}"),
        _ => text,
    }
}

pub fn format_size(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "—".into(), format_bytes)
}

fn drive_index(drive: char) -> Option<usize> {
    let drive = drive.to_ascii_uppercase();
    (drive.is_ascii_uppercase()).then(|| usize::from(drive as u8 - b'A'))
}

pub fn format_date(date: Option<Date>) -> String {
    date.map_or_else(
        || "—".into(),
        |date| {
            format!(
                "{:04}-{:02}-{:02}",
                date.year(),
                u8::from(date.month()),
                date.day()
            )
        },
    )
}

pub fn certificate_label(status: CertificateStatus) -> &'static str {
    match status {
        CertificateStatus::Valid => "Signed",
        CertificateStatus::Invalid => "Invalid signature",
        CertificateStatus::Unsigned => "Unsigned",
        CertificateStatus::Unchecked => "Unchecked",
    }
}

pub fn quiet_label(support: QuietSupport) -> &'static str {
    match support {
        QuietSupport::Supported => "Quiet",
        QuietSupport::Uncertain => "Maybe quiet",
        QuietSupport::Unsupported => "Interactive",
        QuietSupport::Unknown => "Unknown",
    }
}

pub fn installer_label(installer: InstallerType) -> &'static str {
    match installer {
        InstallerType::Msi => "MSI",
        InstallerType::InnoSetup => "Inno Setup",
        InstallerType::Nsis => "NSIS",
        InstallerType::InstallShield => "InstallShield",
        InstallerType::Squirrel => "Squirrel",
        InstallerType::Burn => "Burn",
        InstallerType::AppX => "AppX",
        InstallerType::Steam => "Steam",
        InstallerType::Scoop => "Scoop",
        InstallerType::Chocolatey => "Chocolatey",
        InstallerType::Winget => "Winget",
        InstallerType::Portable => "Portable",
        InstallerType::Unknown => "Unknown",
    }
}

pub fn architecture_label(architecture: Architecture) -> &'static str {
    match architecture {
        Architecture::X64 => "x64",
        Architecture::X86 => "x86",
        Architecture::Arm64 => "ARM64",
        Architecture::Neutral => "Neutral",
    }
}

pub fn source_name(source: AppSource) -> &'static str {
    source_label(source)
}

/// Terms sent to the browser: name, publisher when known, then the platform.
pub fn web_search_query(app: &AppEntry) -> String {
    let mut query = app.display_name.trim().to_owned();
    if let Some(publisher) = app
        .publisher
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        query.push(' ');
        query.push_str(publisher);
    }
    if !query.is_empty() {
        query.push(' ');
    }
    query.push_str("windows");
    query
}

/// RFC 3986 percent-encoding of one query component.
///
/// Unreserved characters stay as-is; everything else becomes upper-case `%XX`, so
/// UTF-8 names (`Café`, `日本語`) round-trip. Space becomes `%20`, which every
/// search endpoint accepts unambiguously.
pub fn percent_encode(input: &str) -> String {
    rbu_win32::browser::percent_encode_query(input)
}

/// Base URL for an explicit engine. `BrowserDefault` has none: the worker
/// resolves the default browser and uses its native search entry.
pub fn search_engine_base(engine: SearchEngine) -> Option<&'static str> {
    match engine {
        SearchEngine::BrowserDefault => None,
        SearchEngine::Google => Some("https://www.google.com/search?q="),
        SearchEngine::DuckDuckGo => Some("https://duckduckgo.com/?q="),
        SearchEngine::Brave => Some("https://search.brave.com/search?q="),
        SearchEngine::Bing => Some("https://www.bing.com/search?q="),
    }
}

/// A fully encoded, `https`-only search URL for an explicit engine.
///
/// `https` only and RFC 3986 percent-encoding means a display name can never
/// smuggle a second parameter or a different host into the URL.
pub fn web_search_url(engine: SearchEngine, query: &str) -> Option<String> {
    search_engine_base(engine).map(|base| {
        format!(
            "{base}{}",
            percent_encode(&rbu_win32::browser::sanitize_search_query(query))
        )
    })
}

/// Registry location behind a registry-sourced app, formatted for copy and display.
pub fn registry_path(app: &AppEntry) -> Option<String> {
    let key = app.registry_key.as_ref()?;
    let hive = match key.hive {
        RegistryHive::Hklm => "HKLM",
        RegistryHive::Hkcu => "HKCU",
    };
    let view = match key.view {
        RegistryView::Native64 => "",
        RegistryView::Native32 => " (32-bit)",
    };
    Some(format!("{hive}{view}\\{}", key.path))
}

/// Human-readable reason a Force Uninstall is refused for an app.
pub fn force_ineligibility_label(reason: rbu_core::ForceIneligibility) -> &'static str {
    use rbu_core::ForceIneligibility::*;
    match reason {
        Protected => "protected apps cannot be force-uninstalled",
        WindowsComponent => {
            "Windows features and updates are managed by Windows and cannot be force-uninstalled"
        }
        SystemComponent => "system components are blocked",
        StoreAppX => "Store/AppX apps need the native uninstaller",
        LauncherGame => "game launcher-managed apps need their launcher",
        MsiRegistration => "MSI installs need the native Windows Installer uninstaller",
        NoInstallLocation => "no install location is known",
        SharedSystemLocation => "shared or system install roots cannot be removed",
    }
}

/// `Some(reason)` when Force Uninstall is not allowed for this app.
pub fn force_block_reason(app: &AppEntry, is_protected: bool) -> Option<String> {
    rbu_core::force_eligibility(app, is_protected)
        .err()
        .map(|reason| {
            format!(
                "Force Uninstall is unavailable: {}",
                force_ineligibility_label(reason)
            )
        })
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    use super::{format_size, AppListModel, RangeSelection};
    use crate::state::search_query::{SearchField, SearchMode, SearchOptions};
    use crate::state::sort::{SortKey, SortSpec};
    use rbu_core::{
        AppEntry, AppSource, CertificateStatus, RegistryHive, RegistryKey, RegistryView,
    };

    fn app(name: &str) -> AppEntry {
        AppEntry::new(name, name, AppSource::Registry)
    }

    fn app_on_drive(name: &str, drive: char) -> AppEntry {
        let mut entry = app(name);
        entry.install_location = Some(PathBuf::from(format!("{drive}:\\Apps\\{name}")));
        entry
    }

    fn model() -> AppListModel {
        let mut model = AppListModel::default();
        let mut system = AppEntry::new("system", "System", AppSource::Registry);
        system.is_system_component = true;
        model.set_apps(vec![app("Beta"), app("Alpha"), system]);
        model
    }

    #[test]
    fn revision_tracks_visible_set_not_focus() {
        let mut model = model();
        let start = model.revision;
        model.focus("Alpha");
        model.toggle_selection("Alpha");
        assert_eq!(model.revision, start);
        model.set_search("alp".into());
        assert!(model.revision > start);
        let searched = model.revision;
        model.sort_by(SortKey::Name);
        assert!(model.revision > searched);
    }

    #[test]
    fn search_matches_name_and_terms() {
        let mut model = model();
        model.set_search("alp".into());
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.apps[model.filtered_indices[0]].display_name, "Alpha");
    }

    #[test]
    fn visible_total_bytes_and_source_counts_follow_filters() {
        let mut model = AppListModel::default();
        let mut alpha = app("Alpha");
        alpha.estimated_size_bytes = Some(1_500);
        let mut beta = app("Beta");
        beta.estimated_size_bytes = Some(2_500);
        let mut msi = AppEntry::new("Delta", "Delta", AppSource::Msi);
        msi.estimated_size_bytes = Some(4_000);
        model.set_apps(vec![alpha, beta, msi]);
        model.filters.sources = vec![AppSource::Msi];
        model.recompute();
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.visible_total_bytes(), 4_000);
        let counts = model.source_counts();
        let registry = crate::state::filters::SOURCE_FILTERS
            .iter()
            .position(|(source, _)| *source == AppSource::Registry)
            .unwrap();
        let msi_index = crate::state::filters::SOURCE_FILTERS
            .iter()
            .position(|(source, _)| *source == AppSource::Msi)
            .unwrap();
        // Counts ignore the active source whitelist itself.
        assert_eq!(counts[registry], 2);
        assert_eq!(counts[msi_index], 1);

        model.filters.sources.clear();
        model.set_search("alp".into());
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.visible_total_bytes(), 1_500);
        let counts = model.source_counts();
        assert_eq!(counts[registry], 1);
        assert_eq!(counts[msi_index], 0);
    }

    #[test]
    fn hides_system_components_by_default() {
        let model = model();
        assert_eq!(model.visible_count(), 2);
    }

    #[test]
    fn protected_apps_are_excluded_from_bulk_selection_and_queues() {
        let mut model = model();
        model.set_protected(BTreeSet::from(["Beta".to_owned()]));
        model.select_all_filtered();
        assert!(!model.selected.contains("Beta"));
        assert_eq!(model.selected_count(), 1);

        // An explicit row click still selects it; the queue is the guard.
        model.toggle_selection("Beta");
        let (apps, skipped) = model.uninstall_candidates();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].id, "Alpha");
        assert_eq!(skipped, vec!["Beta".to_owned()]);
    }

    #[test]
    fn protecting_an_app_drops_it_from_the_selection() {
        let mut model = model();
        model.toggle_selection("Beta");
        assert!(model.toggle_protected("Beta"));
        assert!(model.is_protected("Beta"));
        assert!(!model.selected.contains("Beta"));
        assert!(!model.toggle_protected("Beta"));
        assert!(!model.is_protected("Beta"));
    }

    #[test]
    fn range_selection_skips_protected_rows() {
        let mut model = model();
        model.toggle_protected("Alpha");
        model.toggle_selection("Beta");
        model.extend_selection_to("Alpha");
        assert!(!model.selected.contains("Alpha"));
        assert!(model.selected.contains("Beta"));
    }

    #[test]
    fn protected_only_filter_shows_the_protected_rows() {
        let mut model = model();
        model.toggle_protected("Alpha");
        model.filters.protected_only = true;
        model.recompute();
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "Alpha");
    }

    #[test]
    fn source_filter_narrows_the_view_without_pruning_selection() {
        let mut model = AppListModel::default();
        model.set_apps(vec![
            AppEntry::new("reg", "Registry app", AppSource::Registry),
            AppEntry::new("msi", "MSI app", AppSource::Msi),
        ]);
        model.toggle_selection("reg");
        model.toggle_selection("msi");
        model.focus("reg");

        model.filters.sources.push(AppSource::Msi);
        model.recompute();

        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "msi");
        assert!(model.selected.contains("msi"));
        assert!(model.selected.contains("reg"));
        assert_eq!(model.selected_visible(), 1);
        assert_eq!(model.focused, None);

        model.filters.clear_sources();
        model.recompute();
        assert_eq!(model.visible_count(), 2);
        assert!(model.selected.contains("msi"));
        assert!(model.selected.contains("reg"));
        assert_eq!(model.selected_visible(), 2);
    }

    #[test]
    fn drive_totals_follow_background_measurements() {
        let mut model = AppListModel::default();
        let mut app = app_on_drive("Alpha", 'D');
        app.estimated_size_bytes = Some(1_000);
        let id = app.id.clone();
        model.set_apps(vec![app]);
        assert_eq!(model.drive_bytes('D'), 1_000);
        assert!(model.apply_storage(vec![(
            id,
            rbu_core::model::DiskUsage {
                program: 4096,
                ..Default::default()
            }
        )]));
        assert_eq!(model.drive_bytes('D'), 4096);
        assert_eq!(model.visible_total_bytes(), 4096);
    }

    #[test]
    fn drive_filter_updates_rows_counts_totals_and_clears() {
        use crate::state::filters::Filters;
        use rbu_core::util::format_bytes;

        let mut model = AppListModel::default();
        let mut on_c = app_on_drive("Alpha", 'C');
        on_c.estimated_size_bytes = Some(1_000);
        let mut on_d = app_on_drive("Beta", 'D');
        on_d.estimated_size_bytes = Some(2_500);
        let on_d2 = app_on_drive("Gamma", 'D');
        let unknown = app("Unknown");
        model.set_apps(vec![on_c, on_d, on_d2, unknown]);

        assert_eq!(model.detected_drives(), &['C', 'D']);
        assert_eq!(model.drive_count('C'), 1);
        assert_eq!(model.drive_count('D'), 2);
        assert_eq!(model.drive_bytes('D'), 2_500);
        assert_eq!(model.visible_count(), 4);

        model.filters.toggle_drive('d');
        model.recompute();
        assert_eq!(model.filters.drives, vec!['D']);
        assert_eq!(model.filters.active_count(), 1);
        assert_eq!(model.visible_count(), 2);
        assert_eq!(model.visible_total_bytes(), 2_500);
        assert!(model
            .filtered_indices
            .iter()
            .all(|index| model.apps[*index].install_drive() == Some('D')));
        // Facet counts ignore the drive whitelist itself, like source counts.
        assert_eq!(model.drive_count('C'), 1);
        assert_eq!(model.drive_count('D'), 2);
        assert_eq!(format_bytes(model.drive_bytes('D')), format_bytes(2_500));

        model.filters.toggle_drive('C');
        model.recompute();
        assert_eq!(model.visible_count(), 3);
        assert_eq!(model.filters.active_count(), 2);
        assert!(model.row_index("Alpha").is_some());
        assert!(model.row_index("Unknown").is_none());

        // Clear filters resets drives with the other Filters fields.
        model.filters = Filters::default();
        model.recompute();
        assert!(model.filters.drives.is_empty());
        assert_eq!(model.filters.active_count(), 0);
        assert_eq!(model.visible_count(), 4);
        assert!(model.row_index("Unknown").is_some());
    }

    #[test]
    fn drive_filter_toggle_after_search_invalidates_candidates_without_stale_rows() {
        let mut model = AppListModel::default();
        model.set_apps(vec![
            app_on_drive("Alpha Tool", 'C'),
            app_on_drive("Alpha Game", 'D'),
            app_on_drive("Beta Game", 'D'),
        ]);

        model.set_search("alpha".into());
        assert_eq!(model.visible_count(), 2);
        assert_eq!(model.drive_count('C'), 1);
        assert_eq!(model.drive_count('D'), 1);

        model.filters.toggle_drive('D');
        model.recompute();
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "Alpha Game");
        assert_eq!(model.filters.active_count(), 1);

        // Change the whitelist while the same search is active.
        model.filters.toggle_drive('C');
        model.filters.toggle_drive('D');
        model.recompute();
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "Alpha Tool");
        assert_eq!(model.drive_count('D'), 1);

        // Clear the drive filter with the search still active.
        model.filters.clear_drives();
        model.recompute();
        assert_eq!(model.visible_count(), 2);
        assert!(model.row_index("Alpha Tool").is_some());
        assert!(model.row_index("Alpha Game").is_some());
        assert!(model.row_index("Beta Game").is_none());
        assert_eq!(model.filters.active_count(), 0);
    }

    #[test]
    fn windows_component_visibility_and_source_filters_invalidate_candidates() {
        let mut model = AppListModel::default();
        let mut feature = AppEntry::new("winfeature:NetFx3", "NetFx3", AppSource::WindowsFeature);
        feature.is_system_component = true;
        let mut update =
            AppEntry::new("winupdate:KB5043076", "KB5043076", AppSource::WindowsUpdate);
        update.is_system_component = true;
        model.set_apps(vec![
            AppEntry::new("regular", "Regular", AppSource::Registry),
            feature,
            update,
        ]);
        assert_eq!(model.visible_count(), 1);
        let cached_version = model.candidate_data_version;
        assert!(model.candidates_valid);

        model.filters.show_windows_features = true;
        model.recompute();
        assert_eq!(model.visible_count(), 2);
        assert_eq!(model.filters.active_count(), 1);
        assert_eq!(model.candidate_data_version, cached_version);
        assert!(model.candidates_valid);
        assert!(model.is_visible_id("winfeature:NetFx3"));
        assert!(!model.is_visible_id("winupdate:KB5043076"));

        model.filters.show_windows_updates = true;
        model.recompute();
        assert_eq!(model.visible_count(), 3);
        assert_eq!(model.filters.active_count(), 2);
        assert!(model.is_visible_id("winupdate:KB5043076"));

        model.filters.sources = vec![AppSource::WindowsUpdate];
        model.recompute();
        assert_eq!(model.visible_count(), 1);
        assert!(model.is_visible_id("winupdate:KB5043076"));
        assert!(!model.is_visible_id("winfeature:NetFx3"));
        assert!(!model.is_visible_id("regular"));

        model.filters.show_windows_updates = false;
        model.recompute();
        assert_eq!(model.visible_count(), 0);
        assert_eq!(model.filters.active_count(), 2);
    }

    #[test]
    fn quiet_overrides_round_trip_and_ignore_blank_entries() {
        let mut model = model();
        model.set_quiet_override("Alpha", "  /S  ".into());
        assert_eq!(model.quiet_override_for("Alpha"), Some("/S"));
        model.set_quiet_override("Beta", "   ".into());
        assert_eq!(model.quiet_override_for("Beta"), None);

        model.set_quiet_overrides(BTreeMap::from([(
            "Alpha".to_owned(),
            "/VERYSILENT".to_owned(),
        )]));
        assert_eq!(model.quiet_override_for("Alpha"), Some("/VERYSILENT"));

        model.clear_quiet_override("Alpha");
        assert_eq!(model.quiet_override_for("Alpha"), None);
    }

    #[test]
    fn sorting_and_selection_survive_refresh() {
        let mut model = model();
        model.select_all_filtered();
        assert_eq!(model.selected_count(), 2);
        model.sort_by(SortKey::Name);
        assert_eq!(model.selected_count(), 2);
        model.set_search("alpha".into());
        assert_eq!(model.selected_count(), 2);
        assert_eq!(model.visible_count(), 1);
    }

    #[test]
    fn selection_persists_across_search_changes() {
        let mut model = AppListModel::default();
        let mut zed = AppEntry::new("zed", "Zed", AppSource::Registry);
        zed.estimated_size_bytes = Some(1_000);
        let mut argus = AppEntry::new("argus", "Argus", AppSource::Registry);
        argus.estimated_size_bytes = Some(2_000);
        let mut other = AppEntry::new("other", "Other", AppSource::Registry);
        other.estimated_size_bytes = Some(4_000);
        model.set_apps(vec![zed, argus, other]);

        model.set_search("zed".into());
        assert_eq!(model.visible_count(), 1);
        model.toggle_selection("zed");
        model.set_search("argu".into());
        assert_eq!(model.visible_count(), 1);
        model.toggle_selection("argus");
        model.set_search(String::new());

        assert_eq!(model.visible_count(), 3);
        assert!(model.selected.contains("zed"));
        assert!(model.selected.contains("argus"));
        assert_eq!(model.selected_count(), 2);
        assert_eq!(model.selected_size_bytes(), 3_000);
        assert_eq!(model.selected_apps().len(), 2);
        assert_eq!(model.selected_visible(), 2);
    }

    #[test]
    fn visible_select_all_and_uncheck_leave_off_filter_selection_intact() {
        let mut model = AppListModel::default();
        model.set_apps(vec![app("Alpha"), app("Beta"), app("Gamma")]);
        model.toggle_selection("Alpha");
        model.set_search("beta".into());
        model.select_all_filtered();
        assert!(model.selected.contains("Alpha"));
        assert!(model.selected.contains("Beta"));

        model.toggle_select_all_filtered();
        assert!(model.selected.contains("Alpha"));
        assert!(!model.selected.contains("Beta"));

        model.set_search(String::new());
        model.select_all_filtered();
        model.toggle_select_all_filtered();
        assert!(!model.selected.contains("Alpha"));
        assert!(!model.selected.contains("Beta"));
        assert!(!model.selected.contains("Gamma"));
    }

    #[test]
    fn selected_only_filters_rows_and_auto_clears_when_selection_is_empty() {
        let mut model = AppListModel::default();
        model.set_apps(vec![app("Alpha"), app("Beta"), app("Gamma")]);
        model.set_selected_only(true);
        assert!(
            !model.selected_only,
            "empty selection cannot activate the mode"
        );

        model.toggle_selection("Alpha");
        model.toggle_selection("Gamma");
        model.set_selected_only(true);
        assert!(model.selected_only);
        assert_eq!(model.visible_count(), 2);
        assert!(model.is_filtered_out("Beta"));

        model.set_search("alpha".into());
        assert_eq!(model.visible_count(), 1);
        model.deselect("Alpha");
        assert_eq!(model.selected_count(), 1);
        assert_eq!(model.visible_count(), 0);

        model.set_search(String::new());
        model.deselect("Gamma");
        assert_eq!(model.selected_count(), 0);
        assert!(
            !model.selected_only,
            "mode turns off when selection drops to zero"
        );
        assert_eq!(model.visible_count(), 3);
    }

    #[test]
    fn selected_only_bumps_revision_and_invalidates_flat_rows_cache() {
        use crate::state::grouping::{FlatRow, FlatRowsCache};
        use crate::state::table_prefs::GroupBy;

        let mut model = AppListModel::default();
        model.set_apps(vec![app("Alpha"), app("Beta"), app("Gamma")]);
        model.toggle_selection("Alpha");
        model.toggle_selection("Gamma");
        let mut cache = FlatRowsCache::default();
        let collapsed = BTreeSet::new();
        cache.refresh(
            model.revision,
            &model.apps,
            &model.filtered_indices,
            GroupBy::None,
            &collapsed,
        );
        assert_eq!(cache.rows().len(), 3);

        let before = model.revision;
        model.set_selected_only(true);
        assert!(model.revision > before);
        cache.refresh(
            model.revision,
            &model.apps,
            &model.filtered_indices,
            GroupBy::None,
            &collapsed,
        );
        let visible: Vec<&str> = cache
            .rows()
            .iter()
            .filter_map(|row| match row {
                FlatRow::App(index) => Some(model.apps[*index].id.as_str()),
                FlatRow::Group(_) => None,
            })
            .collect();
        assert_eq!(visible, vec!["Alpha", "Gamma"]);
    }

    #[test]
    fn hidden_apps_cannot_stay_selected_in_the_applications_view() {
        let mut model = AppListModel::default();
        model.set_apps(vec![app("Alpha"), app("Beta")]);
        model.toggle_selection("Beta");
        model.set_selected_only(true);
        assert!(model.selected.contains("Beta"));

        model.hide_apps(&["Beta".to_owned()]);
        assert!(!model.selected.contains("Beta"));
        assert!(!model.selected_only);

        model.show_hidden = true;
        model.recompute();
        model.toggle_selection("Beta");
        assert!(model.selected.contains("Beta"));
        model.show_hidden = false;
        model.recompute();
        assert!(!model.selected.contains("Beta"));
    }

    #[test]
    fn diagnostics_narrow_the_table() {
        let mut model = model();
        model.filters.unsigned_only = true;
        model.recompute();
        assert_eq!(model.visible_count(), 0);
        assert!(model.set_certificate_status("Alpha", CertificateStatus::Unsigned));
        assert_eq!(model.visible_count(), 1);
    }

    #[test]
    fn dead_registry_entries_join_invalid_filter() {
        let mut model = model();
        model.apps[0].uninstall_string = Some("unins000.exe".into());
        model.filters.invalid_only = true;
        model.recompute();
        assert_eq!(model.visible_count(), 1);
        model.set_dead_registry(BTreeMap::from([("Beta".to_string(), true)]));
        assert!(model.is_dead_registry("Beta"));
        assert!(model.dead_registry_install_exists("Beta"));
        assert!(!model.dead_registry_install_exists("Alpha"));
        assert_eq!(model.visible_count(), 2);
        // A rescan that drops the app also drops its cached folder presence.
        model.set_apps(vec![app("Alpha")]);
        assert!(!model.is_dead_registry("Beta"));
        assert!(!model.dead_registry_install_exists("Beta"));
    }

    #[test]
    fn invalid_filter_excludes_orphaned_folders_and_keeps_broken_registry() {
        let mut model = AppListModel::default();
        let mut orphan = AppEntry::new("Orphaned", "Orphaned App", AppSource::Orphaned);
        orphan.is_orphaned = true;
        let mut broken = app("BrokenReg");
        broken.uninstall_string = Some(r"C:\Gone\unins000.exe".into());
        model.set_apps(vec![orphan, broken]);
        model.set_dead_registry(BTreeMap::from([("BrokenReg".to_string(), true)]));
        model.filters.invalid_only = true;
        model.recompute();
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "BrokenReg");

        model.filters.invalid_only = false;
        model.filters.sources = vec![AppSource::Orphaned];
        model.recompute();
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "Orphaned");
    }

    #[test]
    fn focus_clears_when_filtered_out() {
        let mut model = model();
        model.focus("Beta");
        assert_eq!(model.focused_app().map(|app| app.id.as_str()), Some("Beta"));
        model.set_search("alpha".into());
        assert!(model.focused_app().is_none());
    }

    #[test]
    fn refresh_drops_stale_selection_and_inspector_target() {
        let mut model = model();
        model.select_all_filtered();
        model.focus("Beta");
        model.set_apps(vec![app("Alpha")]);
        assert_eq!(
            model
                .selected
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["Alpha"]
        );
        assert!(model.focused.is_none());
    }

    #[test]
    fn notes_participate_in_search() {
        let mut model = model();
        model.set_note("Beta", "custom marker".into());
        model.set_search("marker".into());
        assert_eq!(model.visible_count(), 1);
    }

    #[test]
    fn formats_sizes() {
        assert_eq!(format_size(None), "—");
        assert_eq!(format_size(Some(512)), "512 B");
        assert_eq!(format_size(Some(1536)), "1.5 KB");
    }

    #[test]
    fn caches_formatted_size_and_date_per_app() {
        let mut model = AppListModel::default();
        let mut sized = app("Sized");
        sized.estimated_size_bytes = Some(1536);
        sized.install_date = Some(
            time::Date::from_calendar_date(2026, time::Month::November, 13).expect("valid date"),
        );
        model.set_apps(vec![sized, app("Unsized")]);

        assert_eq!(model.size_text(0), "~1.5 KB");
        assert_eq!(model.date_text(0), "2026-11-13");
        assert_eq!(model.size_text(1), "—");
        assert_eq!(model.date_text(1), "—");
        assert_eq!(model.size_text(99), "—");
    }

    #[test]
    fn hiding_an_app_removes_it_from_the_applications_view() {
        let mut model = model();
        let before = model.revision;
        model.select_all_filtered();
        model.focus("Beta");

        model.hide_apps(&["Beta".to_string()]);

        assert!(model.is_hidden("Beta"));
        assert_eq!(model.hidden_count(), 1);
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.apps[model.filtered_indices[0]].id, "Alpha");
        assert!(!model.selected.contains("Beta"));
        assert!(model.focused.is_none());
        assert!(model.revision > before, "derived views must see the change");
    }

    #[test]
    fn hidden_view_lists_only_hidden_installed_apps() {
        let mut model = model();
        model.hide_apps(&["Beta".to_string()]);
        model.show_hidden = true;
        model.recompute();

        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.apps[model.filtered_indices[0]].id, "Beta");

        // A persisted id whose app is no longer installed stays out of the table.
        let mut hidden = model.hidden_ids().clone();
        hidden.insert("Gone".into());
        model.set_hidden(hidden);
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.hidden_count(), 1);
    }

    #[test]
    fn unhiding_returns_the_app_to_the_applications_view() {
        let mut model = model();
        model.hide_apps(&["Beta".to_string()]);
        model.show_hidden = true;
        model.recompute();

        model.unhide_apps(&["Beta".to_string()]);

        assert!(!model.is_hidden("Beta"));
        assert_eq!(model.visible_count(), 0, "the Hidden tab is empty again");

        model.show_hidden = false;
        model.recompute();
        assert_eq!(model.visible_count(), 2);
        assert_eq!(model.hidden_count(), 0);
    }

    #[test]
    fn hiding_a_row_that_is_not_installed_is_a_no_op() {
        let mut model = model();
        model.hide_apps(&["Ghost".to_string()]);
        assert!(!model.is_hidden("Ghost"));
        assert_eq!(model.hidden_count(), 0);
    }

    fn visible_ids(model: &AppListModel) -> Vec<String> {
        model
            .filtered_indices
            .iter()
            .map(|index| model.apps[*index].id.clone())
            .collect()
    }

    #[test]
    fn shift_click_selects_the_visible_range_between_anchor_and_target() {
        let mut model = model();
        let ids = visible_ids(&model);
        assert_eq!(ids.len(), 2);
        model.toggle_selection(&ids[0]);
        assert_eq!(model.anchor.as_deref(), Some(ids[0].as_str()));

        assert_eq!(model.extend_selection_to(&ids[1]), RangeSelection::Range);
        assert_eq!(model.selected_count(), 2, "both visible rows are selected");
        assert_eq!(model.focused.as_deref(), Some(ids[1].as_str()));
        assert_eq!(
            model.anchor.as_deref(),
            Some(ids[0].as_str()),
            "a range keeps its anchor so repeated Shift+Clicks pivot on it"
        );
    }

    #[test]
    fn shift_click_range_follows_the_filtered_order_not_the_app_order() {
        let mut model = AppListModel::default();
        model.set_apps(vec![
            app("Alpha"),
            app("Bravo"),
            app("Charlie"),
            app("Delta"),
        ]);
        // Sort by name descending so the visible order is the reverse of the vector.
        model.sort = crate::state::sort::SortSpec {
            key: SortKey::Name,
            ascending: false,
        };
        model.recompute();
        let ids = visible_ids(&model);
        assert_eq!(ids, vec!["Delta", "Charlie", "Bravo", "Alpha"]);

        model.toggle_selection("Delta");
        assert_eq!(model.extend_selection_to("Bravo"), RangeSelection::Range);
        assert_eq!(
            model.selected.iter().cloned().collect::<Vec<_>>(),
            vec![
                "Bravo".to_string(),
                "Charlie".to_string(),
                "Delta".to_string()
            ],
            "the range covers visible rows only, in visible order"
        );
        assert!(!model.selected.contains("Alpha"));
    }

    #[test]
    fn shift_click_without_an_anchor_toggles_one_row() {
        let mut model = model();
        let ids = visible_ids(&model);
        assert_eq!(model.extend_selection_to(&ids[0]), RangeSelection::Single);
        assert_eq!(model.selected_count(), 1);
        assert!(model.selected.contains(&ids[0]));
        assert_eq!(
            model.anchor.as_deref(),
            Some(ids[0].as_str()),
            "the fallback seats a fresh anchor"
        );
    }

    #[test]
    fn shift_click_with_a_filtered_out_anchor_falls_back_to_a_single_toggle() {
        let mut model = model();
        model.toggle_selection("Beta");
        model.set_search("alpha".into());
        assert_eq!(
            model.anchor, None,
            "a filtered-out anchor is dropped rather than kept stale"
        );
        assert_eq!(model.extend_selection_to("Alpha"), RangeSelection::Single);
        assert_eq!(
            model
                .selected
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["Alpha", "Beta"],
            "the off-filter selection survives while the filtered anchor falls back to a toggle"
        );
    }

    #[test]
    fn shift_click_on_a_hidden_row_is_ignored() {
        let mut model = model();
        let before = model.selected_count();
        assert_eq!(
            model.extend_selection_to("Not-Installed"),
            RangeSelection::Ignored
        );
        assert_eq!(model.selected_count(), before);
    }

    #[test]
    fn arrow_stepping_walks_the_visible_rows_without_wrapping() {
        let mut model = AppListModel::default();
        model.set_apps(vec![app("Alpha"), app("Bravo"), app("Charlie")]);
        let ids = visible_ids(&model);
        assert_eq!(ids.len(), 3);

        // Nothing focused: Down starts at the first row, Up at the last.
        assert_eq!(model.step_focus(1).as_deref(), Some(ids[0].as_str()));
        assert_eq!(model.step_focus(1).as_deref(), Some(ids[1].as_str()));
        assert_eq!(model.step_focus(1).as_deref(), Some(ids[2].as_str()));
        assert_eq!(
            model.step_focus(1).as_deref(),
            Some(ids[2].as_str()),
            "Down clamps on the last row"
        );
        assert_eq!(model.step_focus(-1).as_deref(), Some(ids[1].as_str()));

        model.focused = None;
        assert_eq!(model.step_focus(-1).as_deref(), Some(ids[2].as_str()));
        for _ in 0..5 {
            model.step_focus(-1);
        }
        assert_eq!(model.focused.as_deref(), Some(ids[0].as_str()));
    }

    #[test]
    fn arrow_stepping_on_an_empty_table_keeps_no_focus() {
        let mut model = AppListModel::default();
        model.set_apps(Vec::new());
        assert_eq!(model.step_focus(1), None);
        assert_eq!(model.step_focus(-1), None);
        assert!(model.focused.is_none());
    }

    #[test]
    fn arrow_stepping_ignores_rows_removed_by_a_filter() {
        let mut model = AppListModel::default();
        model.set_apps(vec![app("Alpha"), app("Bravo")]);
        model.focus("Bravo");
        model.set_search("alpha".into());
        assert!(model.focused.is_none(), "the filter dropped the target");
        assert_eq!(
            model.step_focus(1).as_deref(),
            Some("Alpha"),
            "stepping restarts from the only visible row"
        );
    }

    #[test]
    fn on_demand_verification_updates_one_app_in_place() {
        let mut model = model();
        let before = model.revision;
        model.mark_verifying("Beta");
        assert!(model.is_verifying("Beta"));

        assert!(model.set_certificate_status("Beta", CertificateStatus::Valid));
        assert!(!model.is_verifying("Beta"), "the pending flag clears");
        assert_eq!(
            model.app("Beta").map(|app| app.certificate_status),
            Some(CertificateStatus::Valid)
        );
        assert_eq!(
            model.app("Alpha").map(|app| app.certificate_status),
            Some(CertificateStatus::Unchecked),
            "no other row is touched"
        );
        assert_eq!(
            model.revision, before,
            "an in-place update must not invalidate the ordered view"
        );
        assert!(!model.set_certificate_status("Gone", CertificateStatus::Valid));
    }

    #[test]
    fn certificate_status_recompute_honors_unsigned_only_filter() {
        let mut model = model();
        model.filters.unsigned_only = true;
        model.recompute();
        // Both fixture apps start Unchecked, so the unsigned-only view is empty.
        assert_eq!(model.visible_count(), 0);

        assert!(model.set_certificate_status("Beta", CertificateStatus::Unsigned));
        assert_eq!(model.visible_count(), 1);
        assert_eq!(visible_ids(&model), vec!["Beta"]);

        assert!(model.set_certificate_status("Alpha", CertificateStatus::Unsigned));
        assert_eq!(visible_ids(&model), vec!["Alpha", "Beta"]);

        // Leaving Unsigned drops the app back out of the view.
        assert!(model.set_certificate_status("Beta", CertificateStatus::Valid));
        assert_eq!(visible_ids(&model), vec!["Alpha"]);
    }

    #[test]
    fn certificate_status_recompute_reorders_certificate_sort() {
        let mut model = model();
        model
            .apps
            .iter_mut()
            .find(|app| app.id == "Alpha")
            .expect("the fixture Alpha")
            .certificate_status = CertificateStatus::Invalid;
        // Beta stays Unchecked. Ascending ranks: Valid < Invalid < Unsigned
        // < Unchecked, so Alpha (Invalid) precedes Beta (Unchecked).
        model.sort = crate::state::sort::SortSpec {
            key: SortKey::Certificate,
            ascending: true,
        };
        model.recompute();
        assert_eq!(visible_ids(&model), vec!["Alpha", "Beta"]);

        assert!(model.set_certificate_status("Beta", CertificateStatus::Valid));
        assert_eq!(
            visible_ids(&model),
            vec!["Beta", "Alpha"],
            "Valid now ranks Beta ahead of Invalid Alpha"
        );
    }

    #[test]
    fn boot_sort_reorders_when_startup_presence_arrives() {
        use crate::state::startup::StartupLinkIndex;
        use rbu_core::{StartupEntry, StartupScope, StartupSource};

        let mut model = AppListModel::default();
        let mut apps = vec![
            AppEntry::new("none", "None", AppSource::Registry),
            AppEntry::new("disabled", "Disabled", AppSource::Registry),
            AppEntry::new("enabled", "Enabled", AppSource::Registry),
        ];
        for app in &mut apps {
            app.install_location = Some(PathBuf::from(format!(r"C:\Apps\{}", app.id)));
        }
        model.set_apps(apps);
        model.sort = SortSpec {
            key: SortKey::Boot,
            ascending: true,
        };
        model.recompute();
        let entry = |name: &str, app: &str, enabled: bool| {
            StartupEntry::new(
                name,
                format!(r"C:\Apps\{app}\{name}.exe"),
                StartupSource::Run,
                StartupScope::User,
                enabled,
                "HKCU\\...\\Run",
            )
        };
        let entries = vec![
            entry("disabled-one", "disabled", false),
            entry("enabled-one", "enabled", true),
            entry("enabled-two", "enabled", true),
        ];
        model.set_startup_links(StartupLinkIndex::build(&entries, model.install_owners()));
        assert_eq!(
            visible_ids(&model),
            vec!["enabled", "disabled", "none"],
            "Boot ascending ranks enabled, disabled, then unlinked apps"
        );
    }

    #[test]
    fn refresh_drops_verifying_and_anchor_state_for_vanished_apps() {
        let mut model = model();
        model.mark_verifying("Beta");
        model.toggle_selection("Beta");
        model.set_apps(vec![app("Alpha")]);
        assert!(!model.is_verifying("Beta"));
        assert_eq!(model.anchor, None);
    }

    #[test]
    fn uninstaller_paths_gate_the_row_actions() {
        let mut model = model();
        assert!(!model.has_uninstaller("Beta"));
        let mut paths = BTreeMap::new();
        paths.insert("Beta".to_string(), PathBuf::from(r"C:\Demo\unins000.exe"));
        model.set_uninstaller_paths(paths);
        assert!(model.has_uninstaller("Beta"));
        assert!(!model.has_uninstaller("Alpha"));
    }

    #[test]
    fn percent_encode_keeps_only_unreserved_characters() {
        assert_eq!(
            super::percent_encode("Rust-Bulk_Uninstaller.1~2"),
            "Rust-Bulk_Uninstaller.1~2"
        );
        assert_eq!(super::percent_encode("a b"), "a%20b");
        assert_eq!(super::percent_encode("C++"), "C%2B%2B");
        assert_eq!(super::percent_encode("say \"hi\""), "say%20%22hi%22");
        assert_eq!(super::percent_encode("a&b=c#d"), "a%26b%3Dc%23d");
        assert_eq!(super::percent_encode("100%"), "100%25");
        assert_eq!(super::percent_encode("Café"), "Caf%C3%A9");
        assert_eq!(
            super::percent_encode("日本語"),
            "%E6%97%A5%E6%9C%AC%E8%AA%9E"
        );
        assert_eq!(super::percent_encode(""), "");
    }

    #[test]
    fn web_search_url_is_https_and_fully_encoded_for_each_explicit_engine() {
        use crate::state::settings::SearchEngine;

        let mut beta = app("Notepad++");
        beta.publisher = Some("Don Ho & Friends".to_owned());
        let query = super::web_search_query(&beta);
        let encoded = "Notepad%2B%2B%20Don%20Ho%20%26%20Friends%20windows";
        for (engine, base) in [
            (SearchEngine::Google, "https://www.google.com/search?q="),
            (SearchEngine::DuckDuckGo, "https://duckduckgo.com/?q="),
            (SearchEngine::Brave, "https://search.brave.com/search?q="),
            (SearchEngine::Bing, "https://www.bing.com/search?q="),
        ] {
            let url = super::web_search_url(engine, &query).expect("explicit engine URL");
            assert!(url.starts_with("https://"), "only https URLs are opened");
            assert_eq!(url, format!("{base}{encoded}"), "{engine:?}");
            assert!(
                !url.contains(' '),
                "an unencoded space would truncate the query"
            );
            assert_eq!(url.matches('?').count(), 1, "one query string only");
            assert_eq!(url.matches('&').count(), 0, "no smuggled parameter");
        }
        assert_eq!(
            super::web_search_url(SearchEngine::BrowserDefault, &query),
            None,
            "default browser uses native search, not a hardcoded URL"
        );
        assert_eq!(
            super::web_search_url(SearchEngine::Google, "  A\nB\t ").as_deref(),
            Some("https://www.google.com/search?q=AB")
        );
    }

    #[test]
    fn web_search_url_omits_an_absent_or_blank_publisher() {
        let plain = app("Alpha");
        assert_eq!(super::web_search_query(&plain), "Alpha windows".to_owned());

        let mut blank = app("Bravo");
        blank.publisher = Some("   ".to_owned());
        assert_eq!(super::web_search_query(&blank), "Bravo windows".to_owned());
    }

    fn id_of(model: &AppListModel, name: &str) -> String {
        model
            .apps
            .iter()
            .find(|app| app.display_name == name)
            .expect("the fixture app")
            .id
            .clone()
    }

    #[test]
    fn reveal_clears_whatever_hid_the_app_and_focuses_it() {
        let mut model = model();
        let alpha = id_of(&model, "Alpha");

        // The search, the chips and the hidden flag each hide the app on their own.
        model.set_search("beta".into());
        assert!(model.row_index(&alpha).is_none());
        let outcome = model.reveal(&alpha).expect("revealed while filtered");
        assert!(outcome.adjusted_filters);
        assert!(model.search.is_empty());
        assert_eq!(model.filters.active_count(), 0);
        assert_eq!(model.focused.as_deref(), Some(alpha.as_str()));
        assert!(model.row_index(&alpha).is_some());

        // A hidden app is unhidden by the same jump.
        model.hide_apps(std::slice::from_ref(&alpha));
        assert!(model.row_index(&alpha).is_none());
        let outcome = model.reveal(&alpha).expect("revealed while hidden");
        assert!(outcome.adjusted_filters);
        assert!(model.row_index(&alpha).is_some());
        assert!(!model.is_hidden(&alpha));
        assert_eq!(model.focused.as_deref(), Some(alpha.as_str()));
    }

    #[test]
    fn reveal_reports_an_app_the_last_scan_dropped() {
        let mut model = model();
        model.set_search("alpha".into());
        let before = model.search.clone();
        assert!(model.reveal("gone:1").is_none());
        assert_eq!(model.search, before, "a dead end must not clear the view");
        assert_eq!(model.focused, None);
    }

    #[test]
    fn reveal_preserves_filters_that_do_not_hide_the_target() {
        let mut model = model();
        let alpha = id_of(&model, "Alpha");
        model.filters.show_store = false;
        model.filters.show_orphaned = false;
        model.filters.show_windows_updates = true;
        model.filters.sources = vec![AppSource::Msi];
        model.filters.drives = vec!['Z'];
        model.filters.unsigned_only = true;
        model.toggle_selection("Beta");
        model.selected_only = true;
        model.set_search("no-such-app".into());
        model.recompute();
        assert!(model.row_index(&alpha).is_none());

        let outcome = model.reveal(&alpha).expect("Alpha can be revealed");
        assert!(outcome.adjusted_filters);
        assert!(model.search.is_empty());
        assert!(model.filters.sources.is_empty());
        assert!(model.filters.drives.is_empty());
        assert!(!model.filters.unsigned_only);
        assert!(
            !model.selected_only,
            "selected-only view cleared for the target"
        );
        assert!(
            !model.filters.show_store
                && !model.filters.show_orphaned
                && model.filters.show_windows_updates
                && model.filters.hide_system,
            "unrelated filters stay exactly as the user set them"
        );
        assert_eq!(model.focused.as_deref(), Some(alpha.as_str()));
        let again = model.reveal(&alpha).expect("already visible");
        assert!(!again.adjusted_filters);
    }

    #[test]
    fn install_owners_link_a_startup_command_to_its_app() {
        let mut model = AppListModel::default();
        let mut game = app("Game");
        game.install_location = Some(PathBuf::from(r"C:\Games\Game"));
        let mut launcher = app("Launcher");
        launcher.install_location = Some(PathBuf::from(r"C:\Games"));
        model.set_apps(vec![launcher, game.clone()]);

        // The nested root wins, and a quoted command with arguments still resolves.
        let owner = model
            .install_owners()
            .owner_of_command(r#""C:\Games\Game\game.exe" --play"#);
        assert_eq!(owner, Some((game.id.as_str(), "Game")));

        // A sibling belongs to the launcher above it.
        let sibling = model
            .install_owners()
            .owner_of_command(r"C:\Games\Other\other.exe");
        assert_eq!(sibling.map(|(_, name)| name), Some("Launcher"));
    }

    #[test]
    fn background_signature_updates_in_place_respects_filters_and_keeps_anchor() {
        let mut model = AppListModel::default();
        model.set_apps(vec![app("Alpha"), app("Beta")]);
        model.focus("Alpha");
        model.toggle_selection("Beta");
        model.mark_verifying("Alpha");
        let before = model.revision;

        assert!(!model.apply_background_signature("missing", CertificateStatus::Valid));
        assert!(
            !model.apply_background_signature("Alpha", CertificateStatus::Unchecked),
            "unchanged status is a no-op"
        );
        assert_eq!(model.revision, before);

        assert!(model.apply_background_signature("Alpha", CertificateStatus::Valid));
        let alpha = model.app("Alpha").unwrap();
        assert_eq!(alpha.certificate_status, CertificateStatus::Valid);
        assert_eq!(model.revision, before + 1);
        // Manual verifying spinner is owned by the on-demand flow only.
        assert!(model.is_verifying("Alpha"));
        assert_eq!(model.selected, BTreeSet::from(["Beta".to_owned()]));
        assert_eq!(model.focused.as_deref(), Some("Alpha"));
        assert_eq!(model.anchor.as_deref(), Some("Beta"));

        // With the Unsigned filter active, a background Unsigned result makes the
        // app visible and prunes selection/focus that the new view excludes.
        model.filters.unsigned_only = true;
        model.recompute();
        assert_eq!(model.visible_count(), 0);
        model.focus("Alpha");
        assert!(model.apply_background_signature("Beta", CertificateStatus::Unsigned));
        assert_eq!(
            model
                .filtered_indices
                .iter()
                .map(|index| model.apps[*index].id.as_str())
                .collect::<Vec<_>>(),
            vec!["Beta"]
        );
        assert!(!model.selected.contains("Alpha"));
        assert_eq!(model.focused, None);
    }

    #[test]
    fn background_size_updates_texts_totals_sort_and_preserves_selection() {
        let measure = |id: &str, program| {
            vec![(
                id.to_string(),
                rbu_core::model::DiskUsage {
                    program,
                    ..Default::default()
                },
            )]
        };
        let mut model = AppListModel::default();
        model.set_apps(vec![app("Alpha"), app("Beta")]);
        model.toggle_selection("Alpha");
        model.focus("Beta");
        model.anchor = Some("Alpha".to_owned());
        assert!(!model.has_sized());
        assert_eq!(model.size_text(0), "—");
        let before = model.revision;

        assert!(model.apply_storage(measure("Alpha", 2048)));
        assert_eq!(model.size_text(0), format_size(Some(2048)));
        assert!(model.has_sized());
        assert_eq!(model.sized_visible(), 1);
        assert_eq!(model.visible_total_bytes(), 2048);
        assert_eq!(model.revision, before + 1);
        assert!(model.selected.contains("Alpha"));
        assert_eq!(model.focused.as_deref(), Some("Beta"));
        assert_eq!(model.anchor.as_deref(), Some("Alpha"));
        assert!(!model.apply_storage(measure("Alpha", 2048)));
        assert!(!model.apply_storage(measure("missing", 10)));

        // Sorting by Size re-runs recompute (reorder) without losing selection.
        model.sort = SortSpec {
            key: SortKey::Size,
            ascending: true,
        };
        model.recompute();
        assert!(model.apply_storage(measure("Beta", 4096)));
        assert_eq!(
            model
                .filtered_indices
                .iter()
                .map(|index| model.apps[*index].id.as_str())
                .collect::<Vec<_>>(),
            vec!["Alpha", "Beta"]
        );
        assert_eq!(model.size_text(1), format_size(Some(4096)));
        assert_eq!(model.visible_total_bytes(), 6144);
        assert_eq!(model.sized_visible(), 2);
        assert!(model.selected.contains("Alpha"));
        assert_eq!(model.focused.as_deref(), Some("Beta"));
        assert_eq!(model.anchor.as_deref(), Some("Alpha"));
    }

    #[test]
    fn focus_and_shift_range_follow_flattened_leaf_rows_across_groups() {
        use crate::state::grouping::{flatten, FlatRow};
        use crate::state::table_prefs::GroupBy;

        let mut model = AppListModel::default();
        model.set_apps(vec![
            app("Alpha"),
            app("Beta"),
            AppEntry::new("Gamma", "Gamma", AppSource::Msi),
        ]);
        let leaves = |model: &AppListModel, collapsed: &BTreeSet<String>| -> Vec<usize> {
            flatten(
                &model.apps,
                &model.filtered_indices,
                GroupBy::Source,
                collapsed,
            )
            .into_iter()
            .filter_map(|row| match row {
                FlatRow::App(index) => Some(index),
                FlatRow::Group(_) => None,
            })
            .collect()
        };

        let none = BTreeSet::new();
        let expanded = leaves(&model, &none);
        assert_eq!(expanded, vec![0, 1, 2]);
        model.focus("Alpha");
        assert_eq!(model.step_focus_in(&expanded, 1).as_deref(), Some("Beta"));
        assert_eq!(model.step_focus_in(&expanded, 1).as_deref(), Some("Gamma"));
        assert_eq!(model.step_focus_in(&expanded, 1).as_deref(), Some("Gamma"));

        // Anchor on the first leaf; Shift range spans the two visible leaves
        // between Registry and MSI (group headers contribute no selectable row).
        model.focus("Alpha");
        model.anchor = Some("Alpha".to_owned());
        model.selected.clear();
        assert_eq!(
            model.extend_selection_in(&expanded, "Gamma"),
            RangeSelection::Range
        );
        assert_eq!(
            model.selected,
            BTreeSet::from(["Alpha".to_owned(), "Beta".to_owned(), "Gamma".to_owned()])
        );

        // Collapsing Registry removes its two apps from keyboard/Space/shift
        // navigation, and focus stepping restarts at the first visible leaf.
        let mut collapsed = BTreeSet::new();
        collapsed.insert("source:registry".to_owned());
        let hidden = leaves(&model, &collapsed);
        assert_eq!(hidden, vec![2]);
        model.focus("Beta");
        assert_eq!(model.step_focus_in(&hidden, 1).as_deref(), Some("Gamma"));
        assert_eq!(model.step_focus_in(&hidden, -1).as_deref(), Some("Gamma"));

        // Ctrl+A still selects every filtered app, including collapsed ones.
        model.selected.clear();
        model.select_all_filtered();
        assert_eq!(model.selected.len(), 3);
    }

    #[test]
    fn invalid_regex_preserves_last_valid_query_selection_and_rows() {
        let mut model = AppListModel::default();
        let mut alpha = app("Alpha");
        alpha.publisher = Some("Acme".into());
        alpha.install_location = Some(PathBuf::from(r"C:\Tools\Alpha"));
        let mut beta = app("Beta");
        beta.publisher = Some("Bravo".into());
        model.set_apps(vec![alpha, beta]);
        model.select_only("Alpha");
        model.focus("Alpha");

        model.set_search_options(SearchOptions {
            field: SearchField::Name,
            mode: SearchMode::Regex,
            invert: false,
        });
        model.set_search("^alp".into());
        assert!(model.search_error.is_none());
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "Alpha");

        model.set_search("(".into());
        assert!(
            model
                .search_error
                .as_deref()
                .is_some_and(|error| !error.is_empty()),
            "invalid regex exposes a human-readable error"
        );
        // Last valid compiled query (^alp) still filters the table, and the
        // selection/focus survive the half-typed pattern.
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "Alpha");
        assert!(model.selected.contains("Alpha"));
        assert_eq!(model.focused.as_deref(), Some("Alpha"));

        model.set_search(String::new());
        assert!(model.search_error.is_none(), "clearing resets the error");
        assert_eq!(model.visible_count(), 2);
    }

    #[test]
    fn invalid_regex_without_a_prior_valid_query_keeps_every_row() {
        let mut model = model();
        let baseline = model.visible_count();
        model.select_only("Alpha");
        model.set_search_options(SearchOptions {
            field: SearchField::Name,
            mode: SearchMode::Regex,
            invert: false,
        });
        model.set_search("(".into());
        assert!(model.search_error.is_some());
        assert_eq!(model.visible_count(), baseline);
        assert!(model.selected.contains("Alpha"));
    }

    #[test]
    fn search_option_changes_recompile_and_bump_revision_for_flat_rows_cache() {
        let mut model = model();
        model.set_search("Alpha".into());
        assert_eq!(model.visible_count(), 1);
        let before = model.revision;
        model.set_search_options(SearchOptions {
            field: SearchField::Any,
            mode: SearchMode::Contains,
            invert: true,
        });
        assert!(
            model.revision > before,
            "options must invalidate derived caches"
        );
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "Beta");
        assert!(model.search_error.is_none());
    }

    #[test]
    fn force_block_reason_names_the_refusal_category() {
        let mut store = AppEntry::new("store", "Store App", AppSource::AppX);
        store.install_location = Some(PathBuf::from(r"C:\Apps\Store"));
        let reason = super::force_block_reason(&store, false).expect("Store apps are blocked");
        assert!(reason.contains("Store/AppX"), "{reason}");
        let mut registry = app("Plain");
        registry.install_location = Some(PathBuf::from(r"C:\Apps\Plain"));
        assert!(super::force_block_reason(&registry, false).is_none());
        let protected = super::force_block_reason(&registry, true).expect("protected is blocked");
        assert!(protected.contains("protected"), "{protected}");
    }

    #[test]
    fn local_tags_filter_visible_rows_and_count_as_an_active_filter() {
        use crate::state::filters::AppTag;

        let mut model = model();
        model.load_tags(BTreeMap::from([
            ("Beta".to_string(), BTreeSet::from([AppTag::Safe])),
            ("Alpha".to_string(), BTreeSet::from([AppTag::Bloatware])),
        ]));
        model.filters.tag_filter = Some(AppTag::Bloatware);
        model.recompute();
        assert_eq!(model.filters.active_count(), 1);
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "Alpha");

        model.filters.tag_filter = Some(AppTag::Caution);
        model.recompute();
        assert_eq!(model.visible_count(), 0);
        model.filters.tag_filter = None;
        model.recompute();
        assert_eq!(model.visible_count(), 2);
    }

    #[test]
    fn set_tags_immediately_updates_active_tag_filter_and_excludes_untagged() {
        use crate::state::filters::AppTag;

        let mut model = AppListModel::default();
        model.set_apps(vec![app("Alpha"), app("Beta"), app("Gamma")]);
        model.filters.tag_filter = Some(AppTag::Safe);
        model.recompute();
        assert_eq!(model.visible_count(), 0);
        assert_eq!(model.tag_count(AppTag::Safe), 0);

        model.set_tags("Alpha", BTreeSet::from([AppTag::Safe]));
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "Alpha");
        assert_eq!(model.tag_count(AppTag::Safe), 1);
        assert_eq!(model.tag_count(AppTag::Bloatware), 0);

        model.set_tags("Beta", BTreeSet::from([AppTag::Caution]));
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.tag_count(AppTag::Safe), 1);
        assert_eq!(model.tag_count(AppTag::Caution), 1);

        // Tags survive a rescan: a fresh catalog with the same stable app id
        // still matches, while newly discovered untagged apps stay excluded.
        model.set_apps(vec![app("Alpha"), app("Delta")]);
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "Alpha");
        assert_eq!(model.tag_count(AppTag::Safe), 1);

        model.set_tags("Alpha", BTreeSet::new());
        assert_eq!(model.visible_count(), 0);
        assert_eq!(model.tag_count(AppTag::Safe), 0);
    }

    #[test]
    fn indexed_search_preserves_unicode_case_folding_fields_invert_and_empty_query() {
        let mut cafe = AppEntry::new("cafe", "Café Suite", AppSource::Registry);
        cafe.publisher = Some("Éditeur Crème".into());
        cafe.install_location = Some(PathBuf::from(r"C:\Apps\Café"));
        cafe.registry_key = Some(RegistryKey::new(
            RegistryHive::Hkcu,
            RegistryView::Native64,
            r"Software\Éditeur\Composant",
        ));
        let mut vendor = AppEntry::new("vendor", "Vendor Suite", AppSource::Msi);
        vendor.publisher = Some("Publisher One".into());
        vendor.install_location = Some(PathBuf::from(r"C:\Apps\Vendor"));
        let mut model = AppListModel::default();
        model.set_apps(vec![cafe, vendor]);

        model.set_search("CAFÉ".into());
        assert_eq!(visible_ids(&model), vec!["cafe"]);

        model.set_search_options(SearchOptions {
            field: SearchField::Name,
            mode: SearchMode::Exact,
            invert: false,
        });
        model.set_search("CAFÉ SUITE".into());
        assert_eq!(visible_ids(&model), vec!["cafe"]);
        model.set_search("ÉDITEUR".into());
        assert!(model.filtered_indices.is_empty());

        model.set_search_options(SearchOptions {
            field: SearchField::Publisher,
            mode: SearchMode::Contains,
            invert: false,
        });
        model.set_search("éditeur".into());
        assert_eq!(visible_ids(&model), vec!["cafe"]);

        model.set_search_options(SearchOptions {
            field: SearchField::Path,
            mode: SearchMode::Contains,
            invert: false,
        });
        model.set_search("café".into());
        assert_eq!(visible_ids(&model), vec!["cafe"]);

        model.set_search_options(SearchOptions {
            field: SearchField::Registry,
            mode: SearchMode::Contains,
            invert: false,
        });
        model.set_search(r"software\éditeur".into());
        assert_eq!(visible_ids(&model), vec!["cafe"]);

        model.set_search_options(SearchOptions {
            field: SearchField::Any,
            mode: SearchMode::Regex,
            invert: false,
        });
        model.set_search(r"^café\s+suite$".into());
        assert!(model.search_error.is_none());
        assert_eq!(visible_ids(&model), vec!["cafe"]);

        model.set_search_options(SearchOptions {
            field: SearchField::Any,
            mode: SearchMode::Contains,
            invert: true,
        });
        model.set_search("CAFÉ".into());
        assert_eq!(visible_ids(&model), vec!["vendor"]);
        model.set_search("   ".into());
        assert_eq!(visible_ids(&model), vec!["cafe", "vendor"]);
    }

    #[test]
    fn prepared_search_index_rebuilds_on_note_rescan_hidden_and_filter_changes() {
        let mut beta = app("Beta");
        beta.publisher = Some("Old Publisher".into());
        let mut model = AppListModel::default();
        model.set_apps(vec![app("Alpha"), beta]);
        model.set_search("old publisher".into());
        assert_eq!(visible_ids(&model), vec!["Beta"]);

        model.set_search("marker".into());
        model.set_note("Beta", "fresh marker".into());
        assert_eq!(visible_ids(&model), vec!["Beta"]);
        model.set_note("Beta", String::new());
        assert!(model.filtered_indices.is_empty());

        // A rescan replaces the prepared index under the active query.
        let mut gamma = app("Gamma");
        gamma.publisher = Some("Fresh Marker".into());
        model.set_apps(vec![gamma]);
        assert_eq!(visible_ids(&model), vec!["Gamma"]);
        model.set_apps(vec![app("Delta")]);
        assert!(model.filtered_indices.is_empty());

        model.set_search(String::new());
        let mut system = app("System");
        system.is_system_component = true;
        model.set_apps(vec![app("Alpha"), system]);
        assert_eq!(visible_ids(&model), vec!["Alpha"]);
        model.filters.hide_system = false;
        model.recompute();
        assert_eq!(visible_ids(&model), vec!["Alpha", "System"]);
        model.filters.hide_system = true;
        model.recompute();
        assert_eq!(visible_ids(&model), vec!["Alpha"]);

        model.set_hidden(BTreeSet::from(["Alpha".to_owned()]));
        assert!(model.filtered_indices.is_empty());
        model.set_hidden(BTreeSet::new());
        assert_eq!(visible_ids(&model), vec!["Alpha"]);
    }
}

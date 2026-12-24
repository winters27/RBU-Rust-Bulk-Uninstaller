//! Deterministic sorting, search and chip filtering for the Startup Manager.
//!
//! Everything here is pure so the table's ordering and row set can be tested
//! without a window; [`StartupView`] memoizes the result for the repaint loop.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use rbu_core::util::InstallOwnerIndex;
use rbu_core::{StartupEntry, StartupScope, StartupSource};

use crate::state::sort::SortDirection;
use crate::state::table_nav::{range_bounds, RangeSelection};

/// Sortable columns of the Startup table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StartupSortColumn {
    /// The `Status` column: ascending puts enabled entries first.
    Enabled,
    #[default]
    Name,
    Command,
    Source,
    Scope,
}

impl StartupSortColumn {
    pub fn label(self) -> &'static str {
        match self {
            Self::Enabled => "Status",
            Self::Name => "Name",
            Self::Command => "Command",
            Self::Source => "Source",
            Self::Scope => "Scope",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StartupSort {
    pub column: StartupSortColumn,
    pub direction: SortDirection,
}

impl StartupSort {
    /// Re-selecting the active column reverses it; a new column starts ascending.
    pub fn toggle(&mut self, column: StartupSortColumn) {
        if self.column == column {
            self.direction = self.direction.toggled();
        } else {
            self.column = column;
            self.direction = SortDirection::Asc;
        }
    }
}

/// Every Startup source in sidebar order. Shared by the sidebar rows and the
/// table's source-pill lookup.
pub const STARTUP_SOURCES: [StartupSource; 4] = [
    StartupSource::Run,
    StartupSource::RunOnce,
    StartupSource::StartupFolder,
    StartupSource::ScheduledTask,
];

pub fn startup_source_index(source: StartupSource) -> usize {
    match source {
        StartupSource::Run => 0,
        StartupSource::RunOnce => 1,
        StartupSource::StartupFolder => 2,
        StartupSource::ScheduledTask => 3,
    }
}

fn startup_source_bit(source: StartupSource) -> u8 {
    1 << startup_source_index(source)
}

/// Quick-filter chips. `enabled` is `Some(true)` for the Enabled chip and
/// `Some(false)` for Disabled; `warnings_only` narrows to entries whose local
/// startup target is missing; `scope` narrows to one startup scope; `sources`
/// is a bitmask where zero means every source is included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupFilterChip {
    Enabled(bool),
    Warnings,
    Scope(StartupScope),
    Source(StartupSource),
}

impl StartupFilterChip {
    pub fn label(self) -> String {
        match self {
            Self::Enabled(true) => "Enabled".to_owned(),
            Self::Enabled(false) => "Disabled".to_owned(),
            Self::Warnings => "Warnings".to_owned(),
            Self::Scope(scope) => format!("Scope: {}", scope_label(scope)),
            Self::Source(source) => format!("Source: {}", source_label(source)),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StartupFilters {
    pub enabled: Option<bool>,
    pub warnings_only: bool,
    pub scope: Option<StartupScope>,
    pub sources: u8,
}

impl StartupFilters {
    pub fn active_chips(self) -> Vec<StartupFilterChip> {
        let mut chips = Vec::new();
        if let Some(enabled) = self.enabled {
            chips.push(StartupFilterChip::Enabled(enabled));
        }
        if self.warnings_only {
            chips.push(StartupFilterChip::Warnings);
        }
        if let Some(scope) = self.scope {
            chips.push(StartupFilterChip::Scope(scope));
        }
        for source in STARTUP_SOURCES {
            if self.sources & startup_source_bit(source) != 0 {
                chips.push(StartupFilterChip::Source(source));
            }
        }
        chips
    }

    pub fn clear_chip(&mut self, chip: StartupFilterChip) {
        match chip {
            StartupFilterChip::Enabled(enabled) if self.enabled == Some(enabled) => {
                self.enabled = None
            }
            StartupFilterChip::Enabled(_) => {}
            StartupFilterChip::Warnings => self.warnings_only = false,
            StartupFilterChip::Scope(scope) if self.scope == Some(scope) => self.scope = None,
            StartupFilterChip::Scope(_) => {}
            StartupFilterChip::Source(source) => {
                self.sources &= !startup_source_bit(source);
            }
        }
    }

    /// Active chips, for the "Clear filters" affordance.
    pub fn active_count(self) -> usize {
        self.active_chips().len()
    }

    pub fn matches(self, entry: &StartupEntry) -> bool {
        self.matches_with_warning(entry, false)
    }

    pub fn matches_with_warning(self, entry: &StartupEntry, warning: bool) -> bool {
        self.enabled.is_none_or(|enabled| entry.enabled == enabled)
            && (!self.warnings_only || warning)
            && self.scope.is_none_or(|scope| entry.scope == scope)
            && self.matches_source(entry.source)
    }

    pub fn matches_source(self, source: StartupSource) -> bool {
        self.sources == 0 || self.sources & startup_source_bit(source) != 0
    }

    pub fn source_active(self, source: StartupSource) -> bool {
        self.matches_source(source)
    }

    pub fn toggle_source(&mut self, source: StartupSource) {
        self.sources ^= startup_source_bit(source);
    }

    pub fn clear_sources(&mut self) {
        self.sources = 0;
    }

    pub fn only_source(&mut self, source: StartupSource) {
        self.sources = startup_source_bit(source);
    }

    pub fn source_is_only(self, source: StartupSource) -> bool {
        self.sources == startup_source_bit(source)
    }
}

pub fn scope_label(scope: StartupScope) -> &'static str {
    match scope {
        StartupScope::User => "User",
        StartupScope::Machine => "Machine",
    }
}

/// Compact pill label: the full [`StartupSource::label`] overflows its column.
pub fn source_label(source: StartupSource) -> &'static str {
    match source {
        StartupSource::Run => "Run",
        StartupSource::RunOnce => "RunOnce",
        StartupSource::StartupFolder => "Folder",
        StartupSource::ScheduledTask => "Task",
    }
}

fn compare(left: &StartupEntry, right: &StartupEntry, column: StartupSortColumn) -> Ordering {
    match column {
        // Ascending puts enabled entries first.
        StartupSortColumn::Enabled => right.enabled.cmp(&left.enabled),
        StartupSortColumn::Name => rbu_core::util::cmp_ignore_case(&left.name, &right.name),
        StartupSortColumn::Command => {
            rbu_core::util::cmp_ignore_case(&left.command, &right.command)
        }
        StartupSortColumn::Source => {
            rbu_core::util::cmp_ignore_case(source_label(left.source), source_label(right.source))
        }
        StartupSortColumn::Scope => {
            rbu_core::util::cmp_ignore_case(scope_label(left.scope), scope_label(right.scope))
        }
    }
}

/// Sorts entry indices in place.
///
/// Only the column comparison is reversed for `Desc`; the case-insensitive
/// name and the stable id always break ties, so equal rows never swap between
/// frames.
pub fn sort_indices(entries: &[StartupEntry], indices: &mut [usize], sort: StartupSort) {
    indices.sort_by(|left, right| {
        let left = &entries[*left];
        let right = &entries[*right];
        let ordering = compare(left, right, sort.column);
        let ordering = if sort.direction.is_ascending() {
            ordering
        } else {
            ordering.reverse()
        };
        ordering
            .then_with(|| rbu_core::util::cmp_ignore_case(&left.name, &right.name))
            .then_with(|| left.id.cmp(&right.id))
    });
}

/// Whitespace-separated terms, all of which must appear in the entry.
fn search_terms(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

fn matches_search(entry: &StartupEntry, terms: &[String]) -> bool {
    if terms.is_empty() {
        return true;
    }
    // Everything the row shows is searchable, including the pill labels.
    let haystack = format!(
        "{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
        entry.name,
        entry.command,
        entry.location,
        source_label(entry.source),
        scope_label(entry.scope)
    )
    .to_lowercase();
    terms.iter().all(|term| haystack.contains(term))
}

/// Whether one Startup row satisfies the current search box.
pub(crate) fn matches_search_query(entry: &StartupEntry, query: &str) -> bool {
    matches_search(entry, &search_terms(query))
}

/// A Startup entry is flagged when its command names a filesystem target that
/// does not exist on disk. Bare commands such as `rundll32.exe` or shell
/// indirections are left alone because their target is resolved elsewhere.
pub fn entry_has_warning(entry: &StartupEntry) -> bool {
    if entry.missing_target.is_some() {
        return true;
    }
    if entry.launch_path.is_some() {
        return false;
    }
    let command = entry.command.trim();
    if command.is_empty() {
        return true;
    }
    rbu_core::util::exe_path_from_command(command)
        .is_some_and(|path| path.is_absolute() && rbu_win32::startup::confirmed_missing(&path))
}

/// Ids of entries whose local startup target is missing.
pub fn startup_warning_ids(entries: &[StartupEntry]) -> BTreeSet<String> {
    entries
        .iter()
        .filter(|entry| entry_has_warning(entry))
        .map(|entry| entry.id.clone())
        .collect()
}

/// Facet counts for the Startup sidebar, each computed while ignoring its own
/// filter group so toggling one facet never zeroes its siblings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StartupSidebarCounts {
    pub enabled: usize,
    pub disabled: usize,
    pub warnings: usize,
    pub user: usize,
    pub machine: usize,
    pub sources: [usize; 4],
}

pub fn sidebar_counts(
    entries: &[StartupEntry],
    query: &str,
    filters: StartupFilters,
    warnings: &BTreeSet<String>,
) -> StartupSidebarCounts {
    let terms = search_terms(query);
    let mut counts = StartupSidebarCounts::default();
    for entry in entries {
        if !matches_search(entry, &terms) {
            continue;
        }
        let warning = warnings.contains(&entry.id);
        let status_ok = filters
            .enabled
            .is_none_or(|enabled| entry.enabled == enabled)
            && (!filters.warnings_only || warning);
        let scope_ok = filters.scope.is_none_or(|scope| entry.scope == scope);
        let source_ok = filters.matches_source(entry.source);
        if scope_ok && source_ok {
            if entry.enabled {
                counts.enabled += 1;
            } else {
                counts.disabled += 1;
            }
            if warning {
                counts.warnings += 1;
            }
        }
        if status_ok && source_ok {
            match entry.scope {
                StartupScope::User => counts.user += 1,
                StartupScope::Machine => counts.machine += 1,
            }
        }
        if status_ok && scope_ok {
            counts.sources[startup_source_index(entry.source)] += 1;
        }
    }
    counts
}

/// Filtered, then sorted, row indices for one query/chip/sort combination.
pub fn view_indices(
    entries: &[StartupEntry],
    query: &str,
    filters: StartupFilters,
    sort: StartupSort,
) -> Vec<usize> {
    view_indices_with_warnings(entries, query, filters, sort, &BTreeSet::new())
}

/// [`view_indices`] with the listing's per-entry warning flags applied.
pub fn view_indices_with_warnings(
    entries: &[StartupEntry],
    query: &str,
    filters: StartupFilters,
    sort: StartupSort,
    warnings: &BTreeSet<String>,
) -> Vec<usize> {
    let terms = search_terms(query);
    let mut indices: Vec<usize> = (0..entries.len())
        .filter(|index| {
            let entry = &entries[*index];
            filters.matches_with_warning(entry, warnings.contains(&entry.id))
                && matches_search(entry, &terms)
        })
        .collect();
    sort_indices(entries, &mut indices, sort);
    indices
}

/// Whether an installed app is referenced by any effective startup entry.
/// `Enabled(n)` counts the enabled entries linked to the app when at least one
/// is enabled; otherwise linked entries aggregate to `Disabled`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StartupPresence {
    #[default]
    None,
    Disabled,
    Enabled(usize),
}

/// One Startup row linked to an installed app, with its display metadata
/// preformatted for the Applications table and Inspector paint loops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupLinkSummary {
    pub entry_id: String,
    pub name: String,
    pub source: StartupSource,
    pub scope: StartupScope,
    pub enabled: bool,
    /// `Source · Scope`, preformatted for compact Inspector rows.
    pub meta: String,
    /// Preformatted Inspector hover text.
    pub tooltip: String,
}

/// Reverse edge of the unified link relation: which app owns a Startup row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupEntryOwner {
    pub app_id: String,
    pub app_name: String,
}

/// All Startup links for one app, including the precomputed Boot pill label and
/// tooltip. Built only when the catalog or Startup listing changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppStartupLinks {
    pub entries: Vec<StartupLinkSummary>,
    pub presence: StartupPresence,
    pub pill_label: String,
    pub tooltip: String,
}

impl AppStartupLinks {
    /// Primary target for a table Boot-pill click: first enabled entry, else
    /// the first linked entry. Listing order is preserved, so this is stable.
    pub fn primary_entry_id(&self) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| entry.enabled)
            .or_else(|| self.entries.first())
            .map(|entry| entry.entry_id.as_str())
    }

    fn finish(&mut self) {
        let enabled = self.entries.iter().filter(|entry| entry.enabled).count();
        self.presence = if enabled > 0 {
            StartupPresence::Enabled(enabled)
        } else {
            StartupPresence::Disabled
        };
        let total = self.entries.len();
        let suffix = if total > 1 {
            format!(" ({total})")
        } else {
            String::new()
        };
        self.pill_label = if enabled > 0 {
            format!("On{suffix}")
        } else {
            format!("Off{suffix}")
        };
        let mut tooltip = String::new();
        for (index, entry) in self.entries.iter().enumerate() {
            if index > 0 {
                tooltip.push('\n');
            }
            use std::fmt::Write as _;
            let _ = write!(
                tooltip,
                "{} — {} · {} · {}",
                entry.name,
                source_label(entry.source),
                scope_label(entry.scope),
                if entry.enabled { "Enabled" } else { "Disabled" }
            );
        }
        tooltip.push_str("\nClick to open in Startup Manager");
        self.tooltip = tooltip;
    }
}

/// Unified Startup ↔ App relation. Both directions are materialized from the
/// same resolved edges, so an app links back to every Startup row that links to
/// it and no asymmetric match can be painted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartupLinkIndex {
    by_app: BTreeMap<String, AppStartupLinks>,
    by_entry: BTreeMap<String, StartupEntryOwner>,
}

impl StartupLinkIndex {
    /// Resolve every Startup command to its owning installed app once. Path
    /// parsing happens only here, never inside a table paint loop.
    pub fn build(entries: &[StartupEntry], owners: &InstallOwnerIndex) -> Self {
        let mut seen = BTreeSet::new();
        let mut resolved: Vec<(&StartupEntry, &str, &str)> = Vec::new();
        for entry in entries {
            if !seen.insert(entry.id.as_str()) {
                continue;
            }
            let Some((app_id, app_name)) = entry.owner(owners) else {
                continue;
            };
            resolved.push((entry, app_id, app_name));
        }

        let mut app_names: BTreeMap<&str, &str> = BTreeMap::new();
        let mut by_app: BTreeMap<String, AppStartupLinks> = BTreeMap::new();
        for (entry, app_id, app_name) in &resolved {
            app_names.entry(*app_id).or_insert(*app_name);
            by_app
                .entry((*app_id).to_owned())
                .or_default()
                .entries
                .push(StartupLinkSummary {
                    entry_id: entry.id.clone(),
                    name: entry.name.clone(),
                    source: entry.source,
                    scope: entry.scope,
                    enabled: entry.enabled,
                    meta: format!(
                        "{} · {}",
                        source_label(entry.source),
                        scope_label(entry.scope)
                    ),
                    tooltip: format!(
                        "{} — {} · {} · {} · open in Startup Manager",
                        entry.name,
                        source_label(entry.source),
                        scope_label(entry.scope),
                        if entry.enabled { "Enabled" } else { "Disabled" }
                    ),
                });
        }

        let mut by_entry = BTreeMap::new();
        for (app_id, links) in &mut by_app {
            links.finish();
            let app_name = app_names.get(app_id.as_str()).copied().unwrap_or("");
            for entry in &links.entries {
                by_entry.insert(
                    entry.entry_id.clone(),
                    StartupEntryOwner {
                        app_id: app_id.clone(),
                        app_name: app_name.to_owned(),
                    },
                );
            }
        }
        Self { by_app, by_entry }
    }

    /// Startup links for one app, or `None` when the app has no owned entries.
    pub fn app_links(&self, app_id: &str) -> Option<&AppStartupLinks> {
        self.by_app.get(app_id)
    }

    /// Reverse lookup for a Startup row: `(app_id, app_name)`.
    pub fn owner_for_entry(&self, entry_id: &str) -> Option<(&str, &str)> {
        self.by_entry
            .get(entry_id)
            .map(|owner| (owner.app_id.as_str(), owner.app_name.as_str()))
    }

    pub fn presence(&self, app_id: &str) -> StartupPresence {
        self.by_app
            .get(app_id)
            .map_or(StartupPresence::None, |links| links.presence)
    }

    pub fn is_empty(&self) -> bool {
        self.by_entry.is_empty()
    }

    /// Every `(app_id, links)` pair for tests and diagnostics.
    pub fn iter_apps(&self) -> impl Iterator<Item = (&str, &AppStartupLinks)> {
        self.by_app
            .iter()
            .map(|(app_id, links)| (app_id.as_str(), links))
    }

    /// Every `(entry_id, owner)` pair for tests and diagnostics.
    pub fn iter_entries(&self) -> impl Iterator<Item = (&str, &StartupEntryOwner)> {
        self.by_entry
            .iter()
            .map(|(entry_id, owner)| (entry_id.as_str(), owner))
    }
}

/// Resolve the installed app that owns the executable a startup command runs.
/// Multi-select over the Startup table's visible rows.
///
/// The anchor is the fixed end of a `Shift+Click` range and mirrors the
/// Applications table: a plain toggle re-seats it, a range keeps it so repeated
/// Shift+Clicks pivot on the same row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartupSelection {
    selected: BTreeSet<String>,
    anchor: Option<String>,
}

impl StartupSelection {
    pub fn contains(&self, id: &str) -> bool {
        self.selected.contains(id)
    }

    pub fn count(&self) -> usize {
        self.selected.len()
    }

    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    /// Selected ids in stable order, for the bulk commands.
    pub fn ids(&self) -> impl Iterator<Item = &String> {
        self.selected.iter()
    }

    /// Plain click: toggle one row and re-seat the range anchor.
    pub fn toggle(&mut self, id: &str) {
        self.anchor = Some(id.to_owned());
        if !self.selected.remove(id) {
            self.selected.insert(id.to_owned());
        }
    }

    /// `Shift+Click`: select every visible row between the anchor and `id`.
    ///
    /// `visible` is the current row order, so a filtered view only ever selects
    /// what the user can see. A missing anchor or row degrades to a plain toggle,
    /// reported through [`RangeSelection`].
    pub fn extend_to(&mut self, id: &str, visible: &[String]) -> RangeSelection {
        let Some(target) = visible.iter().position(|candidate| candidate == id) else {
            return RangeSelection::Ignored;
        };
        let anchor = self
            .anchor
            .as_deref()
            .and_then(|anchor| visible.iter().position(|candidate| candidate == anchor));
        let Some(bounds) = range_bounds(anchor, target, visible.len()) else {
            self.toggle(id);
            return RangeSelection::Single;
        };
        for row in bounds {
            self.selected.insert(visible[row].clone());
        }
        RangeSelection::Range
    }

    /// `Ctrl+A`: every row the filters and search left on screen.
    pub fn select_all(&mut self, visible: &[String]) {
        self.selected.extend(visible.iter().cloned());
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }

    /// Drops ids that a refresh or a filter change removed from the view.
    ///
    /// Returns `true` when something was pruned, so the caller can skip the
    /// work on the common repaint.
    pub fn retain_visible(&mut self, visible: &[String]) -> bool {
        let before = self.selected.len();
        self.selected.retain(|id| visible.contains(id));
        if self
            .anchor
            .as_deref()
            .is_some_and(|anchor| !visible.iter().any(|id| id == anchor))
        {
            self.anchor = None;
        }
        self.selected.len() != before
    }
}

/// One bulk action offered by the selection bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkAction {
    Enable,
    Disable,
    Delete,
}

impl BulkAction {
    /// Past tense, for the status summary.
    pub fn done(self) -> &'static str {
        match self {
            Self::Enable => "Enabled",
            Self::Disable => "Disabled",
            Self::Delete => "Deleted",
        }
    }
}

/// Which selected entries a bulk action may change, and what it must skip.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BulkPlan {
    /// Entries the action may mutate, in listing order.
    pub ids: Vec<String>,
    /// Machine-wide entries an unelevated RBU cannot touch.
    pub skipped: usize,
}

impl BulkPlan {
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// Status line for the click that ran this plan.
    pub fn summary(&self, action: BulkAction, elevated: bool) -> String {
        let changed = format!("{} {}", action.done(), self.ids.len());
        if self.skipped == 0 {
            return changed;
        }
        let skipped = if self.skipped == 1 {
            "1 machine-wide entry".to_owned()
        } else {
            format!("{} machine-wide entries", self.skipped)
        };
        if elevated {
            changed
        } else {
            format!("{changed} · skipped {skipped}, restart as administrator to change them")
        }
    }
}

/// Splits the selected entries into what an action may change and what it must
/// skip because RBU is not elevated.
///
/// Every startup mutation writes outside the current user's profile, so an
/// unelevated RBU can only reach `User` entries. The rule lives here rather than
/// in the table so the row controls and the bulk bar can never disagree about
/// what is reachable.
pub fn plan_bulk<'a>(
    entries: impl IntoIterator<Item = &'a StartupEntry>,
    selected: &StartupSelection,
    elevated: bool,
) -> BulkPlan {
    let mut plan = BulkPlan::default();
    for entry in entries {
        if !selected.contains(&entry.id) {
            continue;
        }
        if !elevated && entry.scope == StartupScope::Machine {
            plan.skipped += 1;
        } else {
            plan.ids.push(entry.id.clone());
        }
    }
    plan
}

/// Drops delete-confirmation targets that a refresh removed from the listing.
///
/// Matching is case-insensitive, mirroring `StartupManager::find` in rbu-core,
/// and survivor order is preserved. Returns `true` when anything was removed.
pub fn retain_present_delete_targets(targets: &mut Vec<String>, entries: &[StartupEntry]) -> bool {
    let before = targets.len();
    targets.retain(|id| {
        entries
            .iter()
            .any(|entry| entry.id.eq_ignore_ascii_case(id))
    });
    targets.len() != before
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StartupViewKey {
    revision: u64,
    query: String,
    filters: StartupFilters,
    sort: StartupSort,
}

/// Memoized row indices for the Startup table.
///
/// [`StartupView::sync`] rebuilds only when the listing revision, the query,
/// the chips or the sort change, so a repaint never re-sorts.
#[derive(Debug, Default)]
pub struct StartupView {
    indices: Vec<usize>,
    key: Option<StartupViewKey>,
}

impl StartupView {
    pub fn indices(&self) -> &[usize] {
        &self.indices
    }

    /// Returns `true` when the cached indices were rebuilt.
    pub fn sync(
        &mut self,
        revision: u64,
        entries: &[StartupEntry],
        query: &str,
        filters: StartupFilters,
        sort: StartupSort,
        warnings: &BTreeSet<String>,
    ) -> bool {
        let key = StartupViewKey {
            revision,
            query: query.to_owned(),
            filters,
            sort,
        };
        if self.key.as_ref() == Some(&key) {
            return false;
        }
        self.indices = view_indices_with_warnings(entries, query, filters, sort, warnings);
        self.key = Some(key);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{
        plan_bulk, retain_present_delete_targets, sort_indices, source_label, view_indices,
        BulkAction, StartupFilters, StartupLinkIndex, StartupPresence, StartupSelection,
        StartupSort, StartupSortColumn, StartupView,
    };
    use crate::state::sort::SortDirection;
    use crate::state::table_nav::RangeSelection;
    use rbu_core::util::InstallOwnerIndex;
    use rbu_core::{StartupEntry, StartupListing, StartupScope, StartupSource};

    fn entry(
        name: &str,
        command: &str,
        source: StartupSource,
        scope: StartupScope,
        enabled: bool,
    ) -> StartupEntry {
        let location = format!("{}:{}", source.tag(), name);
        StartupEntry::new(name, command, source, scope, enabled, location)
    }

    fn sample() -> Vec<StartupEntry> {
        vec![
            entry(
                "zeta",
                "C:\\Tools\\zeta.exe --tray",
                StartupSource::Run,
                StartupScope::User,
                false,
            ),
            entry(
                "Alpha",
                "C:\\Program Files\\App\\alpha.exe",
                StartupSource::StartupFolder,
                StartupScope::Machine,
                true,
            ),
            entry(
                "beta",
                "rundll32.exe beta.dll,Run",
                StartupSource::RunOnce,
                StartupScope::User,
                true,
            ),
            entry(
                "alpha",
                "C:\\Windows\\system32\\schtasks.exe",
                StartupSource::ScheduledTask,
                StartupScope::Machine,
                false,
            ),
        ]
    }

    fn names(entries: &[StartupEntry], indices: &[usize]) -> Vec<String> {
        indices
            .iter()
            .map(|index| entries[*index].name.to_lowercase())
            .collect()
    }

    fn sorted(
        entries: &[StartupEntry],
        column: StartupSortColumn,
        direction: SortDirection,
    ) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..entries.len()).collect();
        sort_indices(entries, &mut indices, StartupSort { column, direction });
        indices
    }

    #[test]
    fn enabled_column_puts_enabled_first_ascending() {
        let entries = sample();
        let ascending = sorted(&entries, StartupSortColumn::Enabled, SortDirection::Asc);
        let enabled: Vec<bool> = ascending
            .iter()
            .map(|index| entries[*index].enabled)
            .collect();
        assert_eq!(enabled, vec![true, true, false, false]);
        // Ties inside each group fall back to the case-insensitive name.
        assert_eq!(
            names(&entries, &ascending),
            vec!["alpha", "beta", "alpha", "zeta"]
        );

        let descending = sorted(&entries, StartupSortColumn::Enabled, SortDirection::Desc);
        let enabled: Vec<bool> = descending
            .iter()
            .map(|index| entries[*index].enabled)
            .collect();
        assert_eq!(enabled, vec![false, false, true, true]);
        assert_eq!(
            names(&entries, &descending),
            vec!["alpha", "zeta", "alpha", "beta"]
        );
    }

    #[test]
    fn name_column_is_case_insensitive_both_directions() {
        let entries = sample();
        let ascending = sorted(&entries, StartupSortColumn::Name, SortDirection::Asc);
        assert_eq!(
            names(&entries, &ascending),
            vec!["alpha", "alpha", "beta", "zeta"]
        );
        let descending = sorted(&entries, StartupSortColumn::Name, SortDirection::Desc);
        assert_eq!(
            names(&entries, &descending),
            vec!["zeta", "beta", "alpha", "alpha"]
        );
    }

    #[test]
    fn command_column_is_case_insensitive_both_directions() {
        let entries = sample();
        let ascending = sorted(&entries, StartupSortColumn::Command, SortDirection::Asc);
        let commands: Vec<&str> = ascending
            .iter()
            .map(|index| entries[*index].command.as_str())
            .collect();
        assert_eq!(
            commands,
            vec![
                "C:\\Program Files\\App\\alpha.exe",
                "C:\\Tools\\zeta.exe --tray",
                "C:\\Windows\\system32\\schtasks.exe",
                "rundll32.exe beta.dll,Run",
            ]
        );

        let descending = sorted(&entries, StartupSortColumn::Command, SortDirection::Desc);
        let commands: Vec<&str> = descending
            .iter()
            .map(|index| entries[*index].command.as_str())
            .collect();
        assert_eq!(
            commands,
            vec![
                "rundll32.exe beta.dll,Run",
                "C:\\Windows\\system32\\schtasks.exe",
                "C:\\Tools\\zeta.exe --tray",
                "C:\\Program Files\\App\\alpha.exe",
            ]
        );
    }

    #[test]
    fn source_and_scope_columns_sort_by_their_labels() {
        let entries = sample();
        let by_source = sorted(&entries, StartupSortColumn::Source, SortDirection::Asc);
        let labels: Vec<&str> = by_source
            .iter()
            .map(|index| source_label(entries[*index].source))
            .collect();
        // Folder < Run < RunOnce < Task.
        assert_eq!(labels, vec!["Folder", "Run", "RunOnce", "Task"]);

        let by_scope = sorted(&entries, StartupSortColumn::Scope, SortDirection::Asc);
        assert_eq!(entries[by_scope[0]].scope, StartupScope::Machine);
        assert_eq!(entries[*by_scope.last().unwrap()].scope, StartupScope::User);
        let by_scope = sorted(&entries, StartupSortColumn::Scope, SortDirection::Desc);
        assert_eq!(entries[by_scope[0]].scope, StartupScope::User);
    }

    #[test]
    fn equal_names_keep_a_stable_order() {
        let entries = vec![
            entry(
                "same",
                "b.exe",
                StartupSource::Run,
                StartupScope::User,
                true,
            ),
            entry(
                "same",
                "a.exe",
                StartupSource::Run,
                StartupScope::User,
                true,
            ),
        ];
        let first = sorted(&entries, StartupSortColumn::Name, SortDirection::Asc);
        let second = sorted(&entries, StartupSortColumn::Name, SortDirection::Asc);
        assert_eq!(first, second, "identical rows must not swap between sorts");
        // Different commands prove these really are two distinct rows.
        assert_ne!(entries[first[0]].command, entries[first[1]].command);
    }

    #[test]
    fn toggling_a_column_reverses_and_switching_resets() {
        let mut sort = StartupSort::default();
        assert_eq!(sort.column, StartupSortColumn::Name);
        assert_eq!(sort.direction, SortDirection::Asc);
        sort.toggle(StartupSortColumn::Name);
        assert_eq!(sort.direction, SortDirection::Desc);
        sort.toggle(StartupSortColumn::Command);
        assert_eq!(sort.column, StartupSortColumn::Command);
        assert_eq!(sort.direction, SortDirection::Asc);
    }

    #[test]
    fn chips_filter_enabled_disabled_and_scope() {
        let entries = sample();
        let all = StartupFilters::default();
        assert_eq!(all.active_count(), 0);
        assert_eq!(
            view_indices(&entries, "", all, StartupSort::default()).len(),
            4
        );

        let enabled = StartupFilters {
            enabled: Some(true),
            ..StartupFilters::default()
        };
        assert_eq!(enabled.active_count(), 1);
        let rows = view_indices(&entries, "", enabled, StartupSort::default());
        assert_eq!(names(&entries, &rows), vec!["alpha", "beta"]);

        let disabled_machine = StartupFilters {
            enabled: Some(false),
            scope: Some(StartupScope::Machine),
            ..StartupFilters::default()
        };
        assert_eq!(disabled_machine.active_count(), 2);
        let rows = view_indices(&entries, "", disabled_machine, StartupSort::default());
        assert_eq!(names(&entries, &rows), vec!["alpha"]);

        let user_scope = StartupFilters {
            scope: Some(StartupScope::User),
            ..StartupFilters::default()
        };
        let rows = view_indices(&entries, "", user_scope, StartupSort::default());
        assert_eq!(names(&entries, &rows), vec!["beta", "zeta"]);

        let machine_scope = StartupFilters {
            scope: Some(StartupScope::Machine),
            ..StartupFilters::default()
        };
        let rows = view_indices(&entries, "", machine_scope, StartupSort::default());
        assert_eq!(names(&entries, &rows), vec!["alpha", "alpha"]);
    }

    #[test]
    fn search_matches_name_command_and_location_case_insensitively() {
        let entries = sample();
        let rows = view_indices(
            &entries,
            "SCHTASKS",
            StartupFilters::default(),
            StartupSort::default(),
        );
        assert_eq!(names(&entries, &rows), vec!["alpha"]);

        let rows = view_indices(
            &entries,
            "zeta",
            StartupFilters::default(),
            StartupSort::default(),
        );
        assert_eq!(names(&entries, &rows), vec!["zeta"]);

        // The location is searchable too.
        let rows = view_indices(
            &entries,
            "scheduled_task",
            StartupFilters::default(),
            StartupSort::default(),
        );
        assert_eq!(names(&entries, &rows), vec!["alpha"]);

        // Terms are AND-ed across the whole entry, like the Applications search.
        let rows = view_indices(
            &entries,
            "rundll32 user",
            StartupFilters::default(),
            StartupSort::default(),
        );
        assert_eq!(names(&entries, &rows), vec!["beta"]);

        let rows = view_indices(
            &entries,
            "rundll32 machine",
            StartupFilters::default(),
            StartupSort::default(),
        );
        assert!(rows.is_empty());
    }

    #[test]
    fn search_and_chips_compose() {
        let entries = sample();
        let filters = StartupFilters {
            enabled: Some(true),
            ..StartupFilters::default()
        };
        let rows = view_indices(&entries, "alpha", filters, StartupSort::default());
        assert_eq!(names(&entries, &rows), vec!["alpha"]);
        let rows = view_indices(&entries, "zeta", filters, StartupSort::default());
        assert!(rows.is_empty(), "the disabled zeta row is filtered out");
    }

    #[test]
    fn view_rebuilds_only_when_its_inputs_change() {
        let entries = sample();
        let mut view = StartupView::default();
        assert!(view.sync(
            1,
            &entries,
            "",
            StartupFilters::default(),
            StartupSort::default(),
            &std::collections::BTreeSet::new()
        ));
        assert_eq!(view.indices().len(), 4);
        // Repeated repaints with identical inputs do no work.
        assert!(!view.sync(
            1,
            &entries,
            "",
            StartupFilters::default(),
            StartupSort::default(),
            &std::collections::BTreeSet::new()
        ));
        assert!(!view.sync(
            1,
            &entries,
            "",
            StartupFilters::default(),
            StartupSort::default(),
            &std::collections::BTreeSet::new()
        ));

        // A refresh bumps the revision even when the query and chips are unchanged.
        assert!(view.sync(
            2,
            &entries,
            "",
            StartupFilters::default(),
            StartupSort::default(),
            &std::collections::BTreeSet::new()
        ));
        assert!(view.sync(
            2,
            &entries,
            "zeta",
            StartupFilters::default(),
            StartupSort::default(),
            &std::collections::BTreeSet::new()
        ));
        assert_eq!(view.indices().len(), 1);

        let disabled = StartupFilters {
            enabled: Some(false),
            ..StartupFilters::default()
        };
        assert!(view.sync(
            2,
            &entries,
            "zeta",
            disabled,
            StartupSort::default(),
            &std::collections::BTreeSet::new()
        ));

        let mut sort = StartupSort::default();
        sort.toggle(StartupSortColumn::Name);
        assert!(view.sync(
            2,
            &entries,
            "zeta",
            disabled,
            sort,
            &std::collections::BTreeSet::new()
        ));
        assert!(!view.sync(
            2,
            &entries,
            "zeta",
            disabled,
            sort,
            &std::collections::BTreeSet::new()
        ));
    }

    fn pick(visible: &[String], rows: &[usize]) -> Vec<String> {
        rows.iter().map(|row| visible[*row].clone()).collect()
    }

    fn visible_ids(entries: &[StartupEntry]) -> Vec<String> {
        entries.iter().map(|entry| entry.id.clone()).collect()
    }

    #[test]
    fn shift_click_selects_the_visible_range_from_the_anchor() {
        let entries = sample();
        let visible = visible_ids(&entries);
        let mut selection = StartupSelection::default();
        assert!(selection.is_empty());

        selection.toggle(&visible[1]);
        assert_eq!(selection.count(), 1);

        // Rows 1..=3, not just the clicked row.
        assert_eq!(
            selection.extend_to(&visible[3], &visible),
            RangeSelection::Range
        );
        assert_eq!(selection.count(), 3);
        assert!(
            !selection.contains(&visible[0]),
            "the range starts at the anchor"
        );
        for id in &visible[1..] {
            assert!(selection.contains(id), "{id}");
        }
    }

    #[test]
    fn shift_click_degrades_when_the_anchor_or_row_is_hidden() {
        let entries = sample();
        let visible = visible_ids(&entries);
        let mut selection = StartupSelection::default();

        // No anchor yet: the click is a plain toggle.
        assert_eq!(
            selection.extend_to(&visible[0], &visible),
            RangeSelection::Single
        );
        assert_eq!(selection.count(), 1);

        selection.toggle(&visible[2]);
        // A filter that hides every other row leaves no range to extend.
        let alone = pick(&visible, &[2]);
        assert_eq!(
            selection.extend_to(&visible[0], &alone),
            RangeSelection::Ignored
        );
        assert_eq!(selection.count(), 2, "an ignored click changes nothing");
    }

    #[test]
    fn select_all_covers_only_the_visible_rows_and_clear_resets() {
        let entries = sample();
        let visible = visible_ids(&entries);
        let mut selection = StartupSelection::default();
        // A filtered view: two of the four rows are on screen.
        let filtered = pick(&visible, &[0, 2]);
        selection.select_all(&filtered);
        assert_eq!(selection.count(), 2);
        assert!(!selection.contains(&visible[1]));

        selection.select_all(&visible);
        assert_eq!(selection.count(), 4);

        selection.clear();
        assert!(selection.is_empty());
        assert_eq!(selection.ids().count(), 0);
    }

    #[test]
    fn stale_selection_is_pruned_when_a_row_leaves_the_view() {
        let entries = sample();
        let visible = visible_ids(&entries);
        let mut selection = StartupSelection::default();
        selection.toggle(&visible[0]);
        selection.toggle(&visible[2]);

        // A refresh or a chip that keeps only another row drops both selected ids
        // and releases the anchor the last of them held, so the bar can never act
        // on an entry the user cannot see.
        assert!(selection.retain_visible(&pick(&visible, &[1])));
        assert_eq!(selection.count(), 0);
        assert_eq!(
            selection.extend_to(&visible[1], &pick(&visible, &[1])),
            RangeSelection::Single,
            "the pruned anchor degrades the next Shift+Click"
        );

        // Nothing pruned: the common repaint does no work.
        assert!(!selection.retain_visible(&pick(&visible, &[1])));
        assert_eq!(selection.count(), 1);
    }

    #[test]
    fn bulk_plan_skips_machine_entries_without_elevation() {
        let entries = sample();
        let mut selection = StartupSelection::default();
        for entry in &entries {
            selection.toggle(&entry.id);
        }

        let unelevated = plan_bulk(&entries, &selection, false);
        assert_eq!(unelevated.ids.len(), 2, "the two User entries");
        assert_eq!(unelevated.skipped, 2, "the two Machine entries");
        assert_eq!(
            unelevated.summary(BulkAction::Enable, false),
            "Enabled 2 · skipped 2 machine-wide entries, restart as administrator to change them"
        );

        // Elevated reaches everything and never mentions a skip.
        let elevated = plan_bulk(&entries, &selection, true);
        assert_eq!(elevated.ids.len(), 4);
        assert_eq!(elevated.skipped, 0);
        assert_eq!(elevated.summary(BulkAction::Delete, true), "Deleted 4");
    }

    #[test]
    fn bulk_summary_agrees_with_the_number_of_skipped_entries() {
        let entries = sample();
        let machine = entries
            .iter()
            .find(|entry| entry.scope == StartupScope::Machine)
            .expect("the sample has a machine entry");
        let mut selection = StartupSelection::default();
        selection.toggle(&machine.id);

        let plan = plan_bulk(&entries, &selection, false);
        assert!(plan.is_empty());
        assert_eq!(plan.skipped, 1);
        assert_eq!(
            plan.summary(BulkAction::Disable, false),
            "Disabled 0 · skipped 1 machine-wide entry, restart as administrator to change them"
        );
    }

    #[test]
    fn retain_present_delete_targets_keeps_survivors_in_order_case_insensitively() {
        let entries = sample();
        let mut targets = vec![
            entries[2].id.clone(),
            "run:gone".to_owned(),
            entries[0].id.to_uppercase(),
            entries[1].id.clone(),
        ];
        assert!(retain_present_delete_targets(&mut targets, &entries));
        assert_eq!(
            targets,
            vec![
                entries[2].id.clone(),
                entries[0].id.to_uppercase(),
                entries[1].id.clone(),
            ],
            "partial survival keeps the survivors in target order, case-insensitively"
        );
        // Nothing left to prune on a second pass.
        assert!(!retain_present_delete_targets(&mut targets, &entries));
    }

    #[test]
    fn retain_present_delete_targets_clears_all_for_an_empty_listing() {
        let entries = sample();
        let mut targets = vec![entries[0].id.clone(), entries[1].id.clone()];
        assert!(retain_present_delete_targets(&mut targets, &[]));
        assert!(targets.is_empty());

        // An empty target list is already reconciled.
        assert!(!retain_present_delete_targets(&mut targets, &entries));
    }

    fn owners() -> InstallOwnerIndex {
        InstallOwnerIndex::build(vec![
            (
                "app-acme".to_owned(),
                "Acme".to_owned(),
                Some(std::path::PathBuf::from(r"C:\Program Files\Acme")),
            ),
            (
                "app-other".to_owned(),
                "Other".to_owned(),
                Some(std::path::PathBuf::from(r"C:\Program Files\Other")),
            ),
        ])
    }

    #[test]
    fn unified_index_keeps_both_directions_strictly_symmetric() {
        let entries = vec![
            entry(
                "Acme disabled first",
                r#""C:\Program Files\Acme\acme.exe" --tray"#,
                StartupSource::Run,
                StartupScope::User,
                false,
            ),
            entry(
                "Acme enabled second",
                r"C:\Program Files\Acme\one.exe",
                StartupSource::Run,
                StartupScope::User,
                true,
            ),
            entry(
                "Other disabled",
                r"C:\Program Files\Other\other.exe",
                StartupSource::Run,
                StartupScope::User,
                false,
            ),
            entry(
                "Unlinked",
                r"C:\Tools\unlinked.exe",
                StartupSource::Run,
                StartupScope::User,
                true,
            ),
        ];
        let links = StartupLinkIndex::build(&entries, &owners());
        let acme = links
            .app_links("app-acme")
            .expect("Acme has linked startup entries");
        assert_eq!(
            acme.presence,
            StartupPresence::Enabled(1),
            "one enabled entry is counted alongside the disabled sibling"
        );
        assert_eq!(acme.entries.len(), 2);
        assert_eq!(acme.pill_label, "On (2)");
        assert_eq!(
            acme.primary_entry_id(),
            Some(entries[1].id.as_str()),
            "a mixed list jumps to its first enabled row, not simply the first row"
        );
        assert!(acme
            .tooltip
            .contains("Acme disabled first — Run · User · Disabled"));
        assert!(acme
            .tooltip
            .contains("Acme enabled second — Run · User · Enabled"));
        assert!(acme.tooltip.ends_with("Click to open in Startup Manager"));
        let other = links.app_links("app-other").expect("Other is all-disabled");
        assert_eq!(other.presence, StartupPresence::Disabled);
        assert_eq!(other.pill_label, "Off");
        assert_eq!(other.primary_entry_id(), Some(entries[2].id.as_str()));
        assert!(links.app_links("app-unmatched").is_none());
        assert_eq!(links.presence("app-unmatched"), StartupPresence::None);
        assert!(
            links.owner_for_entry(&entries[3].id).is_none(),
            "unowned Startup entries add no reverse link"
        );
        let mut forward: Vec<(String, String)> = links
            .iter_apps()
            .flat_map(|(app_id, app_links)| {
                app_links
                    .entries
                    .iter()
                    .map(move |entry| (app_id.to_owned(), entry.entry_id.clone()))
            })
            .collect();
        forward.sort();
        let mut reverse: Vec<(String, String)> = links
            .iter_entries()
            .map(|(entry_id, owner)| (owner.app_id.clone(), entry_id.to_owned()))
            .collect();
        reverse.sort();
        assert_eq!(
            forward, reverse,
            "every app -> entry edge must have the exact same entry -> app edge"
        );
        assert_eq!(forward.len(), 3);
    }

    #[test]
    fn unified_index_counts_every_enabled_entry_and_all_disabled_multi() {
        let entries = vec![
            entry(
                "Acme one",
                r#"C:\Program Files\Acme\acme.exe"#,
                StartupSource::Run,
                StartupScope::User,
                true,
            ),
            entry(
                "Acme two",
                r#"C:\Program Files\Acme\updater.exe"#,
                StartupSource::StartupFolder,
                StartupScope::User,
                true,
            ),
            entry(
                "Acme three",
                r#"C:\Program Files\Acme\tray.exe"#,
                StartupSource::Run,
                StartupScope::Machine,
                false,
            ),
            entry(
                "Acme four",
                r#"C:\Program Files\Acme\helper.exe"#,
                StartupSource::Run,
                StartupScope::User,
                false,
            ),
        ];
        let links = StartupLinkIndex::build(&entries, &owners());
        let acme = links
            .app_links("app-acme")
            .expect("all entries resolve to Acme");
        assert_eq!(acme.presence, StartupPresence::Enabled(2));
        assert_eq!(acme.pill_label, "On (4)");
        let all_disabled: Vec<StartupEntry> = entries
            .iter()
            .cloned()
            .map(|mut entry| {
                entry.enabled = false;
                entry
            })
            .collect();
        let links = StartupLinkIndex::build(&all_disabled, &owners());
        let acme = links.app_links("app-acme").expect("still linked");
        assert_eq!(acme.presence, StartupPresence::Disabled);
        assert_eq!(acme.pill_label, "Off (4)");
        assert_eq!(acme.primary_entry_id(), Some(all_disabled[0].id.as_str()));
    }

    #[test]
    fn unified_index_resolves_reverse_owner_and_reports_unmatched_none() {
        let listing = StartupListing {
            entries: vec![entry(
                "Acme",
                r"C:\Program Files\Acme\acme.exe",
                StartupSource::Run,
                StartupScope::Machine,
                false,
            )],
            failures: Vec::new(),
        };
        let owners = owners();
        let links = StartupLinkIndex::build(&listing.entries, &owners);
        assert_eq!(links.presence("app-acme"), StartupPresence::Disabled);
        assert_eq!(
            links.owner_for_entry(&listing.entries[0].id),
            Some(("app-acme", "Acme"))
        );
        assert_eq!(links.presence("app-gone"), StartupPresence::None);
        assert_eq!(StartupPresence::default(), StartupPresence::None);
        assert_eq!(
            entry(
                "Unknown",
                "not a command",
                StartupSource::Run,
                StartupScope::User,
                true
            )
            .owner(&owners),
            None
        );
    }
}

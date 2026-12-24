use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::state::filters::{AppTag, Filters};
use crate::state::sort::SortSpec;
use crate::state::table_prefs::{ColumnVisibility, GroupBy};

pub const STATE_VERSION: u32 = 1;

/// Default and clamp bounds for the Phase 1 collapsible sidebar. The UI modules
/// import these so persistence and layout never disagree.
pub const SIDEBAR_WIDTH_DEFAULT: f32 = 252.0;
pub const SIDEBAR_WIDTH_MIN: f32 = 200.0;
pub const SIDEBAR_WIDTH_MAX: f32 = 320.0;
/// Default and clamp bounds for the docked right Inspector.
pub const INSPECTOR_WIDTH_DEFAULT: f32 = 340.0;
pub const INSPECTOR_WIDTH_MIN: f32 = 300.0;
pub const INSPECTOR_WIDTH_MAX: f32 = 420.0;
/// Default and clamp bounds for the resizable, collapsible Disk Footprint panel.
pub const TREEMAP_HEIGHT_DEFAULT: f32 = 160.0;
pub const TREEMAP_HEIGHT_MIN: f32 = 96.0;
pub const TREEMAP_HEIGHT_MAX: f32 = 360.0;

pub const PARALLEL_NON_MSI_MIN: usize = 1;
pub const PARALLEL_NON_MSI_MAX: usize = 4;

const MIN_WINDOW_WIDTH: f32 = 960.0;
const MIN_WINDOW_HEIGHT: f32 = 600.0;
/// Windows clamps the virtual desktop to ±32767; keep a wide margin so a stale
/// placement from a disconnected monitor cannot restore an unreachable window.
const SAFE_WINDOW_COORD: f32 = 16_384.0;
/// At least this much of the window must land inside the safe coordinate range.
const MIN_VISIBLE_COORD: f32 = 120.0;
/// Windows reports roughly -32000 for a minimized window.
const MINIMIZED_WINDOW_COORD: f32 = -30_000.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeSetting {
    #[default]
    System,
    Light,
    Dark,
}

/// Search engine used by the row and Inspector `Search web` actions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchEngine {
    /// Resolve the default `https` browser and use its native search entry;
    /// falls back to the encoded Google URL.
    #[default]
    BrowserDefault,
    Google,
    DuckDuckGo,
    Brave,
    Bing,
}

impl SearchEngine {
    pub const ALL: [Self; 5] = [
        Self::BrowserDefault,
        Self::Google,
        Self::DuckDuckGo,
        Self::Brave,
        Self::Bing,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::BrowserDefault => "Default browser (auto)",
            Self::Google => "Google",
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Brave => "Brave",
            Self::Bing => "Bing",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreemapScale {
    #[default]
    Linear,
    Balanced,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    #[default]
    Applications,
    Startup,
    Hidden,
}

/// Last window rectangle in egui points: `x`/`y` are the outer top-left corner,
/// `width`/`height` the inner (content) size.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPlacement {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    pub native_scale: Option<f32>,
}

impl WindowPlacement {
    /// `None` when the saved rectangle cannot describe a reachable window:
    /// NaN/infinite values, the Windows minimized sentinel, out-of-range sizes,
    /// or a position that leaves almost nothing inside the virtual desktop.
    /// A structurally valid rectangle that sits on no active monitor (its
    /// monitor was disconnected) is recentered on the primary monitor.
    #[must_use]
    pub fn sanitized(self) -> Option<Self> {
        use rbu_win32::monitor::{primary_work_area, rect_is_on_any_monitor, scale_for_rect};
        let mut rescue_scale = None;
        let valid = self.sanitized_with(rect_is_on_any_monitor, || {
            let work = primary_work_area()?;
            let scale = scale_for_rect(work).unwrap_or(1.0);
            rescue_scale = Some(scale);
            Some(work.in_points(scale))
        })?;
        if rescue_scale.is_some() {
            return Some(Self {
                native_scale: rescue_scale,
                ..valid
            });
        }
        let scale = scale_for_rect(valid.physical_rect()).unwrap_or(1.0);
        Some(valid.on_display(scale))
    }

    pub(crate) fn launch_position(self, live_pixels_per_point: f32) -> egui::Pos2 {
        let anchor = self.physical_rect();
        egui::pos2(
            anchor.left as f32 / live_pixels_per_point,
            anchor.top as f32 / live_pixels_per_point,
        )
    }

    fn physical_rect(self) -> rbu_win32::monitor::ScreenRect {
        let scale = self.native_scale.unwrap_or(1.0);
        rbu_win32::monitor::ScreenRect::from_xywh(
            (self.x * scale).round() as i32,
            (self.y * scale).round() as i32,
            (self.width * scale).round() as i32,
            (self.height * scale).round() as i32,
        )
    }

    fn on_display(mut self, scale: f32) -> Self {
        if let Some(old) = self.native_scale {
            self.x *= old / scale;
            self.y *= old / scale;
        }
        self.native_scale = Some(scale);
        self
    }

    /// `sanitized` with the monitor facts injected, so tests never depend on
    /// the machine's actual monitor layout. The monitor queries only run
    /// after the structural checks pass.
    fn sanitized_with(
        self,
        on_any_monitor: impl FnOnce(rbu_win32::monitor::ScreenRect) -> bool,
        primary_work_area: impl FnOnce() -> Option<rbu_win32::monitor::ScreenRect>,
    ) -> Option<Self> {
        let finite = [self.x, self.y, self.width, self.height]
            .iter()
            .all(|value| value.is_finite());
        if !finite
            || self.native_scale.is_some_and(|s| !(0.5..=8.0).contains(&s))
            || self.x <= MINIMIZED_WINDOW_COORD
            || self.y <= MINIMIZED_WINDOW_COORD
            || !(MIN_WINDOW_WIDTH..=SAFE_WINDOW_COORD).contains(&self.width)
            || !(MIN_WINDOW_HEIGHT..=SAFE_WINDOW_COORD).contains(&self.height)
        {
            return None;
        }
        let visible_width =
            (self.x + self.width).min(SAFE_WINDOW_COORD) - self.x.max(-SAFE_WINDOW_COORD);
        let visible_height =
            (self.y + self.height).min(SAFE_WINDOW_COORD) - self.y.max(-SAFE_WINDOW_COORD);
        if visible_width < MIN_VISIBLE_COORD || visible_height < MIN_VISIBLE_COORD {
            return None;
        }
        if on_any_monitor(self.physical_rect()) {
            return Some(self);
        }
        let work = primary_work_area()?;
        if work.width() <= 0 || work.height() <= 0 {
            return None;
        }
        let width = self.width.min(work.width() as f32);
        let height = self.height.min(work.height() as f32);
        let (x, y) = rbu_win32::monitor::centered_position(work, width as i32, height as i32);
        // Keep `maximized`: the viewport builder applies the position and
        // size as the restore geometry alongside the maximized flag, so a
        // maximized window lands on the primary monitor and unmaximizes
        // back to this centered rectangle.
        Some(Self {
            x: x as f32,
            y: y as f32,
            width,
            height,
            maximized: self.maximized,
            native_scale: None,
        })
    }
}

/// Older settings files predate the restore-point preference, and creating one
/// stays the safe default until the user turns it off on purpose.
fn default_create_restore_point() -> bool {
    true
}

/// Older settings files predate the process-termination preference; killing
/// locked apps automatically stays off until the user opts in.
fn default_kill_locking() -> bool {
    false
}

/// Older settings files predate the quiet-mode preference, which has always
/// defaulted to on.
fn default_quiet() -> bool {
    true
}

/// Older settings files predate the registry-backup preference; requiring a
/// `.reg` backup stays the safe default.
fn default_backup_registry() -> bool {
    true
}

fn default_sidebar_width() -> f32 {
    SIDEBAR_WIDTH_DEFAULT
}

fn default_inspector_width() -> f32 {
    INSPECTOR_WIDTH_DEFAULT
}

fn default_treemap_height() -> f32 {
    TREEMAP_HEIGHT_DEFAULT
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedState {
    pub version: u32,
    pub theme: ThemeSetting,
    #[serde(default)]
    pub search_engine: SearchEngine,
    pub filters: Filters,
    pub sort: SortSpec,
    pub notes: BTreeMap<String, String>,
    pub last_tab: Tab,
    pub show_treemap: bool,
    pub treemap_scale: TreemapScale,
    pub treemap_hide_games: bool,
    /// The per-run default for the wizard's Safety card: a new uninstall session
    /// starts with "Create restore point" matching this preference.
    #[serde(default = "default_create_restore_point")]
    pub create_restore_point: bool,
    /// The per-run default for the wizard's "Automatically end locking
    /// processes" option.
    #[serde(default = "default_kill_locking")]
    pub kill_locking: bool,
    /// The per-run default for the wizard's "Quiet mode" option.
    #[serde(default = "default_quiet")]
    pub quiet: bool,
    /// The per-run default for "Clean up registry leftovers".
    /// The safety engine still refuses to delete registry leftovers without a
    /// `.reg` backup; this only remembers the user's choice.
    #[serde(default = "default_backup_registry")]
    pub backup_registry: bool,
    /// Apps the user chose to keep out of the main list; pruned only by the user.
    #[serde(default)]
    pub hidden_app_ids: BTreeSet<String>,
    /// Apps the user marked as protected: excluded from bulk selection and from
    /// every uninstall queue until explicitly unprotected.
    #[serde(default)]
    pub protected_ids: BTreeSet<String>,
    /// User-supplied silent flags per stable app id, appended to the resolved
    /// uninstaller in quiet mode. Kept as text so validation stays in core.
    #[serde(default)]
    pub quiet_overrides: BTreeMap<String, String>,
    /// Width of the collapsible Applications/Hidden sidebar while expanded.
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    /// Whether the user collapsed the sidebar. Layout-only auto-collapse while
    /// the Inspector is open at narrow widths never mutates this preference.
    #[serde(default)]
    pub sidebar_collapsed: bool,
    /// Persisted docked Inspector width (clamped to the supported range on load).
    #[serde(default = "default_inspector_width")]
    pub inspector_width: f32,
    /// "Classic BCU" full-row status wash for the Applications table.
    #[serde(default)]
    pub classic_bcu_row_tint: bool,
    /// Extra directories the orphan scanner treats as portable-app roots.
    #[serde(default)]
    pub custom_portable_folders: Vec<PathBuf>,
    /// Persisted expanded height of the Disk Footprint Treemap panel.
    #[serde(default = "default_treemap_height")]
    pub treemap_height: f32,
    /// Collapsible Applications table grouping mode.
    #[serde(default)]
    pub group_by: GroupBy,
    /// Keys of collapsed groups for the current grouping mode. Unknown keys from
    /// other modes are harmless and ignored by the grouping parser.
    #[serde(default)]
    pub collapsed_groups: BTreeSet<String>,
    /// Per-column visibility toggles for the Applications table.
    #[serde(default)]
    pub column_visibility: ColumnVisibility,
    #[serde(default)]
    pub window: Option<WindowPlacement>,
    /// Parallel non-MSI uninstaller workers; MSI installers stay serialized.
    #[serde(default = "default_parallel_non_msi")]
    pub parallel_non_msi: usize,
    /// Optional pre-uninstall hook command, tokenized without a shell.
    #[serde(default)]
    pub pre_uninstall_command: String,
    /// Optional post-uninstall hook command, tokenized without a shell.
    #[serde(default)]
    pub post_uninstall_command: String,
    /// Flash the taskbar button when a non-dry-run queue finishes (not on abort).
    #[serde(default = "default_flash_taskbar")]
    pub flash_taskbar: bool,
    /// Play an optional system chime when a non-dry-run queue finishes (not on abort).
    #[serde(default)]
    pub completion_chime: bool,
    /// Whether the first-run setup modal has been dismissed or completed.
    #[serde(default)]
    pub onboarding_completed: bool,
    /// Local-only per-app safety/bloatware tags.
    #[serde(default)]
    pub app_tags: BTreeMap<String, BTreeSet<AppTag>>,
}

impl PersistedState {
    /// Clamp persisted layout dimensions and recover from non-finite values.
    /// Old settings files that predate these fields already get their defaults
    /// from serde; this also protects hand-edited or corrupted values.
    pub fn sanitize_layout(&mut self) {
        if !self.sidebar_width.is_finite() {
            self.sidebar_width = SIDEBAR_WIDTH_DEFAULT;
        }
        self.sidebar_width = self
            .sidebar_width
            .clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX);
        if !self.inspector_width.is_finite() {
            self.inspector_width = INSPECTOR_WIDTH_DEFAULT;
        }
        self.inspector_width = self
            .inspector_width
            .clamp(INSPECTOR_WIDTH_MIN, INSPECTOR_WIDTH_MAX);
        if !self.treemap_height.is_finite() {
            self.treemap_height = TREEMAP_HEIGHT_DEFAULT;
        }
        self.treemap_height = self
            .treemap_height
            .clamp(TREEMAP_HEIGHT_MIN, TREEMAP_HEIGHT_MAX);
        self.parallel_non_msi = self
            .parallel_non_msi
            .clamp(PARALLEL_NON_MSI_MIN, PARALLEL_NON_MSI_MAX);
    }
}

fn default_parallel_non_msi() -> usize {
    PARALLEL_NON_MSI_MIN
}

fn default_flash_taskbar() -> bool {
    true
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            theme: ThemeSetting::default(),
            search_engine: SearchEngine::default(),
            filters: Filters::default(),
            sort: SortSpec::default(),
            notes: BTreeMap::new(),
            last_tab: Tab::default(),
            show_treemap: true,
            treemap_scale: TreemapScale::default(),
            treemap_hide_games: false,
            create_restore_point: true,
            kill_locking: false,
            quiet: true,
            backup_registry: true,
            hidden_app_ids: BTreeSet::new(),
            protected_ids: BTreeSet::new(),
            quiet_overrides: BTreeMap::new(),
            sidebar_width: SIDEBAR_WIDTH_DEFAULT,
            sidebar_collapsed: false,
            inspector_width: INSPECTOR_WIDTH_DEFAULT,
            classic_bcu_row_tint: false,
            custom_portable_folders: Vec::new(),
            treemap_height: TREEMAP_HEIGHT_DEFAULT,
            group_by: GroupBy::default(),
            collapsed_groups: BTreeSet::new(),
            column_visibility: ColumnVisibility::default(),
            window: None,
            parallel_non_msi: PARALLEL_NON_MSI_MIN,
            pre_uninstall_command: String::new(),
            post_uninstall_command: String::new(),
            flash_taskbar: true,
            completion_chime: false,
            onboarding_completed: false,
            app_tags: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoadOutcome {
    pub state: PersistedState,
    pub warning: Option<String>,
}

/// `%APPDATA%\rbu\gui-state.json`, the same location the engine worker saves to.
/// Resolved from the environment so window placement can be read before the GUI
/// starts and before the engine graph exists.
pub fn state_path() -> PathBuf {
    rbu_core::footprint::gui_state_path()
}

pub fn load_state(path: &Path) -> LoadOutcome {
    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<PersistedState>(&text) {
            Ok(mut state) if state.version <= STATE_VERSION => {
                state.sanitize_layout();
                LoadOutcome {
                    state,
                    warning: None,
                }
            }
            Ok(state) => LoadOutcome {
                state: PersistedState::default(),
                warning: Some(format!(
                    "GUI state version {} is newer than supported version {}; using defaults",
                    state.version, STATE_VERSION
                )),
            },
            Err(error) => LoadOutcome {
                state: PersistedState::default(),
                warning: Some(format!("Could not parse GUI settings: {error}")),
            },
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => LoadOutcome {
            state: PersistedState {
                group_by: GroupBy::Recent,
                classic_bcu_row_tint: true,
                ..Default::default()
            },
            warning: None,
        },
        Err(error) => LoadOutcome {
            state: PersistedState::default(),
            warning: Some(format!("Could not read GUI settings: {error}")),
        },
    }
}

pub fn save_state(path: &Path, state: &PersistedState) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "GUI state path has no parent directory".to_string())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let json = serde_json::to_vec_pretty(state).map_err(|error| error.to_string())?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, json).map_err(|error| error.to_string())?;
    if let Err(error) = fs::rename(&temporary, path) {
        // A reader that still holds the file open can block the replace; fall
        // back to remove-then-rename so the state is at least persisted.
        let _ = fs::remove_file(path);
        if let Err(fallback) = fs::rename(&temporary, path) {
            let _ = fs::remove_file(&temporary);
            return Err(format!("{error} ({fallback})"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        load_state, save_state, PersistedState, SearchEngine, ThemeSetting, TreemapScale,
        WindowPlacement,
    };
    use crate::state::filters::Filters;
    use crate::state::table_prefs::{ColumnVisibility, GroupBy};
    use rbu_win32::monitor::ScreenRect;
    use std::collections::{BTreeMap, BTreeSet};

    fn placement() -> WindowPlacement {
        WindowPlacement {
            x: 240.0,
            y: 160.0,
            width: 1280.0,
            height: 800.0,
            native_scale: None,
            maximized: false,
        }
    }

    fn on_any_monitor(_rect: ScreenRect) -> bool {
        true
    }

    fn off_any_monitor(_rect: ScreenRect) -> bool {
        false
    }

    fn no_primary_work_area() -> Option<ScreenRect> {
        None
    }

    fn primary_work_1920x1040() -> Option<ScreenRect> {
        Some(ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        })
    }

    #[test]
    fn round_trips_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let mut state = PersistedState {
            theme: ThemeSetting::Dark,
            show_treemap: false,
            treemap_scale: TreemapScale::Balanced,
            treemap_hide_games: true,
            filters: Filters {
                invalid_only: true,
                ..Filters::default()
            },
            hidden_app_ids: BTreeSet::from(["Beta".to_string(), "Gamma".to_string()]),
            protected_ids: BTreeSet::from(["Alpha".to_string()]),
            quiet_overrides: BTreeMap::from([("Alpha".to_string(), "/VERYSILENT".to_string())]),
            window: Some(WindowPlacement {
                maximized: true,
                ..placement()
            }),
            ..PersistedState::default()
        };
        state.notes.insert("app".into(), "note".into());
        save_state(&path, &state).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state, state);
        assert_eq!(loaded.state.hidden_app_ids.len(), 2);
        assert!(loaded.state.window.is_some_and(|window| window.maximized));
    }

    #[test]
    fn overwrites_existing_settings_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        save_state(&path, &PersistedState::default()).unwrap();
        let second = PersistedState {
            theme: ThemeSetting::Dark,
            show_treemap: false,
            ..PersistedState::default()
        };
        save_state(&path, &second).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state, second);
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn round_trips_protected_ids_and_quiet_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let state = PersistedState {
            protected_ids: BTreeSet::from(["Keep::1".to_string(), "Keep::2".to_string()]),
            quiet_overrides: BTreeMap::from([
                ("Dark::1".to_string(), "/S /NORESTART".to_string()),
                ("Dark::2".to_string(), r#"/DIR="C:\Demo""#.to_string()),
            ]),
            ..PersistedState::default()
        };
        save_state(&path, &state).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state.protected_ids, state.protected_ids);
        assert_eq!(loaded.state.quiet_overrides, state.quiet_overrides);
        assert_eq!(
            loaded
                .state
                .quiet_overrides
                .get("Dark::2")
                .map(String::as_str),
            Some(r#"/DIR="C:\Demo""#)
        );
    }

    #[test]
    fn legacy_state_defaults_protected_ids_and_quiet_overrides_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        std::fs::write(&path, r#"{"version":1,"theme":"light"}"#).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert!(loaded.state.protected_ids.is_empty());
        assert!(loaded.state.quiet_overrides.is_empty());
    }

    #[test]
    fn legacy_state_defaults_phase1_layout_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        std::fs::write(&path, r#"{"version":1,"theme":"dark"}"#).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state.sidebar_width, super::SIDEBAR_WIDTH_DEFAULT);
        assert!(!loaded.state.sidebar_collapsed);
        assert_eq!(loaded.state.inspector_width, super::INSPECTOR_WIDTH_DEFAULT);
        assert!(!loaded.state.classic_bcu_row_tint);
    }

    #[test]
    fn phase1_layout_fields_round_trip_and_sanitize() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let state = PersistedState {
            sidebar_width: 288.0,
            sidebar_collapsed: true,
            inspector_width: 392.0,
            classic_bcu_row_tint: true,
            ..PersistedState::default()
        };
        save_state(&path, &state).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state, state);

        std::fs::write(
            &path,
            r#"{"version":1,"sidebar_width":9999.0,"inspector_width":-12.0}"#,
        )
        .unwrap();
        let clamped = load_state(&path);
        assert_eq!(clamped.state.sidebar_width, super::SIDEBAR_WIDTH_MAX);
        assert_eq!(clamped.state.inspector_width, super::INSPECTOR_WIDTH_MIN);

        let mut bad = PersistedState {
            sidebar_width: f32::NAN,
            inspector_width: f32::INFINITY,
            ..PersistedState::default()
        };
        bad.sanitize_layout();
        assert_eq!(bad.sidebar_width, super::SIDEBAR_WIDTH_DEFAULT);
        assert_eq!(bad.inspector_width, super::INSPECTOR_WIDTH_DEFAULT);
    }

    #[test]
    fn legacy_state_keeps_new_treemap_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        std::fs::write(&path, r#"{"version":1,"theme":"system"}"#).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state.treemap_scale, TreemapScale::Linear);
        assert!(!loaded.state.treemap_hide_games);
    }

    #[test]
    fn round_trips_the_restore_point_preference() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let state = PersistedState {
            create_restore_point: false,
            ..PersistedState::default()
        };
        save_state(&path, &state).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state, state);
        assert!(!loaded.state.create_restore_point);
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("\"create_restore_point\": false"));
    }

    #[test]
    fn legacy_state_defaults_the_restore_point_preference_on() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        // A file written before the preference existed must not read as "off":
        // `bool::default()` is false, so the field carries its own serde default.
        std::fs::write(&path, r#"{"version":1,"theme":"dark"}"#).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert!(loaded.state.create_restore_point);
        assert!(PersistedState::default().create_restore_point);
    }

    #[test]
    fn round_trips_the_kill_locking_preference() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let state = PersistedState {
            kill_locking: true,
            ..PersistedState::default()
        };
        save_state(&path, &state).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state, state);
        assert!(loaded.state.kill_locking);
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("\"kill_locking\": true"));
    }

    #[test]
    fn legacy_state_defaults_the_kill_locking_preference_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        std::fs::write(&path, r#"{"version":1,"theme":"dark"}"#).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        // The built-in default stays off; a legacy file must not opt the user in.
        assert!(!loaded.state.kill_locking);
        assert!(!PersistedState::default().kill_locking);
    }

    #[test]
    fn round_trips_all_four_wizard_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let state = PersistedState {
            quiet: false,
            kill_locking: true,
            create_restore_point: false,
            backup_registry: false,
            ..PersistedState::default()
        };
        save_state(&path, &state).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state, state);
        assert!(!loaded.state.quiet);
        assert!(loaded.state.kill_locking);
        assert!(!loaded.state.create_restore_point);
        assert!(!loaded.state.backup_registry);
        let json = std::fs::read_to_string(&path).unwrap();
        for key in [
            "\"quiet\": false",
            "\"kill_locking\": true",
            "\"create_restore_point\": false",
            "\"backup_registry\": false",
        ] {
            assert!(json.contains(key), "{key} missing from {json}");
        }
    }

    #[test]
    fn legacy_state_defaults_all_four_wizard_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        std::fs::write(&path, r#"{"version":1}"#).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert!(loaded.state.quiet);
        assert!(!loaded.state.kill_locking);
        assert!(loaded.state.create_restore_point);
        assert!(loaded.state.backup_registry);
        // Every field, not just the four, still matches a fresh install.
        assert_eq!(loaded.state, PersistedState::default());
    }

    #[test]
    fn legacy_state_without_hidden_or_window_fields_uses_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        std::fs::write(
            &path,
            r#"{"version":1,"theme":"dark","show_treemap":false,"last_tab":"applications"}"#,
        )
        .unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state.theme, ThemeSetting::Dark);
        assert!(!loaded.state.show_treemap);
        assert!(loaded.state.hidden_app_ids.is_empty());
        assert!(loaded.state.window.is_none());
    }

    #[test]
    fn window_placement_accepts_a_reachable_rect() {
        assert_eq!(
            placement().sanitized_with(on_any_monitor, no_primary_work_area),
            Some(placement())
        );
        let maximized = WindowPlacement {
            maximized: true,
            ..placement()
        };
        assert_eq!(
            maximized.sanitized_with(on_any_monitor, no_primary_work_area),
            Some(maximized)
        );
    }

    #[test]
    fn window_placement_rejects_the_minimized_sentinel() {
        for (x, y) in [(-32000.0, 100.0), (100.0, -32000.0), (-32000.0, -32000.0)] {
            let minimized = WindowPlacement {
                x,
                y,
                ..placement()
            };
            assert_eq!(minimized.sanitized(), None, "{x},{y}");
        }
    }

    #[test]
    fn window_placement_rejects_non_finite_values() {
        for (x, y, width, height) in [
            (f32::NAN, 100.0, 1280.0, 800.0),
            (100.0, f32::NAN, 1280.0, 800.0),
            (100.0, 100.0, f32::INFINITY, 800.0),
            (100.0, 100.0, 1280.0, f32::NEG_INFINITY),
        ] {
            let broken = WindowPlacement {
                x,
                y,
                width,
                height,
                native_scale: None,
                maximized: false,
            };
            assert_eq!(broken.sanitized(), None, "{x},{y},{width},{height}");
        }
    }

    #[test]
    fn window_placement_rejects_undersized_and_oversized_dimensions() {
        let too_small = WindowPlacement {
            width: 959.0,
            height: 600.0,
            ..placement()
        };
        assert_eq!(too_small.sanitized(), None);
        let too_short = WindowPlacement {
            width: 1280.0,
            height: 599.0,
            ..placement()
        };
        assert_eq!(too_short.sanitized(), None);
        let too_large = WindowPlacement {
            width: 20_000.0,
            height: 800.0,
            ..placement()
        };
        assert_eq!(too_large.sanitized(), None);
    }

    #[test]
    fn window_placement_rejects_positions_off_the_virtual_desktop() {
        // A monitor that is gone leaves the window past the safe coordinate range.
        let off_screen = WindowPlacement {
            x: 20_000.0,
            y: 200.0,
            ..placement()
        };
        assert_eq!(off_screen.sanitized(), None);
        let below = WindowPlacement {
            x: 200.0,
            y: 20_000.0,
            ..placement()
        };
        assert_eq!(below.sanitized(), None);
        // A window that legitimately hangs off the left edge stays usable.
        let partly_off = WindowPlacement {
            x: -600.0,
            y: 0.0,
            ..placement()
        };
        assert_eq!(
            partly_off.sanitized_with(on_any_monitor, no_primary_work_area),
            Some(partly_off)
        );
    }

    #[test]
    fn window_placement_on_a_disconnected_monitor_recenters_on_the_primary() {
        let stale = WindowPlacement {
            x: 2500.0,
            y: 200.0,
            width: 1280.0,
            height: 800.0,
            native_scale: None,
            maximized: false,
        };
        let recentered = stale.sanitized_with(
            |rect| {
                assert_eq!(
                    rect,
                    ScreenRect {
                        left: 2500,
                        top: 200,
                        right: 3780,
                        bottom: 1000,
                    }
                );
                false
            },
            primary_work_1920x1040,
        );
        assert_eq!(
            recentered,
            Some(WindowPlacement {
                x: 320.0,
                y: 120.0,
                width: 1280.0,
                height: 800.0,
                native_scale: None,
                maximized: false,
            })
        );
        // The maximized preference survives the rescue: the centered rect
        // becomes the restore geometry on the primary monitor.
        let stale_maximized = WindowPlacement {
            maximized: true,
            ..stale
        };
        assert_eq!(
            stale_maximized.sanitized_with(off_any_monitor, primary_work_1920x1040),
            Some(WindowPlacement {
                x: 320.0,
                y: 120.0,
                width: 1280.0,
                height: 800.0,
                native_scale: None,
                maximized: true,
            })
        );
    }

    #[test]
    fn window_placement_larger_than_the_primary_work_area_is_clamped() {
        let oversized = WindowPlacement {
            x: 2500.0,
            y: 200.0,
            width: 2560.0,
            height: 1200.0,
            native_scale: None,
            maximized: false,
        };
        assert_eq!(
            oversized.sanitized_with(off_any_monitor, primary_work_1920x1040),
            Some(WindowPlacement {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1040.0,
                native_scale: None,
                maximized: false,
            })
        );
        // Clamping centers on a work area with a nonzero origin, too.
        assert_eq!(
            oversized.sanitized_with(off_any_monitor, || {
                Some(ScreenRect {
                    left: 100,
                    top: 50,
                    right: 2020,
                    bottom: 1090,
                })
            }),
            Some(WindowPlacement {
                x: 100.0,
                y: 50.0,
                width: 1920.0,
                height: 1040.0,
                native_scale: None,
                maximized: false,
            })
        );
    }

    #[test]
    fn window_placement_off_every_monitor_without_a_primary_is_rejected() {
        let stale = WindowPlacement {
            x: 2500.0,
            y: 200.0,
            ..placement()
        };
        assert_eq!(
            stale.sanitized_with(off_any_monitor, no_primary_work_area),
            None
        );
    }

    #[test]
    fn window_placement_structural_rejections_never_consult_the_monitors() {
        // Even a predicate that would accept the rect must not rescue a
        // structurally invalid placement, and the monitor facts must not
        // even be queried (the panic closures fail the test if called).
        let invalid = [
            WindowPlacement {
                x: -32000.0,
                ..placement()
            },
            WindowPlacement {
                x: f32::NAN,
                ..placement()
            },
            WindowPlacement {
                width: 959.0,
                ..placement()
            },
            WindowPlacement {
                width: 20_000.0,
                ..placement()
            },
            WindowPlacement {
                x: 20_000.0,
                ..placement()
            },
        ];
        for broken in invalid {
            assert_eq!(
                broken.sanitized_with(
                    |_| panic!("monitor predicate must not run for invalid placements"),
                    || panic!("primary work area must not be queried for invalid placements"),
                ),
                None
            );
        }
    }

    #[test]
    fn missing_file_uses_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = load_state(&dir.path().join("missing.json"));
        assert_eq!(
            loaded.state,
            PersistedState {
                group_by: GroupBy::Recent,
                classic_bcu_row_tint: true,
                ..Default::default()
            }
        );
        assert!(loaded.state.show_treemap);
        assert!(loaded.warning.is_none());
    }

    #[test]
    fn corrupt_file_uses_defaults_with_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        std::fs::write(&path, "{not json").unwrap();
        let loaded = load_state(&path);
        assert_eq!(loaded.state, PersistedState::default());
        assert!(loaded.warning.is_some());
    }

    #[test]
    fn future_version_uses_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let state = PersistedState {
            version: 99,
            notes: BTreeMap::from([("x".into(), "y".into())]),
            ..PersistedState::default()
        };
        save_state(&path, &state).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_some());
        assert!(loaded.state.notes.is_empty());
    }

    #[test]
    fn display_scale_keeps_the_physical_anchor_and_logical_size() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let saved = WindowPlacement {
                x: -1200.0,
                y: 80.0,
                width: 1000.0,
                height: 680.0,
                native_scale: Some(scale),
                maximized: false,
            };
            let physical = saved.physical_rect();
            assert_eq!(physical.left, (-1200.0 * scale) as i32);
            assert_eq!(physical.width(), (1000.0 * scale) as i32);
            let moved = saved.on_display(1.5);
            assert_eq!(moved.physical_rect().left, physical.left);
            assert_eq!(moved.physical_rect().top, physical.top);
            let launch = saved.launch_position(1.5);
            assert_eq!((launch.x * 1.5).round() as i32, physical.left);
            assert_eq!((launch.y * 1.5).round() as i32, physical.top);
            assert_eq!(moved.width, 1000.0);
            assert_eq!(moved.height, 680.0);
        }
    }

    #[test]
    fn recent_is_the_first_run_default_but_explicit_none_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let fresh = load_state(&path).state;
        assert_eq!(fresh.group_by, GroupBy::Recent);
        assert_eq!(fresh.sort.key, crate::state::sort::SortKey::Name);
        assert!(fresh.sort.ascending && fresh.filters.hide_system);
        assert!(!fresh.filters.show_windows_features && !fresh.filters.show_windows_updates);
        assert!(fresh.classic_bcu_row_tint);
        let custom = PersistedState {
            group_by: GroupBy::InstallDate,
            classic_bcu_row_tint: false,
            ..fresh
        };
        save_state(&path, &custom).unwrap();
        assert_eq!(load_state(&path).state, custom);
        std::fs::write(&path, r#"{"version":1,"group_by":"none"}"#).unwrap();
        assert_eq!(load_state(&path).state.group_by, GroupBy::None);
    }

    #[test]
    fn legacy_phase1_json_defaults_phase2_view_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        // A pre-Phase-2 file: none of the new view prefs exist.
        std::fs::write(
            &path,
            r#"{"version":1,"theme":"dark","sidebar_width":288.0,"show_treemap":true}"#,
        )
        .unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state.version, super::STATE_VERSION);
        assert_eq!(loaded.state.treemap_height, super::TREEMAP_HEIGHT_DEFAULT);
        assert_eq!(loaded.state.group_by, GroupBy::None);
        assert!(loaded.state.collapsed_groups.is_empty());
        assert_eq!(loaded.state.column_visibility, ColumnVisibility::default());
        assert!(loaded.state.column_visibility.boot);
        assert_eq!(loaded.state.sidebar_width, 288.0);
    }

    #[test]
    fn phase2_view_preferences_round_trip_and_sanitize_treemap_height() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let state = PersistedState {
            treemap_height: 248.0,
            group_by: GroupBy::Publisher,
            collapsed_groups: BTreeSet::from(["publisher:adobe".to_owned()]),
            column_visibility: ColumnVisibility {
                boot: false,
                quiet: false,
                ..ColumnVisibility::default()
            },
            ..PersistedState::default()
        };
        save_state(&path, &state).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state.version, super::STATE_VERSION);
        assert_eq!(loaded.state, state);

        // Hand-edited / corrupted heights clamp or recover.
        std::fs::write(
            &path,
            r#"{"version":1,"treemap_height":9999.0,"group_by":"install_date","column_visibility":{"boot":false}}"#,
        )
        .unwrap();
        let clamped = load_state(&path);
        assert_eq!(clamped.state.treemap_height, super::TREEMAP_HEIGHT_MAX);
        assert_eq!(clamped.state.group_by, GroupBy::InstallDate);
        assert!(!clamped.state.column_visibility.boot);
        assert!(
            clamped.state.column_visibility.publisher,
            "omitted column fields use the all-visible default"
        );

        std::fs::write(&path, r#"{"version":1,"treemap_height":12.0}"#).unwrap();
        assert_eq!(
            load_state(&path).state.treemap_height,
            super::TREEMAP_HEIGHT_MIN
        );

        let mut bad = PersistedState {
            treemap_height: f32::NAN,
            ..PersistedState::default()
        };
        bad.sanitize_layout();
        assert_eq!(bad.treemap_height, super::TREEMAP_HEIGHT_DEFAULT);
    }

    #[test]
    fn group_by_and_column_visibility_use_snake_case_wire_names() {
        let json = serde_json::to_value(PersistedState {
            group_by: GroupBy::InstallDate,
            ..PersistedState::default()
        })
        .unwrap();
        assert_eq!(json["group_by"], "install_date");
        for (variant, name) in [
            (GroupBy::None, "none"),
            (GroupBy::Recent, "recent"),
            (GroupBy::Source, "source"),
            (GroupBy::Publisher, "publisher"),
            (GroupBy::Certificate, "certificate"),
            (GroupBy::Size, "size"),
        ] {
            assert_eq!(
                serde_json::to_value(PersistedState {
                    group_by: variant,
                    ..PersistedState::default()
                })
                .unwrap()["group_by"],
                name
            );
        }
    }

    #[test]
    fn custom_portable_folders_roundtrip_and_default_empty() {
        assert!(PersistedState::default().custom_portable_folders.is_empty());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let state = PersistedState {
            custom_portable_folders: vec![
                std::path::PathBuf::from(r"D:\Portable"),
                std::path::PathBuf::from(r"E:\Tools\Portable Apps"),
            ],
            ..PersistedState::default()
        };
        save_state(&path, &state).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(
            loaded.state.custom_portable_folders,
            state.custom_portable_folders
        );
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(json.contains("custom_portable_folders"), "{json}");

        // A pre-phase-3 state file has no such key and loads with an empty list.
        std::fs::write(&path, r#"{"version":1}"#).unwrap();
        assert!(load_state(&path).state.custom_portable_folders.is_empty());
    }

    #[test]
    fn phase4_settings_defaults_roundtrip_clamp_and_keep_state_version_one() {
        use crate::state::filters::AppTag;

        let defaults = PersistedState::default();
        assert_eq!(super::STATE_VERSION, 1);
        assert_eq!(defaults.version, 1);
        assert_eq!(defaults.parallel_non_msi, 1);
        assert!(defaults.pre_uninstall_command.is_empty());
        assert!(defaults.post_uninstall_command.is_empty());
        assert!(defaults.flash_taskbar);
        assert!(!defaults.completion_chime);
        assert!(!defaults.onboarding_completed);
        assert!(defaults.app_tags.is_empty());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        let mut state = PersistedState {
            parallel_non_msi: 4,
            pre_uninstall_command: "powershell.exe -File pre.ps1".into(),
            post_uninstall_command: "powershell.exe -File post.ps1".into(),
            flash_taskbar: false,
            completion_chime: true,
            onboarding_completed: true,
            ..PersistedState::default()
        };
        state.app_tags.insert(
            "app-1".into(),
            BTreeSet::from([AppTag::Safe, AppTag::Bloatware]),
        );
        save_state(&path, &state).unwrap();
        let loaded = load_state(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.state, state);
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(json.contains("parallel_non_msi"));
        assert!(json.contains("\"bloatware\""), "{json}");

        // Old settings files get defaults, including flash_taskbar = true.
        std::fs::write(&path, r#"{"version":1}"#).unwrap();
        let old = load_state(&path).state;
        assert_eq!(old.version, 1);
        assert_eq!(old.parallel_non_msi, 1);
        assert!(old.flash_taskbar);
        assert!(!old.completion_chime);
        assert!(!old.onboarding_completed);
        assert!(old.app_tags.is_empty());

        // Corrupted/hand-edited concurrency values clamp to 1..=4.
        for (raw, expected) in [(0usize, 1usize), (9, 4)] {
            std::fs::write(
                &path,
                format!(r#"{{"version":1,"parallel_non_msi":{raw}}}"#),
            )
            .unwrap();
            assert_eq!(load_state(&path).state.parallel_non_msi, expected);
        }
    }

    #[test]
    fn search_engine_defaults_to_browser_default_and_roundtrips_every_variant() {
        let old: PersistedState = serde_json::from_str(r#"{"version":1}"#).unwrap();
        assert_eq!(old.search_engine, SearchEngine::BrowserDefault);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui-state.json");
        std::fs::write(&path, r#"{"version":1}"#).unwrap();
        assert_eq!(
            load_state(&path).state.search_engine,
            SearchEngine::BrowserDefault
        );

        for engine in SearchEngine::ALL {
            let state = PersistedState {
                search_engine: engine,
                ..PersistedState::default()
            };
            let json = serde_json::to_string(&state).unwrap();
            let loaded: PersistedState = serde_json::from_str(&json).unwrap();
            assert_eq!(loaded.search_engine, engine);
            assert_eq!(loaded, state);
        }
        assert_eq!(
            SearchEngine::BrowserDefault.label(),
            "Default browser (auto)"
        );
        assert!(SearchEngine::ALL
            .iter()
            .any(|engine| engine.label() == "DuckDuckGo"));
        assert!(SearchEngine::ALL
            .iter()
            .any(|engine| engine.label() == "Brave"));
        assert!(SearchEngine::ALL
            .iter()
            .any(|engine| engine.label() == "Bing"));
        assert!(SearchEngine::ALL
            .iter()
            .any(|engine| engine.label() == "Google"));
    }
}

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin,
    RichText, Stroke, TextStyle, ThemePreference, Ui, Vec2, Visuals,
};
use rbu_core::{AppSource, StartupScope, StartupSource};

use crate::state::settings::ThemeSetting;

/// One compact pill triplet: fill, 1px hairline border and text colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PillColors {
    pub fill: Color32,
    pub border: Color32,
    pub text: Color32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub canvas: Color32,
    pub surface: Color32,
    pub surface_subtle: Color32,
    pub raised: Color32,
    pub sunken: Color32,
    pub well: Color32,
    pub input_bg: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub divider: Color32,
    /// WCAG 1.4.11 non-text control outline (>= 3:1 on surface and canvas).
    pub control_border: Color32,
    pub control_border_hover: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub text_faint: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_pressed: Color32,
    pub accent_text: Color32,
    pub accent_soft: Color32,
    pub accent_border: Color32,
    pub selection: Color32,
    pub focus: Color32,
    pub chip_on_bg: Color32,
    pub chip_on_border: Color32,
    pub success: Color32,
    pub success_soft: Color32,
    pub success_border: Color32,
    pub warning: Color32,
    pub warning_soft: Color32,
    pub warning_border: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub danger_border: Color32,
    pub stripe: Color32,
    pub overlay_hover: Color32,
    pub overlay_pressed: Color32,
    pub accent_tint: Color32,
    // Phase 1 additive semantic tokens (4-zone shell / status badges).
    pub bg_canvas: Color32,
    pub bg_panel: Color32,
    pub bg_elevated: Color32,
    pub hairline: Color32,
    pub badge_signed_fg: Color32,
    pub badge_signed_bg: Color32,
    pub badge_signed_border: Color32,
    pub badge_unsigned_fg: Color32,
    pub badge_unsigned_bg: Color32,
    pub badge_unsigned_border: Color32,
    pub badge_orphan_fg: Color32,
    pub badge_orphan_bg: Color32,
    pub badge_orphan_border: Color32,
    pub badge_invalid_fg: Color32,
    pub badge_invalid_bg: Color32,
    pub badge_invalid_border: Color32,
    pub badge_protected_fg: Color32,
    pub badge_protected_bg: Color32,
    pub badge_protected_border: Color32,
    // Dedicated high-saturation status rail / indicator accents. Light uses
    // vivid accents while labels keep the darker WCAG text tokens; Dark keeps
    // its existing semantic tones.
    pub rail_success: Color32,
    pub rail_warning: Color32,
    pub rail_danger: Color32,
    pub rail_info: Color32,
    /// Crisp `Signed` label in Light; Dark keeps the muted label tone.
    pub signed_label: Color32,
    /// Boot-column pill: accented when at least one entry is enabled, muted
    /// when linked entries exist but all are disabled.
    pub boot_enabled: PillColors,
    pub boot_disabled: PillColors,
    /// Non-boot apps get a quiet neutral pill, never a bare drifting dash.
    pub boot_none: PillColors,
    // Dedicated categorical Source pill triplets. They identify where an app
    // came from, so they never borrow semantic success/warning/danger colours
    // (Orphaned keeps the existing badge_orphan triplet).
    pub source_registry: PillColors,
    pub source_msi: PillColors,
    pub source_store: PillColors,
    pub source_winget: PillColors,
    pub source_scoop: PillColors,
    pub source_chocolatey: PillColors,
    pub source_steam: PillColors,
    pub source_epic: PillColors,
    pub source_gog: PillColors,
    pub source_ea: PillColors,
    pub source_ubisoft: PillColors,
    pub source_portable: PillColors,
    pub source_windows_feature: PillColors,
    pub source_windows_update: PillColors,
    /// Categorical drive-filter pill used by the Applications sidebar.
    pub drive_pill: PillColors,
    // Dedicated Startup categorical pill triplets. Source and Scope identify
    // what an entry is, so they stay outside the semantic status tones and
    // remain calm, distinct categories in both themes.
    pub startup_source_run: PillColors,
    pub startup_source_run_once: PillColors,
    pub startup_source_startup_folder: PillColors,
    pub startup_source_scheduled_task: PillColors,
    pub startup_scope_user: PillColors,
    pub startup_scope_machine: PillColors,
}

impl Tokens {
    /// Exhaustive source-to-pill mapping. `Orphaned` keeps the long-standing
    /// danger pill triplet used by the Applications table.
    pub fn source_pill(&self, source: AppSource) -> PillColors {
        match source {
            AppSource::Registry => self.source_registry,
            AppSource::Msi => self.source_msi,
            AppSource::AppX => self.source_store,
            AppSource::Winget => self.source_winget,
            AppSource::Scoop => self.source_scoop,
            AppSource::Chocolatey => self.source_chocolatey,
            AppSource::Steam => self.source_steam,
            AppSource::Epic => self.source_epic,
            AppSource::Gog => self.source_gog,
            AppSource::Ea => self.source_ea,
            AppSource::Ubisoft => self.source_ubisoft,
            AppSource::Orphaned => PillColors {
                fill: self.badge_orphan_bg,
                border: self.badge_orphan_border,
                text: self.badge_orphan_fg,
            },
            AppSource::WindowsFeature => self.source_windows_feature,
            AppSource::WindowsUpdate => self.source_windows_update,
        }
    }

    /// Exhaustive Startup source-to-pill mapping, shared by the Startup table
    /// and the Startup sidebar so both resolve the same triplet.
    pub fn startup_source_pill(&self, source: StartupSource) -> PillColors {
        match source {
            StartupSource::Run => self.startup_source_run,
            StartupSource::RunOnce => self.startup_source_run_once,
            StartupSource::StartupFolder => self.startup_source_startup_folder,
            StartupSource::ScheduledTask => self.startup_source_scheduled_task,
        }
    }

    /// Exhaustive Startup scope-to-pill mapping (table and sidebar share it).
    pub fn startup_scope_pill(&self, scope: StartupScope) -> PillColors {
        match scope {
            StartupScope::User => self.startup_scope_user,
            StartupScope::Machine => self.startup_scope_machine,
        }
    }
}

pub const LIGHT: Tokens = Tokens {
    canvas: Color32::from_rgb(241, 244, 248),
    surface: Color32::from_rgb(255, 255, 255),
    surface_subtle: Color32::from_rgb(246, 248, 250),
    raised: Color32::from_rgb(255, 255, 255),
    sunken: Color32::from_rgb(233, 238, 244),
    well: Color32::from_rgb(238, 242, 246),
    input_bg: Color32::from_rgb(255, 255, 255),
    hover: Color32::from_rgb(237, 243, 249),
    pressed: Color32::from_rgb(221, 231, 242),
    border: Color32::from_rgb(203, 212, 225),
    border_strong: Color32::from_rgb(154, 169, 187),
    divider: Color32::from_rgb(208, 216, 226),
    control_border: Color32::from_rgb(111, 124, 142),
    control_border_hover: Color32::from_rgb(75, 88, 105),
    text: Color32::from_rgb(17, 24, 39),
    text_muted: Color32::from_rgb(55, 65, 81),
    text_faint: Color32::from_rgb(91, 101, 116),
    accent: Color32::from_rgb(15, 108, 189),
    accent_hover: Color32::from_rgb(12, 92, 163),
    accent_pressed: Color32::from_rgb(10, 78, 139),
    accent_text: Color32::from_rgb(0, 95, 184),
    accent_soft: Color32::from_rgb(221, 235, 250),
    accent_border: Color32::from_rgb(47, 127, 191),
    selection: Color32::from_rgb(222, 235, 250),
    focus: Color32::from_rgb(15, 108, 189),
    chip_on_bg: Color32::from_rgb(255, 255, 255),
    chip_on_border: Color32::from_rgb(107, 120, 137),
    success: Color32::from_rgb(21, 115, 71),
    success_soft: Color32::from_rgb(215, 240, 224),
    success_border: Color32::from_rgb(46, 139, 87),
    warning: Color32::from_rgb(166, 75, 8),
    warning_soft: Color32::from_rgb(255, 242, 216),
    warning_border: Color32::from_rgb(194, 97, 12),
    danger: Color32::from_rgb(180, 23, 23),
    danger_soft: Color32::from_rgb(254, 226, 226),
    danger_border: Color32::from_rgb(209, 75, 75),
    stripe: Color32::from_rgb(246, 248, 250),
    overlay_hover: Color32::from_rgba_unmultiplied_const(17, 24, 39, 14),
    overlay_pressed: Color32::from_rgba_unmultiplied_const(17, 24, 39, 26),
    accent_tint: Color32::from_rgba_unmultiplied_const(15, 108, 189, 28),
    bg_canvas: Color32::from_rgb(241, 244, 248),
    bg_panel: Color32::from_rgb(246, 248, 250),
    bg_elevated: Color32::from_rgb(255, 255, 255),
    hairline: Color32::from_rgb(203, 212, 225),
    badge_signed_fg: Color32::from_rgb(22, 101, 52),
    badge_signed_bg: Color32::from_rgb(220, 252, 231),
    badge_signed_border: Color32::from_rgb(34, 197, 94),
    badge_unsigned_fg: Color32::from_rgb(146, 64, 14),
    badge_unsigned_bg: Color32::from_rgb(254, 243, 199),
    badge_unsigned_border: Color32::from_rgb(245, 158, 11),
    badge_orphan_fg: Color32::from_rgb(185, 28, 28),
    badge_orphan_bg: Color32::from_rgb(254, 226, 226),
    badge_orphan_border: Color32::from_rgb(239, 68, 68),
    badge_invalid_fg: Color32::from_rgb(185, 28, 28),
    badge_invalid_bg: Color32::from_rgb(254, 226, 226),
    badge_invalid_border: Color32::from_rgb(239, 68, 68),
    badge_protected_fg: Color32::from_rgb(0, 95, 184),
    badge_protected_bg: Color32::from_rgb(221, 235, 250),
    badge_protected_border: Color32::from_rgb(47, 127, 191),
    rail_success: Color32::from_rgb(22, 163, 74),
    rail_warning: Color32::from_rgb(245, 158, 11),
    rail_danger: Color32::from_rgb(239, 68, 68),
    rail_info: Color32::from_rgb(37, 99, 235),
    signed_label: Color32::from_rgb(21, 128, 61),
    boot_enabled: PillColors {
        fill: Color32::from_rgb(226, 239, 252),
        border: Color32::from_rgb(91, 155, 213),
        text: Color32::from_rgb(15, 76, 129),
    },
    boot_disabled: PillColors {
        fill: Color32::from_rgb(241, 243, 247),
        border: Color32::from_rgb(170, 180, 194),
        text: Color32::from_rgb(74, 85, 104),
    },
    boot_none: PillColors {
        fill: Color32::from_rgb(246, 248, 250),
        border: Color32::from_rgb(203, 212, 225),
        text: Color32::from_rgb(91, 101, 116),
    },
    source_registry: PillColors {
        fill: Color32::from_rgb(241, 245, 249),
        border: Color32::from_rgb(148, 163, 184),
        text: Color32::from_rgb(51, 65, 85),
    },
    source_msi: PillColors {
        fill: Color32::from_rgb(224, 231, 255),
        border: Color32::from_rgb(129, 140, 248),
        text: Color32::from_rgb(55, 48, 163),
    },
    source_store: PillColors {
        fill: Color32::from_rgb(224, 242, 254),
        border: Color32::from_rgb(56, 189, 248),
        text: Color32::from_rgb(3, 105, 161),
    },
    source_winget: PillColors {
        fill: Color32::from_rgb(219, 234, 254),
        border: Color32::from_rgb(96, 165, 250),
        text: Color32::from_rgb(29, 78, 216),
    },
    source_scoop: PillColors {
        fill: Color32::from_rgb(204, 251, 241),
        border: Color32::from_rgb(45, 212, 191),
        text: Color32::from_rgb(17, 94, 89),
    },
    source_chocolatey: PillColors {
        fill: Color32::from_rgb(255, 237, 213),
        border: Color32::from_rgb(251, 146, 60),
        text: Color32::from_rgb(154, 52, 18),
    },
    source_steam: PillColors {
        fill: Color32::from_rgb(226, 238, 248),
        border: Color32::from_rgb(91, 143, 194),
        text: Color32::from_rgb(30, 73, 118),
    },
    source_epic: PillColors {
        fill: Color32::from_rgb(229, 231, 235),
        border: Color32::from_rgb(107, 114, 128),
        text: Color32::from_rgb(31, 41, 55),
    },
    source_gog: PillColors {
        fill: Color32::from_rgb(243, 232, 255),
        border: Color32::from_rgb(168, 85, 247),
        text: Color32::from_rgb(107, 33, 168),
    },
    source_ea: PillColors {
        fill: Color32::from_rgb(255, 228, 230),
        border: Color32::from_rgb(251, 113, 133),
        text: Color32::from_rgb(159, 18, 57),
    },
    source_ubisoft: PillColors {
        fill: Color32::from_rgb(237, 233, 254),
        border: Color32::from_rgb(139, 92, 246),
        text: Color32::from_rgb(91, 33, 182),
    },
    source_portable: PillColors {
        fill: Color32::from_rgb(250, 232, 255),
        border: Color32::from_rgb(232, 121, 249),
        text: Color32::from_rgb(134, 25, 143),
    },
    source_windows_feature: PillColors {
        fill: Color32::from_rgb(232, 245, 233),
        border: Color32::from_rgb(67, 160, 71),
        text: Color32::from_rgb(27, 94, 32),
    },
    source_windows_update: PillColors {
        fill: Color32::from_rgb(255, 243, 224),
        border: Color32::from_rgb(245, 158, 11),
        text: Color32::from_rgb(146, 64, 14),
    },
    drive_pill: PillColors {
        fill: Color32::from_rgb(236, 254, 255),
        border: Color32::from_rgb(103, 232, 249),
        text: Color32::from_rgb(21, 94, 117),
    },
    startup_source_run: PillColors {
        fill: Color32::from_rgb(241, 245, 249),
        border: Color32::from_rgb(148, 163, 184),
        text: Color32::from_rgb(51, 65, 85),
    },
    startup_source_run_once: PillColors {
        fill: Color32::from_rgb(255, 237, 213),
        border: Color32::from_rgb(251, 146, 60),
        text: Color32::from_rgb(154, 52, 18),
    },
    startup_source_startup_folder: PillColors {
        fill: Color32::from_rgb(224, 242, 254),
        border: Color32::from_rgb(56, 189, 248),
        text: Color32::from_rgb(3, 105, 161),
    },
    startup_source_scheduled_task: PillColors {
        fill: Color32::from_rgb(224, 231, 255),
        border: Color32::from_rgb(129, 140, 248),
        text: Color32::from_rgb(55, 48, 163),
    },
    startup_scope_user: PillColors {
        fill: Color32::from_rgb(204, 251, 241),
        border: Color32::from_rgb(45, 212, 191),
        text: Color32::from_rgb(17, 94, 89),
    },
    startup_scope_machine: PillColors {
        fill: Color32::from_rgb(243, 232, 255),
        border: Color32::from_rgb(168, 85, 247),
        text: Color32::from_rgb(107, 33, 168),
    },
};

pub const DARK: Tokens = Tokens {
    canvas: Color32::from_rgb(17, 21, 27),
    surface: Color32::from_rgb(24, 30, 39),
    surface_subtle: Color32::from_rgb(30, 37, 49),
    raised: Color32::from_rgb(36, 44, 57),
    sunken: Color32::from_rgb(14, 18, 24),
    well: Color32::from_rgb(18, 23, 30),
    input_bg: Color32::from_rgb(21, 26, 34),
    hover: Color32::from_rgb(33, 41, 54),
    pressed: Color32::from_rgb(41, 51, 66),
    border: Color32::from_rgb(41, 50, 65),
    border_strong: Color32::from_rgb(58, 70, 89),
    divider: Color32::from_rgb(34, 42, 54),
    control_border: Color32::from_rgb(91, 107, 130),
    control_border_hover: Color32::from_rgb(122, 139, 163),
    text: Color32::from_rgb(233, 237, 243),
    text_muted: Color32::from_rgb(175, 185, 200),
    text_faint: Color32::from_rgb(151, 162, 179),
    accent: Color32::from_rgb(34, 102, 198),
    accent_hover: Color32::from_rgb(42, 114, 214),
    accent_pressed: Color32::from_rgb(26, 86, 172),
    accent_text: Color32::from_rgb(128, 183, 255),
    accent_soft: Color32::from_rgb(25, 45, 71),
    accent_border: Color32::from_rgb(54, 96, 150),
    selection: Color32::from_rgb(29, 51, 78),
    focus: Color32::from_rgb(107, 173, 255),
    chip_on_bg: Color32::from_rgb(35, 44, 57),
    chip_on_border: Color32::from_rgb(104, 118, 138),
    success: Color32::from_rgb(110, 204, 144),
    success_soft: Color32::from_rgb(21, 47, 34),
    success_border: Color32::from_rgb(40, 92, 65),
    warning: Color32::from_rgb(235, 185, 92),
    warning_soft: Color32::from_rgb(53, 41, 17),
    warning_border: Color32::from_rgb(104, 78, 30),
    danger: Color32::from_rgb(244, 135, 135),
    danger_soft: Color32::from_rgb(61, 28, 31),
    danger_border: Color32::from_rgb(118, 51, 56),
    stripe: Color32::from_rgb(30, 37, 49),
    overlay_hover: Color32::from_rgba_unmultiplied_const(255, 255, 255, 16),
    overlay_pressed: Color32::from_rgba_unmultiplied_const(255, 255, 255, 28),
    accent_tint: Color32::from_rgba_unmultiplied_const(34, 102, 198, 56),
    bg_canvas: Color32::from_rgb(17, 21, 27),
    bg_panel: Color32::from_rgb(21, 26, 34),
    bg_elevated: Color32::from_rgb(24, 30, 39),
    hairline: Color32::from_rgb(41, 50, 65),
    badge_signed_fg: Color32::from_rgb(110, 204, 144),
    badge_signed_bg: Color32::from_rgb(21, 47, 34),
    badge_signed_border: Color32::from_rgb(40, 92, 65),
    badge_unsigned_fg: Color32::from_rgb(235, 185, 92),
    badge_unsigned_bg: Color32::from_rgb(53, 41, 17),
    badge_unsigned_border: Color32::from_rgb(104, 78, 30),
    badge_orphan_fg: Color32::from_rgb(244, 135, 135),
    badge_orphan_bg: Color32::from_rgb(61, 28, 31),
    badge_orphan_border: Color32::from_rgb(118, 51, 56),
    badge_invalid_fg: Color32::from_rgb(244, 135, 135),
    badge_invalid_bg: Color32::from_rgb(61, 28, 31),
    badge_invalid_border: Color32::from_rgb(118, 51, 56),
    badge_protected_fg: Color32::from_rgb(128, 183, 255),
    badge_protected_bg: Color32::from_rgb(25, 45, 71),
    badge_protected_border: Color32::from_rgb(54, 96, 150),
    rail_success: Color32::from_rgb(110, 204, 144),
    rail_warning: Color32::from_rgb(235, 185, 92),
    rail_danger: Color32::from_rgb(244, 135, 135),
    rail_info: Color32::from_rgb(34, 102, 198),
    signed_label: Color32::from_rgb(175, 185, 200),
    boot_enabled: PillColors {
        fill: Color32::from_rgb(18, 49, 82),
        border: Color32::from_rgb(52, 120, 180),
        text: Color32::from_rgb(147, 197, 253),
    },
    boot_disabled: PillColors {
        fill: Color32::from_rgb(36, 44, 57),
        border: Color32::from_rgb(86, 98, 116),
        text: Color32::from_rgb(160, 174, 192),
    },
    boot_none: PillColors {
        fill: Color32::from_rgb(35, 42, 52),
        border: Color32::from_rgb(71, 85, 105),
        text: Color32::from_rgb(148, 163, 184),
    },
    source_registry: PillColors {
        fill: Color32::from_rgb(30, 37, 48),
        border: Color32::from_rgb(59, 71, 88),
        text: Color32::from_rgb(203, 213, 225),
    },
    source_msi: PillColors {
        fill: Color32::from_rgb(30, 31, 58),
        border: Color32::from_rgb(79, 86, 166),
        text: Color32::from_rgb(165, 180, 252),
    },
    source_store: PillColors {
        fill: Color32::from_rgb(15, 41, 58),
        border: Color32::from_rgb(43, 110, 148),
        text: Color32::from_rgb(125, 211, 252),
    },
    source_winget: PillColors {
        fill: Color32::from_rgb(23, 37, 66),
        border: Color32::from_rgb(59, 104, 184),
        text: Color32::from_rgb(147, 197, 253),
    },
    source_scoop: PillColors {
        fill: Color32::from_rgb(14, 45, 44),
        border: Color32::from_rgb(36, 122, 117),
        text: Color32::from_rgb(94, 234, 212),
    },
    source_chocolatey: PillColors {
        fill: Color32::from_rgb(49, 32, 24),
        border: Color32::from_rgb(138, 82, 54),
        text: Color32::from_rgb(253, 186, 116),
    },
    source_steam: PillColors {
        fill: Color32::from_rgb(21, 38, 56),
        border: Color32::from_rgb(53, 99, 140),
        text: Color32::from_rgb(140, 194, 240),
    },
    source_epic: PillColors {
        fill: Color32::from_rgb(38, 40, 46),
        border: Color32::from_rgb(89, 94, 107),
        text: Color32::from_rgb(226, 232, 240),
    },
    source_gog: PillColors {
        fill: Color32::from_rgb(41, 26, 58),
        border: Color32::from_rgb(115, 66, 168),
        text: Color32::from_rgb(216, 180, 254),
    },
    source_ea: PillColors {
        fill: Color32::from_rgb(54, 27, 36),
        border: Color32::from_rgb(158, 63, 94),
        text: Color32::from_rgb(253, 164, 175),
    },
    source_ubisoft: PillColors {
        fill: Color32::from_rgb(31, 34, 66),
        border: Color32::from_rgb(87, 94, 194),
        text: Color32::from_rgb(180, 190, 254),
    },
    source_portable: PillColors {
        fill: Color32::from_rgb(51, 25, 50),
        border: Color32::from_rgb(140, 59, 136),
        text: Color32::from_rgb(240, 171, 252),
    },
    source_windows_feature: PillColors {
        fill: Color32::from_rgb(20, 48, 38),
        border: Color32::from_rgb(52, 168, 120),
        text: Color32::from_rgb(134, 239, 172),
    },
    source_windows_update: PillColors {
        fill: Color32::from_rgb(56, 40, 20),
        border: Color32::from_rgb(180, 120, 50),
        text: Color32::from_rgb(253, 200, 120),
    },
    drive_pill: PillColors {
        fill: Color32::from_rgb(18, 49, 62),
        border: Color32::from_rgb(53, 134, 160),
        text: Color32::from_rgb(165, 243, 252),
    },
    startup_source_run: PillColors {
        fill: Color32::from_rgb(30, 37, 48),
        border: Color32::from_rgb(59, 71, 88),
        text: Color32::from_rgb(203, 213, 225),
    },
    startup_source_run_once: PillColors {
        fill: Color32::from_rgb(49, 32, 24),
        border: Color32::from_rgb(138, 82, 54),
        text: Color32::from_rgb(253, 186, 116),
    },
    startup_source_startup_folder: PillColors {
        fill: Color32::from_rgb(15, 41, 58),
        border: Color32::from_rgb(43, 110, 148),
        text: Color32::from_rgb(125, 211, 252),
    },
    startup_source_scheduled_task: PillColors {
        fill: Color32::from_rgb(30, 31, 58),
        border: Color32::from_rgb(79, 86, 166),
        text: Color32::from_rgb(165, 180, 252),
    },
    startup_scope_user: PillColors {
        fill: Color32::from_rgb(14, 45, 44),
        border: Color32::from_rgb(36, 122, 117),
        text: Color32::from_rgb(94, 234, 212),
    },
    startup_scope_machine: PillColors {
        fill: Color32::from_rgb(41, 26, 58),
        border: Color32::from_rgb(115, 66, 168),
        text: Color32::from_rgb(216, 180, 254),
    },
};

#[derive(Clone, Copy)]
struct IconTint {
    background: Color32,
    foreground: Color32,
}

/// Muted category tones for metadata pills.
///
/// Deliberately outside the status tones: a startup source or scope says what
/// an entry *is*, not whether it is healthy, so it must never borrow
/// success/warning/danger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PillTone {
    Quiet,
    Accent,
}

/// Fill and text for a [`PillTone`], both taken from the active palette.
pub fn pill(tokens: &Tokens, tone: PillTone) -> (Color32, Color32) {
    match tone {
        PillTone::Quiet => (tokens.sunken, tokens.text_muted),
        PillTone::Accent => (tokens.accent_soft, tokens.accent_text),
    }
}

const ICON_TINTS_LIGHT: [IconTint; 8] = [
    IconTint {
        background: Color32::from_rgb(227, 238, 250),
        foreground: Color32::from_rgb(29, 78, 122),
    },
    IconTint {
        background: Color32::from_rgb(224, 241, 238),
        foreground: Color32::from_rgb(20, 88, 79),
    },
    IconTint {
        background: Color32::from_rgb(230, 242, 226),
        foreground: Color32::from_rgb(44, 91, 34),
    },
    IconTint {
        background: Color32::from_rgb(247, 238, 220),
        foreground: Color32::from_rgb(107, 74, 16),
    },
    IconTint {
        background: Color32::from_rgb(248, 231, 233),
        foreground: Color32::from_rgb(122, 47, 59),
    },
    IconTint {
        background: Color32::from_rgb(237, 232, 247),
        foreground: Color32::from_rgb(74, 58, 120),
    },
    IconTint {
        background: Color32::from_rgb(232, 237, 244),
        foreground: Color32::from_rgb(51, 70, 92),
    },
    IconTint {
        background: Color32::from_rgb(242, 236, 227),
        foreground: Color32::from_rgb(90, 74, 51),
    },
];

const ICON_TINTS_DARK: [IconTint; 8] = [
    IconTint {
        background: Color32::from_rgb(30, 52, 74),
        foreground: Color32::from_rgb(168, 205, 239),
    },
    IconTint {
        background: Color32::from_rgb(24, 58, 54),
        foreground: Color32::from_rgb(143, 212, 200),
    },
    IconTint {
        background: Color32::from_rgb(35, 58, 36),
        foreground: Color32::from_rgb(168, 210, 161),
    },
    IconTint {
        background: Color32::from_rgb(58, 47, 27),
        foreground: Color32::from_rgb(226, 196, 142),
    },
    IconTint {
        background: Color32::from_rgb(61, 36, 41),
        foreground: Color32::from_rgb(235, 166, 175),
    },
    IconTint {
        background: Color32::from_rgb(46, 39, 69),
        foreground: Color32::from_rgb(193, 178, 232),
    },
    IconTint {
        background: Color32::from_rgb(35, 47, 61),
        foreground: Color32::from_rgb(174, 194, 216),
    },
    IconTint {
        background: Color32::from_rgb(51, 44, 35),
        foreground: Color32::from_rgb(214, 195, 165),
    },
];

/// Deterministic, low-saturation fallback tile colors for a display name.
pub fn icon_tint(dark: bool, name: &str) -> (Color32, Color32) {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in name.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let palette = if dark {
        &ICON_TINTS_DARK
    } else {
        &ICON_TINTS_LIGHT
    };
    let tint = palette[(hash % palette.len() as u64) as usize];
    (tint.background, tint.foreground)
}

/// Surface and label pair for one treemap category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreemapTint {
    pub background: Color32,
    pub border: Color32,
    pub foreground: Color32,
}

/// Registry, MSI, Store, game launchers, package managers, orphaned, other.
pub const TREEMAP_LIGHT: [TreemapTint; 7] = [
    TreemapTint {
        background: Color32::from_rgb(191, 219, 254),
        border: Color32::from_rgb(37, 99, 235),
        foreground: Color32::from_rgb(15, 23, 42),
    },
    TreemapTint {
        background: Color32::from_rgb(165, 243, 252),
        border: Color32::from_rgb(14, 116, 144),
        foreground: Color32::from_rgb(15, 23, 42),
    },
    TreemapTint {
        background: Color32::from_rgb(187, 247, 208),
        border: Color32::from_rgb(21, 128, 61),
        foreground: Color32::from_rgb(15, 23, 42),
    },
    TreemapTint {
        background: Color32::from_rgb(253, 230, 138),
        border: Color32::from_rgb(180, 83, 9),
        foreground: Color32::from_rgb(15, 23, 42),
    },
    TreemapTint {
        background: Color32::from_rgb(221, 214, 254),
        border: Color32::from_rgb(124, 58, 237),
        foreground: Color32::from_rgb(15, 23, 42),
    },
    TreemapTint {
        background: Color32::from_rgb(254, 205, 211),
        border: Color32::from_rgb(225, 29, 72),
        foreground: Color32::from_rgb(15, 23, 42),
    },
    TreemapTint {
        background: Color32::from_rgb(203, 213, 225),
        border: Color32::from_rgb(71, 85, 105),
        foreground: Color32::from_rgb(15, 23, 42),
    },
];

pub const TREEMAP_DARK: [TreemapTint; 7] = [
    TreemapTint {
        background: Color32::from_rgb(28, 50, 74),
        border: Color32::from_rgb(46, 78, 112),
        foreground: Color32::from_rgb(174, 210, 244),
    },
    TreemapTint {
        background: Color32::from_rgb(22, 56, 54),
        border: Color32::from_rgb(38, 88, 84),
        foreground: Color32::from_rgb(148, 216, 206),
    },
    TreemapTint {
        background: Color32::from_rgb(31, 56, 36),
        border: Color32::from_rgb(50, 88, 58),
        foreground: Color32::from_rgb(170, 214, 165),
    },
    TreemapTint {
        background: Color32::from_rgb(58, 46, 24),
        border: Color32::from_rgb(92, 74, 40),
        foreground: Color32::from_rgb(232, 200, 142),
    },
    TreemapTint {
        background: Color32::from_rgb(44, 37, 68),
        border: Color32::from_rgb(72, 60, 108),
        foreground: Color32::from_rgb(198, 184, 238),
    },
    TreemapTint {
        background: Color32::from_rgb(62, 34, 40),
        border: Color32::from_rgb(98, 54, 64),
        foreground: Color32::from_rgb(238, 170, 178),
    },
    TreemapTint {
        background: Color32::from_rgb(34, 42, 54),
        border: Color32::from_rgb(56, 68, 86),
        foreground: Color32::from_rgb(176, 190, 208),
    },
];

pub fn treemap_tints(dark: bool) -> &'static [TreemapTint; 7] {
    if dark {
        &TREEMAP_DARK
    } else {
        &TREEMAP_LIGHT
    }
}

/// Lifts a tile fill without washing out the label.
pub fn treemap_hover(dark: bool, fill: Color32) -> Color32 {
    if dark {
        fill.lerp_to_gamma(Color32::WHITE, 0.08)
    } else {
        fill.lerp_to_gamma(Color32::BLACK, 0.06)
    }
}

pub fn tokens(ui: &Ui) -> &'static Tokens {
    tokens_for(ui.visuals().dark_mode)
}

pub fn tokens_for(dark: bool) -> &'static Tokens {
    if dark {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn semibold_family() -> FontFamily {
    // Called for every visible row and pill, so the name must not be rebuilt:
    // `Arc::from("semibold")` allocates a fresh string on each call.
    static SEMIBOLD: std::sync::OnceLock<FontFamily> = std::sync::OnceLock::new();
    SEMIBOLD
        .get_or_init(|| FontFamily::Name(Arc::from("semibold")))
        .clone()
}

pub fn semibold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(size, semibold_family()))
}

/// Applies the theme preference and the matching token palette.
///
/// The palette is re-applied whenever the resolved appearance changes so that
/// `System` follows live OS theme changes.
/// Returns true when the preference or resolved appearance changed and an
/// immediate repaint was requested.
pub fn apply(
    ctx: &Context,
    theme: ThemeSetting,
    last_theme: &mut Option<ThemeSetting>,
    last_dark: &mut Option<bool>,
) -> bool {
    let mut changed = false;
    if *last_theme != Some(theme) {
        ctx.set_theme(match theme {
            ThemeSetting::System => ThemePreference::System,
            ThemeSetting::Light => ThemePreference::Light,
            ThemeSetting::Dark => ThemePreference::Dark,
        });
        *last_theme = Some(theme);
        changed = true;
    }

    let dark = match theme {
        ThemeSetting::Light => false,
        ThemeSetting::Dark => true,
        ThemeSetting::System => ctx.style_of(ctx.theme()).visuals.dark_mode,
    };

    if *last_dark != Some(dark) {
        let active_theme = ctx.theme();
        let visuals = palette(dark);
        let mut style = (*ctx.style_of(active_theme)).clone();
        style.visuals = visuals.clone();
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(10.0, 4.0);
        style.spacing.interact_size = Vec2::new(32.0, 24.0);
        style.spacing.window_margin = Margin::same(12);
        style.spacing.menu_margin = Margin::same(8);
        style.spacing.indent = 14.0;
        style.spacing.combo_width = 82.0;
        style.spacing.text_edit_width = 340.0;
        style.spacing.icon_width = 16.0;
        style.spacing.icon_width_inner = 8.0;
        style.spacing.icon_spacing = 4.0;
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::new(16.0, semibold_family()));
        style
            .text_styles
            .insert(TextStyle::Body, FontId::new(13.0, FontFamily::Proportional));
        style.text_styles.insert(
            TextStyle::Button,
            FontId::new(13.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Small,
            FontId::new(11.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(11.5, FontFamily::Monospace),
        );
        // egui 0.35 debug rect-change warnings false-positive on virtualized
        // rows and shifted conditional layouts (emilk/egui#8092). Re-apply on
        // every theme rebuild so a Light/Dark switch cannot restore it.
        #[cfg(debug_assertions)]
        {
            style.debug.warn_if_rect_changes_id = false;
        }
        ctx.set_style_of(active_theme, style);
        ctx.set_visuals(visuals);
        *last_dark = Some(dark);
        changed = true;
    }
    if changed {
        ctx.request_repaint();
    }
    changed
}

/// Applies the theme at frame start and refreshes the root [`Ui`] that egui
/// built before `App::ui` ran. Every panel in the pass then resolves tokens
/// from the same palette and `dark_mode` flag.
pub fn apply_to_frame(
    ui: &mut Ui,
    theme: ThemeSetting,
    last_theme: &mut Option<ThemeSetting>,
    last_dark: &mut Option<bool>,
) -> bool {
    let changed = {
        let ctx = ui.ctx().clone();
        apply(&ctx, theme, last_theme, last_dark)
    };
    ui.set_style(ui.ctx().global_style());
    changed
}

/// Loads Segoe UI and a monospace face once, at startup.
///
/// Missing files are not fatal: egui's bundled fonts stay in each family as
/// fallback, including non-Latin coverage for headings.
pub fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();

    let regular = load_first(&["segoeui.ttf"]);
    let semibold = load_first(&["seguisb.ttf", "segoeuib.ttf"]);
    let mono = load_first(&["CascadiaMono.ttf", "consola.ttf"]);

    if let Some(data) = regular {
        fonts.font_data.insert(
            "rbu-segoe-ui".to_owned(),
            Arc::new(FontData::from_owned(data)),
        );
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "rbu-segoe-ui".to_owned());
    }

    if let Some(data) = mono {
        fonts
            .font_data
            .insert("rbu-mono".to_owned(), Arc::new(FontData::from_owned(data)));
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "rbu-mono".to_owned());
    }

    let fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut semibold_chain = Vec::new();
    if let Some(data) = semibold {
        fonts.font_data.insert(
            "rbu-segoe-ui-semibold".to_owned(),
            Arc::new(FontData::from_owned(data)),
        );
        semibold_chain.push("rbu-segoe-ui-semibold".to_owned());
    }
    if fonts.font_data.contains_key("rbu-segoe-ui") {
        semibold_chain.push("rbu-segoe-ui".to_owned());
    }
    semibold_chain.extend(fallback);
    fonts.families.insert(semibold_family(), semibold_chain);

    ctx.set_fonts(fonts);
}

fn load_first(names: &[&str]) -> Option<Vec<u8>> {
    for directory in font_directories() {
        for name in names {
            let path = directory.join(name);
            match fs::read(&path) {
                Ok(data) if !data.is_empty() => return Some(data),
                _ => {}
            }
        }
    }
    None
}

fn font_directories() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(windir) = std::env::var_os("WINDIR") {
        directories.push(PathBuf::from(windir).join("Fonts"));
    } else {
        directories.push(PathBuf::from(r"C:\Windows\Fonts"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        directories.push(
            PathBuf::from(local)
                .join("Microsoft")
                .join("Windows")
                .join("Fonts"),
        );
    }
    directories
}

fn palette(dark: bool) -> Visuals {
    let tokens = tokens_for(dark);
    let mut visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    visuals.dark_mode = dark;
    visuals.panel_fill = tokens.canvas;
    visuals.window_fill = tokens.surface;
    visuals.faint_bg_color = tokens.stripe;
    visuals.extreme_bg_color = tokens.sunken;
    visuals.override_text_color = Some(tokens.text);
    visuals.weak_text_color = Some(tokens.text_muted);
    visuals.selection.bg_fill = tokens.selection;
    visuals.selection.stroke = Stroke::new(1.0, tokens.focus);
    visuals.hyperlink_color = tokens.accent_text;
    visuals.warn_fg_color = tokens.warning;
    visuals.error_fg_color = tokens.danger;
    visuals.window_stroke = Stroke::new(1.0, tokens.border);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(6);
    visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 96 } else { 36 }),
    };
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 4],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 80 } else { 28 }),
    };

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = tokens.surface;
    widgets.noninteractive.weak_bg_fill = tokens.surface;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, tokens.border);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, tokens.text);
    widgets.noninteractive.corner_radius = CornerRadius::same(4);
    widgets.noninteractive.expansion = 0.0;

    widgets.inactive.bg_fill = tokens.surface;
    widgets.inactive.weak_bg_fill = tokens.surface;
    widgets.inactive.bg_stroke = Stroke::new(1.0, tokens.border);
    widgets.inactive.fg_stroke = Stroke::new(1.0, tokens.text);
    widgets.inactive.corner_radius = CornerRadius::same(4);
    widgets.inactive.expansion = 0.0;

    widgets.hovered.bg_fill = tokens.hover;
    widgets.hovered.weak_bg_fill = tokens.hover;
    widgets.hovered.bg_stroke = Stroke::new(1.0, tokens.border_strong);
    widgets.hovered.fg_stroke = Stroke::new(1.0, tokens.text);
    widgets.hovered.corner_radius = CornerRadius::same(4);
    widgets.hovered.expansion = 0.0;

    widgets.active.bg_fill = tokens.pressed;
    widgets.active.weak_bg_fill = tokens.pressed;
    widgets.active.bg_stroke = Stroke::new(1.0, tokens.border_strong);
    widgets.active.fg_stroke = Stroke::new(1.0, tokens.text);
    widgets.active.corner_radius = CornerRadius::same(4);
    widgets.active.expansion = 0.0;

    widgets.open.bg_fill = tokens.raised;
    widgets.open.weak_bg_fill = tokens.raised;
    widgets.open.bg_stroke = Stroke::new(1.0, tokens.border);
    widgets.open.fg_stroke = Stroke::new(1.0, tokens.text);
    widgets.open.corner_radius = CornerRadius::same(4);
    widgets.open.expansion = 0.0;

    visuals
}

pub fn accent(ui: &Ui) -> Color32 {
    tokens(ui).accent_text
}

pub fn accent_fill(ui: &Ui) -> Color32 {
    tokens(ui).accent
}

/// Disabled-row App links keep a muted accent rather than collapsing to gray,
/// staying at or above 4.5:1 on `surface` in both themes.
pub fn dimmed_accent_text(tokens: &Tokens) -> Color32 {
    let [red, green, blue, _] = tokens.accent_text.to_srgba_unmultiplied();
    let surface = tokens.surface;
    let mix = |foreground: u8, background: u8| -> u8 {
        ((u16::from(foreground) * 90 + u16::from(background) * 10 + 50) / 100) as u8
    };
    Color32::from_rgb(
        mix(red, surface.r()),
        mix(green, surface.g()),
        mix(blue, surface.b()),
    )
}

pub fn success(ui: &Ui) -> Color32 {
    tokens(ui).success
}

pub fn warning(ui: &Ui) -> Color32 {
    tokens(ui).warning
}

pub fn danger(ui: &Ui) -> Color32 {
    tokens(ui).danger
}

pub fn muted(ui: &Ui) -> Color32 {
    tokens(ui).text_muted
}

pub fn faint(ui: &Ui) -> Color32 {
    tokens(ui).text_faint
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(value: u8) -> f32 {
        let value = f32::from(value) / 255.0;
        if value <= 0.039_28 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }

    fn luminance(color: Color32) -> f32 {
        0.212_6 * channel(color.r()) + 0.715_2 * channel(color.g()) + 0.072_2 * channel(color.b())
    }

    fn contrast(first: Color32, second: Color32) -> f32 {
        let first = luminance(first);
        let second = luminance(second);
        let (light, dark) = if first > second {
            (first, second)
        } else {
            (second, first)
        };
        (light + 0.05) / (dark + 0.05)
    }

    fn saturation(color: Color32) -> f32 {
        let max = f32::from(color.r().max(color.g()).max(color.b())) / 255.0;
        let min = f32::from(color.r().min(color.g()).min(color.b())) / 255.0;
        if max == 0.0 {
            0.0
        } else {
            (max - min) / max
        }
    }

    fn value(color: Color32) -> f32 {
        f32::from(color.r().max(color.g()).max(color.b())) / 255.0
    }

    fn assert_contrast(first: Color32, second: Color32, minimum: f32, label: &str) {
        let ratio = contrast(first, second);
        assert!(
            ratio >= minimum,
            "{label}: contrast {ratio:.2} is below {minimum:.1}"
        );
    }

    fn over(foreground: Color32, background: Color32) -> Color32 {
        let [red, green, blue, alpha] = foreground.to_srgba_unmultiplied();
        let alpha = f32::from(alpha) / 255.0;
        let mix = |foreground: u8, background: u8| {
            (f32::from(foreground) * alpha + f32::from(background) * (1.0 - alpha)).round() as u8
        };
        Color32::from_rgb(
            mix(red, background.r()),
            mix(green, background.g()),
            mix(blue, background.b()),
        )
    }

    fn tinted(color: Color32, alpha: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
    }

    #[test]
    fn light_palette_meets_contrast_targets() {
        for background in [LIGHT.canvas, LIGHT.surface] {
            assert_contrast(LIGHT.text, background, 4.5, "light text");
            assert_contrast(LIGHT.text_muted, background, 4.5, "light muted");
            assert_contrast(LIGHT.text_faint, background, 4.5, "light faint");
        }
        assert_contrast(LIGHT.accent_text, LIGHT.surface, 4.5, "light accent");
        assert_contrast(Color32::WHITE, LIGHT.accent, 4.5, "light on accent");
        assert_contrast(
            Color32::WHITE,
            LIGHT.accent_hover,
            4.5,
            "light on accent hover",
        );
        assert_contrast(LIGHT.success, LIGHT.success_soft, 4.5, "light success");
        assert_contrast(LIGHT.warning, LIGHT.warning_soft, 4.5, "light warning");
        assert_contrast(LIGHT.danger, LIGHT.danger_soft, 4.5, "light danger");
        assert_contrast(LIGHT.focus, LIGHT.canvas, 3.0, "light focus");
        // WCAG 1.4.11: control outlines stay perceivable on both elevations.
        for background in [LIGHT.surface, LIGHT.canvas] {
            assert_contrast(
                LIGHT.control_border,
                background,
                3.0,
                "light control border",
            );
        }
        // Faint captions also sit inside recessed wells and the status bar.
        for background in [LIGHT.sunken, LIGHT.well] {
            assert_contrast(LIGHT.text_faint, background, 4.5, "light faint recessed");
        }
    }

    #[test]
    fn dark_palette_meets_contrast_targets() {
        for background in [DARK.canvas, DARK.surface] {
            assert_contrast(DARK.text, background, 4.5, "dark text");
            assert_contrast(DARK.text_muted, background, 4.5, "dark muted");
            assert_contrast(DARK.text_faint, background, 4.5, "dark faint");
        }
        assert_contrast(DARK.accent_text, DARK.surface, 4.5, "dark accent");
        assert_contrast(Color32::WHITE, DARK.accent, 4.5, "dark on accent");
        assert_contrast(
            Color32::WHITE,
            DARK.accent_hover,
            4.5,
            "dark on accent hover",
        );
        assert_contrast(DARK.success, DARK.success_soft, 4.5, "dark success");
        assert_contrast(DARK.warning, DARK.warning_soft, 4.5, "dark warning");
        assert_contrast(DARK.danger, DARK.danger_soft, 4.5, "dark danger");
        assert_contrast(DARK.focus, DARK.canvas, 3.0, "dark focus");
        for background in [DARK.surface, DARK.canvas] {
            assert_contrast(DARK.control_border, background, 3.0, "dark control border");
        }
        for background in [DARK.sunken, DARK.well] {
            assert_contrast(DARK.text_faint, background, 4.5, "dark faint recessed");
        }
    }

    #[test]
    fn icon_tints_meet_contrast_targets() {
        for (dark, palette) in [(false, &ICON_TINTS_LIGHT), (true, &ICON_TINTS_DARK)] {
            let label = if dark { "dark" } else { "light" };
            for tint in palette {
                assert_contrast(
                    tint.foreground,
                    tint.background,
                    4.5,
                    &format!("{label} icon tint"),
                );
            }
        }
    }

    #[test]
    fn treemap_tints_meet_contrast_targets() {
        for (dark, palette) in [(false, &TREEMAP_LIGHT), (true, &TREEMAP_DARK)] {
            let label = if dark { "dark" } else { "light" };
            for tint in palette {
                assert_contrast(
                    tint.foreground,
                    tint.background,
                    4.5,
                    &format!("{label} treemap tile"),
                );
                assert_contrast(
                    tint.foreground,
                    treemap_hover(dark, tint.background),
                    4.5,
                    &format!("{label} treemap hover"),
                );
                if !dark {
                    assert_contrast(
                        tint.foreground,
                        tint.background,
                        7.0,
                        "light treemap tile text",
                    );
                    assert_contrast(tint.border, tint.background, 3.0, "light treemap border");
                    assert_contrast(tint.border, LIGHT.well, 3.0, "light treemap border on well");
                    assert_contrast(
                        LIGHT.accent_text,
                        tint.background,
                        3.0,
                        "light treemap selected outline",
                    );
                    assert_contrast(
                        LIGHT.focus,
                        tint.background,
                        3.0,
                        "light treemap focus outline",
                    );
                }
            }
        }
    }

    #[test]
    fn light_theme_meets_crisp_wcag_contrast_targets() {
        // Text stays readable across the full Fluent surface hierarchy,
        // including the cooler chrome, pure-white table, and recessed wells.
        for background in [
            LIGHT.canvas,
            LIGHT.surface,
            LIGHT.surface_subtle,
            LIGHT.bg_panel,
            LIGHT.well,
            LIGHT.sunken,
            LIGHT.hover,
            LIGHT.pressed,
            LIGHT.selection,
        ] {
            for (name, color) in [
                ("primary", LIGHT.text),
                ("secondary", LIGHT.text_muted),
                ("muted", LIGHT.text_faint),
            ] {
                assert_contrast(
                    color,
                    background,
                    4.5,
                    &format!("light {name} text on {}", describe(background)),
                );
            }
        }

        // Semantic foregrounds stay >= 4.5:1 on both neutral surfaces and
        // their own badge/row-tint washes.
        for (name, fg, bg) in [
            ("signed", LIGHT.badge_signed_fg, LIGHT.badge_signed_bg),
            ("unsigned", LIGHT.badge_unsigned_fg, LIGHT.badge_unsigned_bg),
            ("orphan", LIGHT.badge_orphan_fg, LIGHT.badge_orphan_bg),
            ("invalid", LIGHT.badge_invalid_fg, LIGHT.badge_invalid_bg),
            (
                "protected",
                LIGHT.badge_protected_fg,
                LIGHT.badge_protected_bg,
            ),
        ] {
            assert_contrast(fg, bg, 4.5, &format!("light {name} badge text"));
            for background in [LIGHT.canvas, LIGHT.surface, LIGHT.bg_panel] {
                assert_contrast(
                    fg,
                    background,
                    4.5,
                    &format!("light {name} on {}", describe(background)),
                );
            }
        }
        for background in [LIGHT.surface, LIGHT.canvas, LIGHT.bg_panel] {
            for (name, color) in [
                ("success", LIGHT.success),
                ("warning", LIGHT.warning),
                ("danger", LIGHT.danger),
                ("accent", LIGHT.accent_text),
            ] {
                assert_contrast(
                    color,
                    background,
                    4.5,
                    &format!("light semantic {name} on {}", describe(background)),
                );
            }
        }

        // Non-text cues: control outlines, focus rings, and active chip borders
        // stay >= 3:1. Rail accents are verified separately below.
        for background in [LIGHT.surface, LIGHT.canvas, LIGHT.bg_panel] {
            for (name, color) in [
                ("focus ring", LIGHT.focus),
                ("control outline", LIGHT.control_border),
                ("active chip outline", LIGHT.chip_on_border),
            ] {
                assert_contrast(
                    color,
                    background,
                    3.0,
                    &format!("light {name} on {}", describe(background)),
                );
            }
        }
        for tint in &ICON_TINTS_LIGHT {
            assert_contrast(
                tint.foreground,
                tint.background,
                3.0,
                "light icon foreground",
            );
        }
    }

    #[test]
    fn light_rail_accents_are_vivid_and_split_from_text_tokens() {
        assert_eq!(LIGHT.rail_success, Color32::from_rgb(22, 163, 74));
        assert_eq!(LIGHT.rail_warning, Color32::from_rgb(245, 158, 11));
        assert_eq!(LIGHT.rail_danger, Color32::from_rgb(239, 68, 68));
        assert_eq!(LIGHT.rail_info, Color32::from_rgb(37, 99, 235));
        assert_eq!(LIGHT.signed_label, Color32::from_rgb(21, 128, 61));
        assert_ne!(LIGHT.rail_success, LIGHT.success);
        assert_ne!(LIGHT.rail_warning, LIGHT.warning);
        assert_ne!(LIGHT.rail_danger, LIGHT.danger);
        assert_ne!(LIGHT.rail_info, LIGHT.accent_text);

        // Dark mode keeps its existing semantic tone mapping.
        assert_eq!(DARK.rail_success, DARK.success);
        assert_eq!(DARK.rail_warning, DARK.warning);
        assert_eq!(DARK.rail_danger, DARK.danger);
        assert_eq!(DARK.rail_info, DARK.accent);

        for (name, color, minimum) in [
            ("signed", LIGHT.rail_success, 3.0),
            ("danger", LIGHT.rail_danger, 3.0),
            ("protected", LIGHT.rail_info, 3.0),
            // Spec-mandated vivid amber is ~2.15:1 on white; its saturation,
            // inset pill geometry, and adjacent labels keep the state legible.
            ("unsigned", LIGHT.rail_warning, 2.0),
        ] {
            assert_contrast(
                color,
                Color32::WHITE,
                minimum,
                &format!("light {name} rail on white"),
            );
            assert!(
                saturation(color) >= 0.70,
                "light {name} rail is muddy: saturation {:.2}",
                saturation(color)
            );
            assert!(
                value(color) >= 0.60,
                "light {name} rail is too dark: value {:.2}",
                value(color)
            );
        }
        for background in [LIGHT.surface, LIGHT.canvas, LIGHT.bg_panel] {
            assert_contrast(LIGHT.signed_label, background, 4.5, "light signed label");
        }
    }

    #[test]
    fn light_status_badges_use_crisp_distinct_semantic_palettes() {
        assert_eq!(LIGHT.badge_signed_fg, Color32::from_rgb(22, 101, 52));
        assert_eq!(LIGHT.badge_signed_bg, Color32::from_rgb(220, 252, 231));
        assert_eq!(LIGHT.badge_signed_border, Color32::from_rgb(34, 197, 94));
        assert_eq!(LIGHT.badge_unsigned_fg, Color32::from_rgb(146, 64, 14));
        assert_eq!(LIGHT.badge_unsigned_bg, Color32::from_rgb(254, 243, 199));
        assert_eq!(LIGHT.badge_unsigned_border, Color32::from_rgb(245, 158, 11));
        assert_eq!(LIGHT.badge_orphan_fg, Color32::from_rgb(185, 28, 28));
        assert_eq!(LIGHT.badge_orphan_bg, Color32::from_rgb(254, 226, 226));
        assert_eq!(LIGHT.badge_orphan_border, Color32::from_rgb(239, 68, 68));
        assert_eq!(LIGHT.badge_invalid_fg, Color32::from_rgb(185, 28, 28));
        assert_eq!(LIGHT.badge_invalid_bg, Color32::from_rgb(254, 226, 226));
        assert_eq!(LIGHT.badge_invalid_border, Color32::from_rgb(239, 68, 68));
        assert_ne!(LIGHT.badge_unsigned_bg, LIGHT.badge_orphan_bg);
        assert_ne!(LIGHT.badge_unsigned_border, LIGHT.badge_orphan_border);
        assert_ne!(LIGHT.badge_unsigned_fg, LIGHT.badge_orphan_fg);
    }

    #[test]
    fn orphan_badges_use_the_danger_palette_in_both_themes() {
        for (label, palette) in [("light", &LIGHT), ("dark", &DARK)] {
            assert_eq!(
                palette.badge_orphan_fg, palette.badge_invalid_fg,
                "{label}: orphan foreground must match danger"
            );
            assert_eq!(
                palette.badge_orphan_bg, palette.badge_invalid_bg,
                "{label}: orphan fill must match danger"
            );
            assert_eq!(
                palette.badge_orphan_border, palette.badge_invalid_border,
                "{label}: orphan border must match danger"
            );
        }
    }

    #[test]
    fn startup_cell_text_meets_contrast_targets() {
        for (palette, label) in [(&LIGHT, "light"), (&DARK, "dark")] {
            // Startup Source, Scope and Status cells are plain text now, so the
            // exception-only badge rule leaves no tone palette to check here.
            // Disabled startup rows swap the tinted icon for this flat tile.
            assert_contrast(
                palette.text_muted,
                palette.sunken,
                4.5,
                &format!("{label} disabled startup icon"),
            );
            // The `Disabled` status label and command cells stay faint/muted
            // across the row's fills, so those pairs must stay readable too.
            assert_contrast(
                palette.text_faint,
                palette.surface,
                4.5,
                &format!("{label} disabled startup status"),
            );
            assert_contrast(
                palette.text_faint,
                palette.hover,
                4.5,
                &format!("{label} disabled startup status hover"),
            );
            for fill in [
                palette.canvas,
                palette.surface,
                palette.hover,
                palette.pressed,
            ] {
                assert_contrast(
                    palette.text_muted,
                    fill,
                    4.5,
                    &format!("{label} startup row text"),
                );
            }
            // The status dot is a non-text cue; the label always carries the
            // state, so only 3:1 is required of the dot against the surface.
            assert_contrast(
                palette.success,
                palette.surface,
                3.0,
                &format!("{label} startup enabled dot"),
            );
        }
    }

    #[test]
    fn icon_tint_is_deterministic() {
        assert_eq!(icon_tint(false, "Spotify"), icon_tint(false, "Spotify"));
        assert_eq!(icon_tint(true, "Spotify"), icon_tint(true, "Spotify"));
        let samples = ["A", "7", "Steam", "Microsoft Edge"];
        let first = samples.map(|name| icon_tint(false, name));
        assert!(first.windows(2).any(|pair| pair[0] != pair[1]));
    }

    #[test]
    fn translucent_fills_keep_text_readable() {
        for background in [LIGHT.canvas, LIGHT.surface] {
            let accent = over(LIGHT.accent_tint, background);
            assert_contrast(LIGHT.accent_text, accent, 4.5, "light accent tint");
            let divider = over(LIGHT.divider, background);
            assert!(
                contrast(divider, background) > 1.03,
                "light divider invisible"
            );
        }
        for background in [DARK.canvas, DARK.surface] {
            let accent = over(DARK.accent_tint, background);
            assert_contrast(DARK.accent_text, accent, 4.5, "dark accent tint");
            let divider = over(DARK.divider, background);
            assert!(
                contrast(divider, background) > 1.03,
                "dark divider invisible"
            );
        }
        for (background, alpha, tones) in [
            (
                LIGHT.canvas,
                16,
                [LIGHT.success, LIGHT.warning, LIGHT.danger],
            ),
            (
                LIGHT.surface,
                16,
                [LIGHT.success, LIGHT.warning, LIGHT.danger],
            ),
            (DARK.canvas, 44, [DARK.success, DARK.warning, DARK.danger]),
            (DARK.surface, 44, [DARK.success, DARK.warning, DARK.danger]),
        ] {
            for tone in tones {
                let fill = over(tinted(tone, alpha), background);
                assert_contrast(tone, fill, 4.5, "badge tint");
            }
        }
    }

    /// States the curated table above does not cover: a selected row, the
    /// selection rail, control outlines on their own fills, and the translucent
    /// danger tints every destructive control composites over its parent.
    #[test]
    fn interactive_states_meet_contrast_targets() {
        for (palette, label) in [(&LIGHT, "light"), (&DARK, "dark")] {
            // Selected rows keep neutral and faint text.
            for color in [palette.text, palette.text_muted, palette.text_faint] {
                assert_contrast(
                    color,
                    palette.selection,
                    4.5,
                    &format!("{label} selected row text"),
                );
            }
            // The 3px selection rail is the only non-text cue left in the table.
            assert_contrast(
                palette.accent_text,
                palette.selection,
                3.0,
                &format!("{label} selection rail"),
            );
            // Control outlines that sit on a fill other than surface/canvas.
            assert_contrast(
                palette.control_border,
                palette.input_bg,
                3.0,
                &format!("{label} search field outline"),
            );
            assert_contrast(
                palette.chip_on_border,
                palette.chip_on_bg,
                3.0,
                &format!("{label} active chip outline"),
            );
            // Danger buttons: translucent tint over the card and over the canvas.
            for background in [palette.surface, palette.canvas] {
                for alpha in [28, 36, 44] {
                    let fill = over(tinted(palette.danger, alpha), background);
                    assert_contrast(
                        palette.danger,
                        fill,
                        4.5,
                        &format!(
                            "{label} danger button {alpha} over {}",
                            describe(background)
                        ),
                    );
                }
            }
            // Danger ghost actions sit on a selected startup row.
            for alpha in [22, 26] {
                let fill = over(tinted(palette.danger, alpha), palette.selection);
                assert_contrast(
                    palette.danger,
                    fill,
                    4.5,
                    &format!("{label} danger ghost {alpha}"),
                );
            }
        }
    }

    fn describe(color: Color32) -> String {
        format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct PaintedTheme {
        dark: bool,
        canvas: Color32,
        surface: Color32,
    }

    fn painted_theme(theme: ThemeSetting) -> PaintedTheme {
        let dark = theme == ThemeSetting::Dark;
        let palette = tokens_for(dark);
        PaintedTheme {
            dark,
            canvas: palette.canvas,
            surface: palette.surface,
        }
    }

    fn paint_theme_frame(
        ctx: &Context,
        theme: &mut ThemeSetting,
        pending: &mut Option<ThemeSetting>,
        applied_theme: &mut Option<ThemeSetting>,
        applied_dark: &mut Option<bool>,
        select_in_top_bar: Option<ThemeSetting>,
    ) -> (egui::FullOutput, Vec<PaintedTheme>, Option<ThemeSetting>) {
        let mut samples = Vec::new();
        let mut requested = None;
        let full = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(960.0, 640.0),
                )),
                ..Default::default()
            },
            |ui| {
                if let Some(next) = pending.take() {
                    *theme = next;
                }
                let _ = apply_to_frame(ui, *theme, applied_theme, applied_dark);
                samples.push(PaintedTheme {
                    dark: ui.visuals().dark_mode,
                    canvas: tokens(ui).canvas,
                    surface: tokens(ui).surface,
                });
                egui::Panel::top("atomic-theme-top").show(ui, |ui| {
                    samples.push(PaintedTheme {
                        dark: ui.visuals().dark_mode,
                        canvas: tokens(ui).canvas,
                        surface: tokens(ui).surface,
                    });
                    if let Some(next) = select_in_top_bar {
                        if pending.is_none() && *theme != next {
                            *pending = Some(next);
                            requested = Some(next);
                            ui.ctx().request_repaint();
                        }
                    }
                });
                egui::Panel::bottom("atomic-theme-bottom").show(ui, |ui| {
                    samples.push(PaintedTheme {
                        dark: ui.visuals().dark_mode,
                        canvas: tokens(ui).canvas,
                        surface: tokens(ui).surface,
                    });
                });
                egui::Panel::left("atomic-theme-sidebar").show(ui, |ui| {
                    samples.push(PaintedTheme {
                        dark: ui.visuals().dark_mode,
                        canvas: tokens(ui).canvas,
                        surface: tokens(ui).surface,
                    });
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    samples.push(PaintedTheme {
                        dark: ui.visuals().dark_mode,
                        canvas: tokens(ui).canvas,
                        surface: tokens(ui).surface,
                    });
                });
            },
        );
        (full, samples, requested)
    }

    #[test]
    fn theme_switches_are_atomic_and_request_immediate_repaint() {
        for (from, to) in [
            (ThemeSetting::Light, ThemeSetting::Dark),
            (ThemeSetting::Dark, ThemeSetting::Light),
        ] {
            let ctx = Context::default();
            install_fonts(&ctx);
            let mut theme = from;
            let mut pending = None;
            let mut applied_theme = None;
            let mut applied_dark = None;
            for _ in 0..2 {
                let (_, samples, _) = paint_theme_frame(
                    &ctx,
                    &mut theme,
                    &mut pending,
                    &mut applied_theme,
                    &mut applied_dark,
                    None,
                );
                assert!(samples.iter().all(|sample| *sample == painted_theme(from)));
            }
            // Warm styles also have animation disabled for deterministic frames.
            ctx.all_styles_mut(|style| style.animation_time = 0.0);

            // Selecting a theme in the top bar only queues it and requests a
            // repaint. The rest of this frame stays on the old theme.
            let (selected_output, selected_samples, requested) = paint_theme_frame(
                &ctx,
                &mut theme,
                &mut pending,
                &mut applied_theme,
                &mut applied_dark,
                Some(to),
            );
            assert_eq!(requested, Some(to));
            assert_eq!(pending, Some(to));
            assert_eq!(theme, from, "active theme must not mutate mid-frame");
            assert!(
                selected_samples
                    .iter()
                    .all(|sample| *sample == painted_theme(from)),
                "{from:?}->{to:?}: selection frame mixed themes: {selected_samples:?}"
            );
            assert!(
                selected_output.viewport_output[&egui::ViewportId::ROOT]
                    .repaint_delay
                    .is_zero(),
                "{from:?}->{to:?}: theme selection must request an immediate repaint"
            );

            // The queued theme commits at the top of the next frame. The root
            // Ui and every panel resolve from the exact same new palette.
            let (applied_output, applied_samples, _) = paint_theme_frame(
                &ctx,
                &mut theme,
                &mut pending,
                &mut applied_theme,
                &mut applied_dark,
                None,
            );
            assert_eq!(theme, to);
            assert_eq!(pending, None);
            assert!(
                applied_output.viewport_output[&egui::ViewportId::ROOT]
                    .repaint_delay
                    .is_zero(),
                "{from:?}->{to:?}: applying the theme must request an immediate repaint"
            );
            assert!(
                applied_samples
                    .iter()
                    .all(|sample| *sample == painted_theme(to)),
                "{from:?}->{to:?}: painted frame split across themes: {applied_samples:?}"
            );
            let expected_egui_theme = match to {
                ThemeSetting::Light => egui::Theme::Light,
                ThemeSetting::Dark => egui::Theme::Dark,
                ThemeSetting::System => unreachable!("explicit switch"),
            };
            assert_eq!(ctx.theme(), expected_egui_theme);
            assert!(ctx.global_style().visuals.dark_mode == (to == ThemeSetting::Dark));
            assert_eq!(
                ctx.global_style().visuals.panel_fill,
                tokens_for(to == ThemeSetting::Dark).canvas
            );
            assert_eq!(
                ctx.global_style().visuals.window_fill,
                tokens_for(to == ThemeSetting::Dark).surface
            );
        }
    }

    #[test]
    fn system_theme_changes_reapply_palette_and_request_repaint() {
        let ctx = Context::default();
        install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        let mut run = |system: egui::Theme| {
            let mut observed = (false, false, Color32::BLACK, Color32::BLACK);
            let full = ctx.run_ui(
                egui::RawInput {
                    system_theme: Some(system),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 640.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let changed = apply_to_frame(
                        ui,
                        ThemeSetting::System,
                        &mut applied_theme,
                        &mut applied_dark,
                    );
                    observed = (
                        changed,
                        ui.visuals().dark_mode,
                        tokens(ui).canvas,
                        ui.ctx().global_style().visuals.panel_fill,
                    );
                },
            );
            (full, observed)
        };

        let (light_output, (light_changed, light_dark, light_canvas, light_global)) =
            run(egui::Theme::Light);
        assert!(light_changed);
        assert!(!light_dark);
        assert_eq!(light_canvas, LIGHT.canvas);
        assert_eq!(light_global, LIGHT.canvas);
        assert!(light_output.viewport_output[&egui::ViewportId::ROOT]
            .repaint_delay
            .is_zero());

        let (dark_output, (dark_changed, dark_dark, dark_canvas, dark_global)) =
            run(egui::Theme::Dark);
        assert!(dark_changed);
        assert!(dark_dark);
        assert_eq!(dark_canvas, DARK.canvas);
        assert_eq!(dark_global, DARK.canvas);
        assert!(dark_output.viewport_output[&egui::ViewportId::ROOT]
            .repaint_delay
            .is_zero());

        let (_, (same_changed, same_dark, same_canvas, _)) = run(egui::Theme::Dark);
        assert!(!same_changed);
        assert!(same_dark);
        assert_eq!(same_canvas, DARK.canvas);
    }

    #[test]
    fn apply_pushes_theme_to_context() {
        let ctx = Context::default();
        let mut applied_theme = None;
        let mut applied_dark = None;

        assert!(apply(
            &ctx,
            ThemeSetting::Dark,
            &mut applied_theme,
            &mut applied_dark,
        ));
        assert!(ctx.has_requested_repaint());
        assert_eq!(applied_theme, Some(ThemeSetting::Dark));
        assert_eq!(applied_dark, Some(true));
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        assert!(ctx.style_of(egui::Theme::Dark).visuals.dark_mode);
        #[cfg(debug_assertions)]
        assert!(
            !ctx.style_of(egui::Theme::Dark)
                .debug
                .warn_if_rect_changes_id
        );

        assert!(apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        ));
        assert_eq!(applied_dark, Some(false));
        assert_eq!(ctx.theme(), egui::Theme::Light);
        assert!(!ctx.style_of(egui::Theme::Light).visuals.dark_mode);
        #[cfg(debug_assertions)]
        assert!(
            !ctx.style_of(egui::Theme::Light)
                .debug
                .warn_if_rect_changes_id
        );
        assert!(!apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        ));
    }

    #[test]
    fn phase1_surface_aliases_and_panel_tier() {
        for (dark, palette) in [(false, &LIGHT), (true, &DARK)] {
            let label = if dark { "dark" } else { "light" };
            assert_eq!(palette.bg_canvas, palette.canvas, "{label} bg_canvas");
            assert_eq!(palette.bg_elevated, palette.surface, "{label} bg_elevated");
            assert_eq!(palette.hairline, palette.border, "{label} hairline");
            assert_ne!(palette.bg_panel, palette.bg_canvas, "{label} panel tier");
            assert_ne!(palette.bg_panel, palette.bg_elevated, "{label} panel tier");
            assert_contrast(
                palette.text_muted,
                palette.bg_panel,
                4.5,
                &format!("{label} muted on panel"),
            );
            assert_contrast(
                palette.text_faint,
                palette.bg_panel,
                4.5,
                &format!("{label} faint on panel"),
            );
        }
        assert_eq!(LIGHT.canvas, Color32::from_rgb(241, 244, 248));
        assert_eq!(LIGHT.surface, Color32::from_rgb(255, 255, 255));
        assert_eq!(LIGHT.bg_panel, Color32::from_rgb(246, 248, 250));
        assert_eq!(LIGHT.border, Color32::from_rgb(203, 212, 225));
        assert_eq!(LIGHT.divider, Color32::from_rgb(208, 216, 226));
        assert_eq!(LIGHT.text, Color32::from_rgb(17, 24, 39));
        assert_eq!(LIGHT.text_muted, Color32::from_rgb(55, 65, 81));
        assert_eq!(LIGHT.text_faint, Color32::from_rgb(91, 101, 116));
        assert_eq!(DARK.bg_panel, Color32::from_rgb(21, 26, 34));
    }

    #[test]
    fn phase1_status_badges_meet_contrast() {
        for (dark, palette) in [(false, &LIGHT), (true, &DARK)] {
            let label = if dark { "dark" } else { "light" };
            for (name, fg, bg, border) in [
                (
                    "signed",
                    palette.badge_signed_fg,
                    palette.badge_signed_bg,
                    palette.badge_signed_border,
                ),
                (
                    "unsigned",
                    palette.badge_unsigned_fg,
                    palette.badge_unsigned_bg,
                    palette.badge_unsigned_border,
                ),
                (
                    "orphan",
                    palette.badge_orphan_fg,
                    palette.badge_orphan_bg,
                    palette.badge_orphan_border,
                ),
                (
                    "invalid",
                    palette.badge_invalid_fg,
                    palette.badge_invalid_bg,
                    palette.badge_invalid_border,
                ),
                (
                    "protected",
                    palette.badge_protected_fg,
                    palette.badge_protected_bg,
                    palette.badge_protected_border,
                ),
            ] {
                assert_contrast(fg, bg, 4.5, &format!("{label} {name} fg/bg"));
                assert_ne!(border, bg, "{label} {name} border");
            }
        }
    }

    #[test]
    fn source_and_boot_pills_meet_contrast() {
        let all_sources = [
            AppSource::Registry,
            AppSource::Msi,
            AppSource::AppX,
            AppSource::Winget,
            AppSource::Scoop,
            AppSource::Chocolatey,
            AppSource::Steam,
            AppSource::Epic,
            AppSource::Gog,
            AppSource::Ea,
            AppSource::Ubisoft,
            AppSource::Orphaned,
            AppSource::WindowsFeature,
            AppSource::WindowsUpdate,
        ];
        for (dark, palette) in [(false, &LIGHT), (true, &DARK)] {
            let label = if dark { "dark" } else { "light" };
            for source in all_sources {
                let pill = palette.source_pill(source);
                assert_contrast(
                    pill.text,
                    pill.fill,
                    4.5,
                    &format!("{label} {source:?} Source pill text/fill"),
                );
            }
            // The palette also reserves a Portable triplet even though the
            // current AppSource enum has no Portable provider yet.
            assert_contrast(
                palette.source_portable.text,
                palette.source_portable.fill,
                4.5,
                &format!("{label} Portable Source pill text/fill"),
            );
            assert_eq!(
                palette.source_pill(AppSource::Orphaned),
                PillColors {
                    fill: palette.badge_orphan_bg,
                    border: palette.badge_orphan_border,
                    text: palette.badge_orphan_fg,
                },
                "{label}: Orphaned keeps the long-standing danger pill triplet"
            );
            for (name, pill) in [
                ("Boot enabled", palette.boot_enabled),
                ("Boot disabled", palette.boot_disabled),
                ("Boot none", palette.boot_none),
            ] {
                assert_contrast(
                    pill.text,
                    pill.fill,
                    4.5,
                    &format!("{label} {name} pill text/fill"),
                );
                assert_ne!(pill.border, pill.fill, "{label} {name} pill border");
            }
        }
        assert_eq!(
            LIGHT.boot_enabled,
            PillColors {
                fill: Color32::from_rgb(226, 239, 252),
                border: Color32::from_rgb(91, 155, 213),
                text: Color32::from_rgb(15, 76, 129),
            }
        );
        assert_eq!(
            LIGHT.boot_disabled,
            PillColors {
                fill: Color32::from_rgb(241, 243, 247),
                border: Color32::from_rgb(170, 180, 194),
                text: Color32::from_rgb(74, 85, 104),
            }
        );
        assert_eq!(
            DARK.boot_enabled,
            PillColors {
                fill: Color32::from_rgb(18, 49, 82),
                border: Color32::from_rgb(52, 120, 180),
                text: Color32::from_rgb(147, 197, 253),
            }
        );
        assert_eq!(
            DARK.boot_disabled,
            PillColors {
                fill: Color32::from_rgb(36, 44, 57),
                border: Color32::from_rgb(86, 98, 116),
                text: Color32::from_rgb(160, 174, 192),
            }
        );
        assert_eq!(
            LIGHT.boot_none,
            PillColors {
                fill: Color32::from_rgb(246, 248, 250),
                border: Color32::from_rgb(203, 212, 225),
                text: Color32::from_rgb(91, 101, 116),
            }
        );
        assert_eq!(
            DARK.boot_none,
            PillColors {
                fill: Color32::from_rgb(35, 42, 52),
                border: Color32::from_rgb(71, 85, 105),
                text: Color32::from_rgb(148, 163, 184),
            }
        );
    }

    #[test]
    fn active_filter_chip_tokens_meet_wcag_aa_in_both_themes() {
        for (dark, palette) in [(false, &LIGHT), (true, &DARK)] {
            let label = if dark { "dark" } else { "light" };
            assert_contrast(
                palette.accent_text,
                palette.accent_soft,
                4.5,
                &format!("{label} active filter chip text/fill"),
            );
            assert_ne!(
                palette.accent_border, palette.accent_soft,
                "{label} active filter chip border"
            );
            assert_ne!(
                palette.accent_text, palette.text_muted,
                "{label} active filter chip text must stand out"
            );
        }
    }

    #[test]
    fn windows_component_source_pills_meet_wcag_aa_in_both_themes() {
        for (dark, palette) in [(false, &LIGHT), (true, &DARK)] {
            let label = if dark { "dark" } else { "light" };
            for (name, source) in [
                ("WindowsFeature", AppSource::WindowsFeature),
                ("WindowsUpdate", AppSource::WindowsUpdate),
            ] {
                let pill = palette.source_pill(source);
                assert_contrast(
                    pill.text,
                    pill.fill,
                    4.5,
                    &format!("{label} {name} Source pill text/fill"),
                );
                assert_ne!(pill.border, pill.fill, "{label} {name} border");
                assert_eq!(
                    palette.source_pill(source),
                    if source == AppSource::WindowsFeature {
                        palette.source_windows_feature
                    } else {
                        palette.source_windows_update
                    }
                );
            }
        }
    }

    #[test]
    fn startup_source_and_scope_pills_meet_wcag_aa_in_both_themes() {
        let sources = [
            StartupSource::Run,
            StartupSource::RunOnce,
            StartupSource::StartupFolder,
            StartupSource::ScheduledTask,
        ];
        let scopes = [StartupScope::User, StartupScope::Machine];
        for (dark, palette) in [(false, &LIGHT), (true, &DARK)] {
            let label = if dark { "dark" } else { "light" };
            for source in sources {
                let pill = palette.startup_source_pill(source);
                assert_contrast(
                    pill.text,
                    pill.fill,
                    4.5,
                    &format!("{label} {source:?} Startup Source pill text/fill"),
                );
                assert_ne!(pill.border, pill.fill, "{label} {source:?} border");
            }
            for scope in scopes {
                let pill = palette.startup_scope_pill(scope);
                assert_contrast(
                    pill.text,
                    pill.fill,
                    4.5,
                    &format!("{label} {scope:?} Startup Scope pill text/fill"),
                );
                assert_ne!(pill.border, pill.fill, "{label} {scope:?} border");
            }
            assert_contrast(
                dimmed_accent_text(palette),
                palette.surface,
                4.5,
                &format!("{label} dimmed disabled App link"),
            );
            assert_ne!(
                dimmed_accent_text(palette),
                palette.accent_text,
                "{label}: disabled App link must stay a dimmed accent, not identical"
            );
        }
    }

    #[test]
    fn drive_pill_meets_wcag_aa_in_both_themes() {
        for (dark, palette) in [(false, &LIGHT), (true, &DARK)] {
            let label = if dark { "dark" } else { "light" };
            assert_contrast(
                palette.drive_pill.text,
                palette.drive_pill.fill,
                4.5,
                &format!("{label} Drive pill text/fill"),
            );
            assert_ne!(
                palette.drive_pill.border, palette.drive_pill.fill,
                "{label} Drive pill border"
            );
        }
    }
}

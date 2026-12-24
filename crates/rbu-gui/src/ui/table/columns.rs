//! Column set for one table width, its drop order, and the weighted widths that
//! grow with the window, plus the checkbox centering shared by header and rows.

use egui::Ui;

use crate::state::table_prefs::ColumnVisibility;

pub(super) const HEADER_HEIGHT: f32 = 32.0;
pub(super) const ROW_HEIGHT: f32 = 34.0;
/// Wide enough to center the 16px checkbox with even space between it and
/// the card's left border.
pub(super) const CHECKBOX_WIDTH: f32 = 42.0;
pub(super) const ICON_WIDTH: f32 = 26.0;
pub(super) const NAME_MIN: f32 = 160.0;
pub(super) const PUBLISHER_MIN: f32 = 104.0;
pub(super) const PUBLISHER_MAX: f32 = 360.0;
pub(super) const VERSION_MIN: f32 = 104.0;
pub(super) const VERSION_MAX: f32 = 176.0;
pub(super) const SIZE_MIN: f32 = 84.0;
pub(super) const SIZE_INITIAL: f32 = 90.0;
pub(super) const SIZE_MAX: f32 = 160.0;
/// Right-hand gutter between the right-aligned Size and the Install date cell.
/// Shared with the history table so both size columns line up.
pub(crate) const SIZE_GUTTER: f32 = 18.0;
pub(super) const INSTALL_DATE_MIN: f32 = 84.0;
pub(super) const INSTALL_DATE_INITIAL: f32 = 88.0;
pub(super) const INSTALL_DATE_MAX: f32 = 160.0;
/// Wide enough for `Windows feature` plus pill padding and cell air.
pub(super) const SOURCE_MIN: f32 = 120.0;
pub(super) const SOURCE_INITIAL: f32 = 128.0;
pub(super) const SOURCE_MAX: f32 = 220.0;
pub(super) const CERTIFICATE_MIN: f32 = 82.0;
pub(super) const CERTIFICATE_INITIAL: f32 = 86.0;
pub(super) const CERTIFICATE_MAX: f32 = 160.0;
pub(super) const QUIET_MIN: f32 = 80.0;
pub(super) const QUIET_INITIAL: f32 = 84.0;
pub(super) const QUIET_MAX: f32 = 160.0;
/// Compact Boot pill: `On` / `On (12)` / `Off` / `None` all share one origin.
pub(super) const BOOT_MIN: f32 = 68.0;
pub(super) const BOOT_INITIAL: f32 = 72.0;
pub(super) const BOOT_MAX: f32 = 120.0;
/// Extra breathing room required while the docked Inspector is open, so the
/// lowest-priority columns auto-hide a little earlier on narrow windows.
pub(super) const INSPECTOR_COMPACT_RESERVE: f32 = 96.0;
/// Matches `ui.spacing().item_spacing.x` from `theme::apply`.
pub(super) const COLUMN_GAP: f32 = 8.0;
/// Minimum width of every optional column plus the mandatory four, gaps included.
/// No weighted slack is handed out until a table is wider than this.
pub(super) const MIN_ALL: f32 = CHECKBOX_WIDTH
    + ICON_WIDTH
    + NAME_MIN
    + PUBLISHER_MIN
    + VERSION_MIN
    + SIZE_MIN
    + INSTALL_DATE_MIN
    + SOURCE_MIN
    + CERTIFICATE_MIN
    + QUIET_MIN
    + BOOT_MIN
    + COLUMN_GAP * 10.0;

/// Optional columns for one table width. Narrowing a width only ever clears
/// flags, so the sets stay strictly nested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TableColumns {
    pub(super) publisher: bool,
    pub(super) version: bool,
    pub(super) install_date: bool,
    pub(super) source: bool,
    pub(super) certificate: bool,
    pub(super) quiet: bool,
    pub(super) boot: bool,
}

impl TableColumns {
    #[cfg(test)]
    pub(super) fn all() -> Self {
        Self {
            publisher: true,
            version: true,
            install_date: true,
            source: true,
            certificate: true,
            quiet: true,
            boot: true,
        }
    }

    pub(super) fn min_width(self) -> f32 {
        let mut sum = CHECKBOX_WIDTH + ICON_WIDTH + NAME_MIN + SIZE_MIN;
        let mut count = 4;
        for (visible, width) in [
            (self.publisher, PUBLISHER_MIN),
            (self.version, VERSION_MIN),
            (self.install_date, INSTALL_DATE_MIN),
            (self.source, SOURCE_MIN),
            (self.certificate, CERTIFICATE_MIN),
            (self.quiet, QUIET_MIN),
            (self.boot, BOOT_MIN),
        ] {
            if visible {
                sum += width;
                count += 1;
            }
        }
        sum + COLUMN_GAP * (count - 1) as f32
    }

    #[cfg(test)]
    pub(super) fn contains(self, other: Self) -> bool {
        self.mask() & other.mask() == other.mask()
    }

    pub(super) fn mask(self) -> u32 {
        1 | 1 << 1
            | u32::from(self.publisher) << 2
            | u32::from(self.version) << 3
            | u32::from(self.install_date) << 4
            | u32::from(self.source) << 5
            | u32::from(self.certificate) << 6
            | u32::from(self.quiet) << 7
            | u32::from(self.boot) << 8
    }
}

/// Drop order is fixed: Version -> Quiet -> Source -> Install date -> Publisher
/// -> Certificate -> Boot. Name, Size, checkbox and icon never drop. Widths
/// include inter-column gaps.
pub(super) fn visible_columns(
    table_width: f32,
    user: ColumnVisibility,
    inspector_open: bool,
) -> TableColumns {
    let mut columns = TableColumns {
        publisher: user.publisher,
        version: user.version,
        install_date: user.install_date,
        source: user.source,
        certificate: user.certificate,
        quiet: user.quiet,
        boot: user.boot,
    };
    let budget = if inspector_open {
        table_width - INSPECTOR_COMPACT_RESERVE
    } else {
        table_width
    };
    if budget >= columns.min_width() {
        return columns;
    }
    for next in [
        |c: &mut TableColumns| c.version = false,
        |c: &mut TableColumns| c.quiet = false,
        |c: &mut TableColumns| c.source = false,
        |c: &mut TableColumns| c.install_date = false,
        |c: &mut TableColumns| c.publisher = false,
        |c: &mut TableColumns| c.certificate = false,
        |c: &mut TableColumns| c.boot = false,
    ] {
        next(&mut columns);
        if budget >= columns.min_width() {
            break;
        }
    }
    columns
}

/// Weighted slack for the columns that grow with the window. Name stays the
/// remainder; these three absorb the rest in fixed proportions.
#[derive(Clone, Copy, Debug)]
pub(super) struct ColumnWidths {
    pub(super) publisher: f32,
    pub(super) version: f32,
    pub(super) size: f32,
    pub(super) install_date: f32,
    pub(super) source: f32,
    pub(super) certificate: f32,
    pub(super) quiet: f32,
    pub(super) boot: f32,
}

pub(super) fn column_widths(table_width: f32) -> ColumnWidths {
    let slack = (table_width - MIN_ALL).max(0.0);
    ColumnWidths {
        publisher: (PUBLISHER_MIN + slack * 0.30).min(PUBLISHER_MAX),
        version: (VERSION_MIN + slack * 0.10).min(VERSION_MAX),
        size: (SIZE_MIN + slack * 0.03).min(SIZE_INITIAL),
        install_date: (INSTALL_DATE_MIN + slack * 0.02).min(INSTALL_DATE_INITIAL),
        source: (SOURCE_INITIAL + slack * 0.06).min(SOURCE_MAX),
        certificate: (CERTIFICATE_MIN + slack * 0.02).min(CERTIFICATE_INITIAL),
        quiet: (QUIET_MIN + slack * 0.02).min(QUIET_INITIAL),
        boot: (BOOT_MIN + slack * 0.04).min(BOOT_INITIAL),
    }
}

/// Centers the 16px checkbox inside its column so it never hugs the card edge.
pub(super) fn pad_checkbox(ui: &mut Ui) {
    ui.add_space(((ui.available_width() - 16.0) * 0.5).max(0.0));
}

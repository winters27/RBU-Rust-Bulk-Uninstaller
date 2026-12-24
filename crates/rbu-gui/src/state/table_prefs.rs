//! Persisted Phase 2 view preferences: grouping mode, per-column visibility,
//! and the transient Treemap <-> Table hover-sync hand-off.

use serde::{Deserialize, Serialize};

/// Collapsible grouping applied to the Applications table.
#[derive(Debug, Clone, Copy, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupBy {
    #[default]
    None,
    Recent,
    Source,
    Publisher,
    Certificate,
    InstallDate,
    Size,
}

impl GroupBy {
    pub const ALL: [Self; 7] = [
        Self::None,
        Self::Recent,
        Self::Source,
        Self::Publisher,
        Self::Certificate,
        Self::InstallDate,
        Self::Size,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Recent => "New programs",
            Self::Source => "Source",
            Self::Publisher => "Publisher",
            Self::Certificate => "Certificate",
            Self::InstallDate => "Install date",
            Self::Size => "Size",
        }
    }
}

/// User-chosen visibility for every optional Applications table column.
/// Mandatory columns (checkbox, icon, Name, Size) are always shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnVisibility {
    pub publisher: bool,
    pub version: bool,
    pub install_date: bool,
    pub source: bool,
    pub certificate: bool,
    pub quiet: bool,
    pub boot: bool,
}

impl Default for ColumnVisibility {
    fn default() -> Self {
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
}

/// One-frame hand-off between the Treemap and the Applications table.
///
/// The bottom panel paints the Treemap before the central table each frame, so
/// the Treemap reads `table` (written by the previous frame) and writes
/// `treemap`, which the table reads later in the same frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HoverSync {
    pub table: Option<String>,
    pub treemap: Option<String>,
}

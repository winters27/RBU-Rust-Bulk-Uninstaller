//! Pure grouping and flattening for the Applications table.
//!
//! The table renders a flat list of group headers and app rows in the order
//! produced here, so grouping can be unit-tested without an egui context.

use std::collections::{BTreeMap, BTreeSet};

use rbu_core::{AppEntry, CertificateStatus};

use crate::state::filters::SOURCE_FILTERS;
use crate::state::sort::source_label;
use crate::state::table_prefs::GroupBy;

/// Size bucket thresholds use binary units (MiB / GiB).
const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupHeader {
    pub key: String,
    pub label: String,
    pub count: usize,
    pub total_bytes: Option<u64>,
    pub collapsed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlatRow {
    Group(GroupHeader),
    App(usize),
}

/// Cache for [`flatten`] keyed on the model revision, grouping mode and the
/// collapsed-group set. The table runs every frame; an unchanged revision must
/// reuse the already-flattened rows instead of allocating headers and a new Vec.
#[derive(Default)]
pub struct FlatRowsCache {
    revision: u64,
    today: Option<time::Date>,
    group_by: GroupBy,
    collapsed: BTreeSet<String>,
    rows: Vec<FlatRow>,
    valid: bool,
}

impl FlatRowsCache {
    pub fn refresh(
        &mut self,
        revision: u64,
        apps: &[AppEntry],
        filtered_indices: &[usize],
        group_by: GroupBy,
        collapsed: &BTreeSet<String>,
    ) {
        let today = reference_date(group_by);
        if self.valid
            && self.today == today
            && self.revision == revision
            && self.group_by == group_by
            && self.collapsed == *collapsed
        {
            return;
        }
        self.rows = flatten_at(apps, filtered_indices, group_by, collapsed, today);
        self.today = today;
        self.revision = revision;
        self.group_by = group_by;
        self.collapsed.clone_from(collapsed);
        self.valid = true;
    }

    pub fn rows(&self) -> &[FlatRow] {
        &self.rows
    }
}

struct GroupIdentity {
    key: String,
    label: String,
    /// Primary sort rank: fixed-order modes use their table order; publisher
    /// puts known names before the unknown bucket; dates put known months
    /// before the unknown bucket.
    rank: u32,
}

fn publisher_text(app: &AppEntry) -> Option<&str> {
    app.publisher
        .as_deref()
        .map(str::trim)
        .filter(|publisher| !publisher.is_empty())
}

fn certificate_identity(status: CertificateStatus) -> (&'static str, &'static str, u32) {
    match status {
        CertificateStatus::Valid => ("valid", "Valid", 0),
        CertificateStatus::Unsigned => ("unsigned", "Unsigned", 1),
        CertificateStatus::Invalid => ("invalid", "Invalid", 2),
        CertificateStatus::Unchecked => ("unchecked", "Unchecked", 3),
    }
}

fn size_identity(bytes: Option<u64>) -> (&'static str, &'static str, u32) {
    match bytes {
        Some(bytes) if bytes >= GIB => ("gte_1gb", "≥1 GB", 0),
        Some(bytes) if bytes >= 100 * MIB => ("100mb_1gb", "100 MB–1 GB", 1),
        Some(bytes) if bytes >= 10 * MIB => ("10mb_100mb", "10–100 MB", 2),
        Some(_) => ("lt_10mb", "<10 MB", 3),
        None => ("unknown", "Unknown size", 4),
    }
}

fn reference_date(mode: GroupBy) -> Option<time::Date> {
    (mode == GroupBy::Recent).then(|| {
        time::OffsetDateTime::now_local()
            .unwrap_or_else(|_| time::OffsetDateTime::now_utc())
            .date()
    })
}

fn group_identity(group_by: GroupBy, app: &AppEntry, today: Option<time::Date>) -> GroupIdentity {
    match group_by {
        GroupBy::None => GroupIdentity {
            key: String::new(),
            label: String::new(),
            rank: 0,
        },
        GroupBy::Recent => {
            let recent = today
                .zip(app.install_date)
                .is_some_and(|(now, date)| (0..=7).contains(&(now - date).whole_days()));
            if recent && app.source == rbu_core::AppSource::AppX {
                GroupIdentity {
                    key: "recent:store".into(),
                    label: "New or updated Store apps".into(),
                    rank: 1,
                }
            } else if recent {
                GroupIdentity {
                    key: "recent:new".into(),
                    label: "New programs".into(),
                    rank: 0,
                }
            } else {
                GroupIdentity {
                    key: "recent:other".into(),
                    label: "Other programs".into(),
                    rank: 2,
                }
            }
        }
        GroupBy::Source => {
            let (rank, label) = SOURCE_FILTERS
                .iter()
                .position(|(source, _)| *source == app.source)
                .map(|index| (index as u32, SOURCE_FILTERS[index].1))
                .unwrap_or((SOURCE_FILTERS.len() as u32, source_label(app.source)));
            GroupIdentity {
                key: format!("source:{}", label.to_lowercase()),
                label: label.to_owned(),
                rank,
            }
        }
        GroupBy::Publisher => {
            let Some(publisher) = publisher_text(app) else {
                return GroupIdentity {
                    key: "publisher:unknown publisher".to_owned(),
                    label: "Unknown publisher".to_owned(),
                    rank: 1,
                };
            };
            GroupIdentity {
                key: format!("publisher:{}", publisher.to_lowercase()),
                label: publisher.to_owned(),
                rank: 0,
            }
        }
        GroupBy::Certificate => {
            let (slug, label, rank) = certificate_identity(app.certificate_status);
            GroupIdentity {
                key: format!("certificate:{slug}"),
                label: label.to_owned(),
                rank,
            }
        }
        GroupBy::InstallDate => match app.install_date {
            Some(date) => {
                let label = format!("{:04}-{:02}", date.year(), u8::from(date.month()));
                GroupIdentity {
                    key: format!("install_date:{label}"),
                    label,
                    rank: 0,
                }
            }
            None => GroupIdentity {
                key: "install_date:unknown".to_owned(),
                label: "Unknown install date".to_owned(),
                rank: 1,
            },
        },
        GroupBy::Size => {
            let (slug, label, rank) = size_identity(app.footprint_bytes());
            GroupIdentity {
                key: format!("size:{slug}"),
                label: label.to_owned(),
                rank,
            }
        }
    }
}

/// Stable group key for one app under `group_by`, e.g. `source:registry`.
pub fn group_key(group_by: GroupBy, app: &AppEntry) -> String {
    group_identity(group_by, app, reference_date(group_by)).key
}

struct Accum {
    label: String,
    rank: u32,
    indices: Vec<usize>,
    total_bytes: Option<u64>,
}

/// Flatten the visible apps into group headers and app rows.
///
/// Within each group the relative order of `filtered_indices` is preserved.
/// Collapsed groups keep their header and omit their app rows. Unknown
/// collapsed keys are ignored.
pub fn flatten(
    apps: &[AppEntry],
    filtered_indices: &[usize],
    group_by: GroupBy,
    collapsed: &BTreeSet<String>,
) -> Vec<FlatRow> {
    flatten_at(
        apps,
        filtered_indices,
        group_by,
        collapsed,
        reference_date(group_by),
    )
}

fn flatten_at(
    apps: &[AppEntry],
    filtered_indices: &[usize],
    group_by: GroupBy,
    collapsed: &BTreeSet<String>,
    today: Option<time::Date>,
) -> Vec<FlatRow> {
    if group_by == GroupBy::None {
        return filtered_indices.iter().copied().map(FlatRow::App).collect();
    }

    let mut accum: BTreeMap<String, Accum> = BTreeMap::new();
    for &index in filtered_indices {
        let Some(app) = apps.get(index) else {
            continue;
        };
        let identity = group_identity(group_by, app, today);
        let group = accum.entry(identity.key).or_insert_with(|| Accum {
            label: identity.label,
            rank: identity.rank,
            indices: Vec::new(),
            total_bytes: None,
        });
        group.indices.push(index);
        if let Some(bytes) = app.footprint_bytes() {
            group.total_bytes = Some(group.total_bytes.unwrap_or(0).saturating_add(bytes));
        }
    }

    let mut groups: Vec<(String, Accum)> = accum.into_iter().collect();
    match group_by {
        GroupBy::None => {}
        GroupBy::Recent | GroupBy::Source | GroupBy::Certificate | GroupBy::Size => {
            // Ranks are unique per group for these modes; key breaks ties for
            // defensive fallbacks (e.g. two future sources sharing a rank).
            groups.sort_by(|a, b| a.1.rank.cmp(&b.1.rank).then_with(|| a.0.cmp(&b.0)));
        }
        GroupBy::Publisher => {
            groups.sort_by(|a, b| {
                a.1.rank.cmp(&b.1.rank).then_with(|| {
                    rbu_core::util::cmp_ignore_case(&a.1.label, &b.1.label)
                        .then_with(|| a.0.cmp(&b.0))
                })
            });
        }
        GroupBy::InstallDate => {
            // Known months first, newest first; unknown last.
            groups.sort_by(|a, b| {
                a.1.rank
                    .cmp(&b.1.rank)
                    .then_with(|| b.1.label.cmp(&a.1.label))
                    .then_with(|| a.0.cmp(&b.0))
            });
        }
    }

    let mut rows = Vec::with_capacity(filtered_indices.len() + groups.len());
    for (key, group) in groups {
        let is_collapsed = collapsed.contains(&key);
        let count = group.indices.len();
        rows.push(FlatRow::Group(GroupHeader {
            key,
            label: group.label,
            count,
            total_bytes: group.total_bytes,
            collapsed: is_collapsed,
        }));
        if !is_collapsed {
            rows.extend(group.indices.into_iter().map(FlatRow::App));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbu_core::AppSource;
    use time::Date;

    fn date(year: i32, month: u8) -> Date {
        Date::from_calendar_date(year, time::Month::try_from(month).unwrap(), 1).unwrap()
    }

    fn app(name: &str, source: AppSource) -> AppEntry {
        AppEntry::new(name, name, source)
    }

    fn groups(rows: &[FlatRow]) -> Vec<(&str, &str, usize, Option<u64>, bool)> {
        rows.iter()
            .filter_map(|row| match row {
                FlatRow::Group(header) => Some((
                    header.key.as_str(),
                    header.label.as_str(),
                    header.count,
                    header.total_bytes,
                    header.collapsed,
                )),
                FlatRow::App(_) => None,
            })
            .collect()
    }

    fn app_rows(rows: &[FlatRow]) -> Vec<usize> {
        rows.iter()
            .filter_map(|row| match row {
                FlatRow::App(index) => Some(*index),
                FlatRow::Group(_) => None,
            })
            .collect()
    }

    #[test]
    fn none_mode_keeps_the_filtered_order_and_emits_no_headers() {
        let apps = vec![
            app("Alpha", AppSource::Registry),
            app("Beta", AppSource::Msi),
            app("Gamma", AppSource::Steam),
        ];
        let rows = flatten(&apps, &[2, 0], GroupBy::None, &BTreeSet::new());
        assert_eq!(rows, vec![FlatRow::App(2), FlatRow::App(0)]);
        assert!(groups(&rows).is_empty());
    }

    #[test]
    fn source_groups_follow_source_filter_order_and_sum_known_sizes() {
        let mut steam = app("Steam Game", AppSource::Steam);
        steam.estimated_size_bytes = Some(500);
        let mut registry = app("Registry App", AppSource::Registry);
        registry.estimated_size_bytes = Some(100);
        let mut registry_unknown = app("Registry Unknown", AppSource::Registry);
        registry_unknown.estimated_size_bytes = None;
        let msi = app("Msi App", AppSource::Msi);

        let apps = vec![steam, registry, registry_unknown, msi];
        // Sorted order: registry(1) after steam(0)? Pass deliberate order.
        let rows = flatten(&apps, &[0, 2, 3, 1], GroupBy::Source, &BTreeSet::new());
        assert_eq!(
            groups(&rows),
            vec![
                ("source:registry", "Registry", 2, Some(100), false),
                ("source:msi", "MSI", 1, None, false),
                ("source:steam", "Steam", 1, Some(500), false),
            ]
        );
        // Inside Registry the relative input order (2 then 1) is preserved.
        assert_eq!(app_rows(&rows), vec![2, 1, 3, 0]);
        assert_eq!(app_rows(&rows)[2], 3);
        assert_eq!(group_key(GroupBy::Source, &apps[0]), "source:steam");
    }

    #[test]
    fn publisher_groups_are_case_insensitive_alpha_with_unknown_last() {
        let mut adobe_upper = app("Photoshop", AppSource::Registry);
        adobe_upper.publisher = Some("Adobe".to_owned());
        let mut adobe_lower = app("Illustrator", AppSource::Registry);
        adobe_lower.publisher = Some(" adobe ".to_owned());
        let mut zeta = app("Zeta", AppSource::Registry);
        zeta.publisher = Some("Zeta Corp".to_owned());
        let missing = app("Mystery", AppSource::Registry);
        let mut blank = app("Blank Publisher", AppSource::Registry);
        blank.publisher = Some("   ".to_owned());

        let apps = vec![missing, zeta, adobe_upper, blank, adobe_lower];
        let rows = flatten(
            &apps,
            &[0, 1, 2, 3, 4],
            GroupBy::Publisher,
            &BTreeSet::new(),
        );
        assert_eq!(
            groups(&rows),
            vec![
                ("publisher:adobe", "Adobe", 2, None, false),
                ("publisher:zeta corp", "Zeta Corp", 1, None, false),
                (
                    "publisher:unknown publisher",
                    "Unknown publisher",
                    2,
                    None,
                    false
                ),
            ]
        );
        assert_eq!(app_rows(&rows), vec![2, 4, 1, 0, 3]);
    }

    #[test]
    fn certificate_groups_use_valid_unsigned_invalid_unchecked_order() {
        let mut valid = app("Valid", AppSource::Registry);
        valid.certificate_status = CertificateStatus::Valid;
        let mut unsigned = app("Unsigned", AppSource::Registry);
        unsigned.certificate_status = CertificateStatus::Unsigned;
        let mut invalid = app("Invalid", AppSource::Registry);
        invalid.certificate_status = CertificateStatus::Invalid;
        let unchecked = app("Unchecked", AppSource::Registry);

        let apps = vec![unchecked, invalid, unsigned, valid];
        let rows = flatten(&apps, &[0, 1, 2, 3], GroupBy::Certificate, &BTreeSet::new());
        assert_eq!(
            groups(&rows)
                .iter()
                .map(|(key, label, ..)| (*key, *label))
                .collect::<Vec<_>>(),
            vec![
                ("certificate:valid", "Valid"),
                ("certificate:unsigned", "Unsigned"),
                ("certificate:invalid", "Invalid"),
                ("certificate:unchecked", "Unchecked"),
            ]
        );
        assert_eq!(app_rows(&rows), vec![3, 2, 1, 0]);
    }

    #[test]
    fn install_date_groups_are_newest_month_first_with_unknown_last() {
        let mut old = app("Old", AppSource::Registry);
        old.install_date = Some(date(2024, 1));
        let mut newer = app("Newer", AppSource::Registry);
        newer.install_date = Some(date(2026, 12));
        let mut same_month = app("Same Month", AppSource::Registry);
        same_month.install_date = Some(date(2026, 12));
        let unknown = app("Unknown", AppSource::Registry);

        let apps = vec![unknown, old, same_month, newer];
        let rows = flatten(&apps, &[0, 1, 2, 3], GroupBy::InstallDate, &BTreeSet::new());
        assert_eq!(
            groups(&rows)
                .iter()
                .map(|(key, label, count, ..)| (*key, *label, *count))
                .collect::<Vec<_>>(),
            vec![
                ("install_date:2026-12", "2026-12", 2),
                ("install_date:2024-01", "2024-01", 1),
                ("install_date:unknown", "Unknown install date", 1),
            ]
        );
        assert_eq!(app_rows(&rows), vec![2, 3, 1, 0]);
    }

    #[test]
    fn size_groups_use_binary_thresholds_and_unknown_last() {
        let mut below = app("Below 10 MiB", AppSource::Registry);
        below.estimated_size_bytes = Some(10 * MIB - 1);
        let mut at_ten = app("At 10 MiB", AppSource::Registry);
        at_ten.estimated_size_bytes = Some(10 * MIB);
        let mut at_hundred = app("At 100 MiB", AppSource::Registry);
        at_hundred.estimated_size_bytes = Some(100 * MIB);
        let mut at_gig = app("At 1 GiB", AppSource::Registry);
        at_gig.estimated_size_bytes = Some(GIB);
        let unknown = app("Unknown size", AppSource::Registry);

        let apps = vec![unknown, below, at_ten, at_hundred, at_gig];
        let rows = flatten(&apps, &[0, 1, 2, 3, 4], GroupBy::Size, &BTreeSet::new());
        assert_eq!(
            groups(&rows)
                .iter()
                .map(|(key, label, ..)| (*key, *label))
                .collect::<Vec<_>>(),
            vec![
                ("size:gte_1gb", "≥1 GB"),
                ("size:100mb_1gb", "100 MB–1 GB"),
                ("size:10mb_100mb", "10–100 MB"),
                ("size:lt_10mb", "<10 MB"),
                ("size:unknown", "Unknown size"),
            ]
        );
        assert_eq!(app_rows(&rows), vec![4, 3, 2, 1, 0]);
        assert_eq!(group_key(GroupBy::Size, &apps[2]), "size:10mb_100mb");
    }

    #[test]
    fn collapsed_groups_keep_headers_and_omit_apps_while_unknown_keys_are_ignored() {
        let mut alpha = app("Alpha", AppSource::Registry);
        alpha.estimated_size_bytes = Some(2_000);
        let mut beta = app("Beta", AppSource::Registry);
        beta.estimated_size_bytes = Some(3_000);
        let gamma = app("Gamma", AppSource::Msi);
        let apps = vec![alpha, beta, gamma];
        let collapsed = BTreeSet::from(["source:registry".to_owned(), "size:unknown".to_owned()]);
        let rows = flatten(&apps, &[0, 1, 2], GroupBy::Source, &collapsed);
        assert_eq!(
            groups(&rows),
            vec![
                ("source:registry", "Registry", 2, Some(5_000), true),
                ("source:msi", "MSI", 1, None, false),
            ]
        );
        assert_eq!(app_rows(&rows), vec![2]);
    }

    #[test]
    fn empty_input_produces_no_rows_and_missing_sizes_stay_none() {
        let apps = vec![app("Alpha", AppSource::Registry)];
        assert!(flatten(&apps, &[], GroupBy::Source, &BTreeSet::new()).is_empty());
        let rows = flatten(&apps, &[0], GroupBy::Size, &BTreeSet::new());
        assert_eq!(
            groups(&rows),
            vec![("size:unknown", "Unknown size", 1, None, false)]
        );
    }

    #[test]
    fn recent_groups_preserve_sort_filter_and_local_day_boundaries() {
        let today = date(2026, 1);
        let apps: Vec<_> = [Some(8), Some(7), None, Some(0), Some(-1), Some(2)]
            .into_iter()
            .enumerate()
            .map(|(index, age)| {
                let mut entry = app(&index.to_string(), AppSource::Registry);
                entry.install_date = age.map(|days| today - time::Duration::days(days));
                entry
            })
            .collect();
        let filtered = [2, 3, 4, 1, 0];
        let rows = flatten_at(
            &apps,
            &filtered,
            GroupBy::Recent,
            &BTreeSet::new(),
            Some(today),
        );
        assert_eq!(
            groups(&rows),
            vec![
                ("recent:new", "New programs", 2, None, false),
                ("recent:other", "Other programs", 3, None, false),
            ]
        );
        assert_eq!(app_rows(&rows), vec![3, 1, 2, 4, 0]);
        let collapsed = BTreeSet::from(["recent:other".to_owned()]);
        let rows = flatten_at(&apps, &filtered, GroupBy::Recent, &collapsed, Some(today));
        assert_eq!(app_rows(&rows), vec![3, 1]);
    }

    #[test]
    fn recent_store_apps_have_independent_counts_order_and_collapse() {
        let today = date(2026, 1);
        let apps: Vec<_> = [
            (AppSource::AppX, Some(7), 14),
            (AppSource::Registry, Some(7), 20),
            (AppSource::AppX, Some(8), 1),
            (AppSource::AppX, None, 2),
            (AppSource::AppX, Some(0), 6),
            (AppSource::Msi, Some(1), 50),
            (AppSource::AppX, Some(-1), 3),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (source, age, bytes))| {
            let mut entry = app(&i.to_string(), source);
            entry.install_date = age.map(|n| today - time::Duration::days(n));
            entry.install_date_estimated = entry.install_date.is_some();
            entry.estimated_size_bytes = Some(bytes);
            entry
        })
        .collect();
        let rows = |indices: &[usize], collapsed: &[&str]| {
            flatten_at(
                &apps,
                indices,
                GroupBy::Recent,
                &collapsed.iter().map(|key| key.to_string()).collect(),
                Some(today),
            )
        };
        let all = [4, 5, 3, 0, 6, 1, 2];
        let expanded = rows(&all, &[]);
        assert_eq!(
            groups(&expanded),
            vec![
                ("recent:new", "New programs", 2, Some(70), false),
                (
                    "recent:store",
                    "New or updated Store apps",
                    2,
                    Some(20),
                    false
                ),
                ("recent:other", "Other programs", 3, Some(6), false),
            ]
        );
        assert_eq!(app_rows(&expanded), vec![5, 1, 4, 0, 3, 6, 2]);
        assert_eq!(
            app_rows(&rows(&all, &["recent:store"])),
            vec![5, 1, 3, 6, 2]
        );
        assert_eq!(
            app_rows(&rows(&all, &["recent:new", "recent:other"])),
            vec![4, 0]
        );
        assert_eq!(
            groups(&rows(&[0], &[])),
            vec![(
                "recent:store",
                "New or updated Store apps",
                1,
                Some(14),
                false
            )]
        );
        assert_eq!(groups(&rows(&[1, 2], &[])).len(), 2);
    }

    #[test]
    fn flat_rows_cache_reuses_rows_until_revision_grouping_or_collapse_changes() {
        let apps = vec![
            app("Alpha", AppSource::Registry),
            app("Beta", AppSource::Msi),
        ];
        let filtered = [0, 1];
        let empty = BTreeSet::new();
        let mut cache = FlatRowsCache::default();
        cache.refresh(7, &apps, &filtered, GroupBy::Source, &empty);
        let initial_ptr = cache.rows().as_ptr();
        assert_eq!(cache.rows().len(), 4);

        // Same revision/grouping/collapsed set: the frame must not reallocate.
        cache.refresh(7, &apps, &filtered, GroupBy::Source, &empty);
        assert_eq!(cache.rows().as_ptr(), initial_ptr);

        cache.refresh(8, &apps, &filtered, GroupBy::Source, &empty);
        let new_revision_ptr = cache.rows().as_ptr();
        assert_ne!(new_revision_ptr, initial_ptr);

        let collapsed = BTreeSet::from(["source:registry".to_owned()]);
        cache.refresh(8, &apps, &filtered, GroupBy::Source, &collapsed);
        let collapsed_ptr = cache.rows().as_ptr();
        assert_ne!(collapsed_ptr, new_revision_ptr);
        assert_eq!(cache.rows().len(), 3);

        cache.refresh(8, &apps, &filtered, GroupBy::None, &collapsed);
        assert_ne!(cache.rows().as_ptr(), collapsed_ptr);
        assert_eq!(cache.rows().len(), 2);
    }
}

//! Frame-cost and search/projection benchmarks for the Applications view.
//!
//! egui repaints on pointer movement, so the paint path runs continuously while
//! the window is being used. These benches time whole headless frames through a
//! real `egui::Context`: a change that only moves work into `recompute` shows up
//! here as a paint win with no `model_recompute` regression.

use std::collections::{BTreeMap, BTreeSet};
use std::hint::black_box;
use std::path::PathBuf;
use std::sync::mpsc;

use criterion::{criterion_group, criterion_main, Criterion};
use egui::{Pos2, RawInput, Rect};

use rbu_core::model::{AppEntry, AppSource, CertificateStatus};
use rbu_core::{RegistryHive, RegistryKey, RegistryView};
use rbu_gui::state::filters::AppTag;
use rbu_gui::state::grouping;
use rbu_gui::state::search_query::{SearchField, SearchMode, SearchOptions};
use rbu_gui::state::settings::TreemapScale;
use rbu_gui::state::sort::{SortKey, SortSpec};
use rbu_gui::state::table_prefs::GroupBy;
use rbu_gui::state::view_model::AppListModel;
use rbu_gui::ui::table;
use rbu_gui::ui::treemap::{self, TreemapCache};
use rbu_gui::worker::icons::{IconCache, IconRequest};

const APP_COUNT: usize = 500;
const STRESS_COUNT: usize = 5_000;

const SOURCES: [AppSource; 12] = [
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
];

fn fixture() -> AppListModel {
    let mut apps = Vec::with_capacity(APP_COUNT);
    for index in 0..APP_COUNT {
        let name = format!("Vendor Suite {index:04}");
        let mut app = AppEntry::new(format!("bench:{index}"), name, AppSource::Registry);
        app.publisher = Some(format!("Publisher {}", index % 73));
        app.version = Some(format!("{}.{}.{}", index % 11, index % 7, index % 5));
        app.install_location = Some(PathBuf::from(format!(
            r"C:\Program Files\Vendor {}\VendorSuite{index:04}",
            index % 73
        )));
        app.uninstall_string = Some(format!(
            r#""C:\Program Files\Vendor {}\VendorSuite{index:04}\uninstall.exe" /S"#,
            index % 73
        ));
        app.estimated_size_bytes = Some(50_000_000 + index as u64 * 4096);
        app.install_date = rbu_core::util::parse_install_date("2024-03-15");
        apps.push(app);
    }
    let mut model = AppListModel::default();
    model.set_apps(apps);
    model
}

/// Realistic mixed catalog with registry keys, Unicode names/publishers,
/// multiple sources, certificate states, notes and per-app tags.
fn realistic_fixture(count: usize) -> AppListModel {
    let mut apps = Vec::with_capacity(count);
    let mut tags: BTreeMap<String, BTreeSet<AppTag>> = BTreeMap::new();
    let mut notes: BTreeMap<String, String> = BTreeMap::new();
    for index in 0..count {
        let id = format!("bench:{index:04}");
        let name = if index % 25 == 0 {
            format!("Café Suite {index:04}")
        } else {
            format!("Vendor Suite {index:04}")
        };
        let source = SOURCES[index % SOURCES.len()];
        let mut app = AppEntry::new(&id, name, source);
        app.publisher = if index % 73 == 0 {
            Some("Éditeur Café".to_owned())
        } else if index % 97 == 0 {
            None
        } else {
            Some(format!("Publisher {}", index % 73))
        };
        app.version = Some(format!("{}.{}.{}", index % 11, index % 7, index % 5));
        app.install_location = Some(PathBuf::from(format!(
            r"C:\Program Files\Vendor {}\VendorSuite{index:04}",
            index % 73
        )));
        if index % 5 != 0 {
            let hive = if index % 2 == 0 {
                RegistryHive::Hklm
            } else {
                RegistryHive::Hkcu
            };
            let view = if index % 3 == 0 {
                RegistryView::Native32
            } else {
                RegistryView::Native64
            };
            app.registry_key = Some(RegistryKey::new(
                hive,
                view,
                format!(r"Software\Vendor{}\App{index:04}", index % 73),
            ));
        }
        if index % 11 != 0 {
            app.uninstall_string = Some(format!(
                r#""C:\Program Files\Vendor {}\VendorSuite{index:04}\uninstall.exe" /S"#,
                index % 73
            ));
        }
        app.estimated_size_bytes = Some(50_000_000 + index as u64 * 4096);
        app.install_date = rbu_core::util::parse_install_date(if index % 2 == 0 {
            "2024-03-15"
        } else {
            "2023-11-02"
        });
        app.is_system_component = index % 37 == 0;
        app.is_orphaned = source == AppSource::Orphaned || index % 41 == 0;
        app.certificate_status = match index % 5 {
            0 => CertificateStatus::Valid,
            1 => CertificateStatus::Unsigned,
            2 => CertificateStatus::Invalid,
            _ => CertificateStatus::Unchecked,
        };
        if index % 4 == 0 {
            tags.entry(id.clone()).or_default().insert(AppTag::Safe);
        }
        if index % 9 == 0 {
            tags.entry(id.clone())
                .or_default()
                .insert(AppTag::Bloatware);
        }
        if index % 13 == 0 {
            tags.entry(id.clone()).or_default().insert(AppTag::Caution);
        }
        if index % 10 == 0 {
            notes.insert(id.clone(), format!("review note {index}"));
        }
        apps.push(app);
    }
    let mut model = AppListModel::default();
    model.set_apps(apps);
    model.load_tags(tags);
    model.load_notes(notes);
    model
}

fn search_queries(field: SearchField, mode: SearchMode) -> (String, String) {
    use SearchField::*;
    use SearchMode::*;
    let pair = match (field, mode) {
        (Any, Contains) => ("vendor suite 00", "vendor suite 01"),
        (Name, Contains) => ("vendor", "café"),
        (Publisher, Contains) => ("publisher", "éditeur"),
        (Path, Contains) => ("vendorsuite", "program files"),
        (Registry, Contains) => (r"software\vendor", "app0001"),
        (Any, Exact) => ("Vendor Suite 0001", "Vendor Suite 0002"),
        (Name, Exact) => ("Vendor Suite 0001", "Vendor Suite 0002"),
        (Publisher, Exact) => ("Publisher 1", "Éditeur Café"),
        (Path, Exact) => (
            r"C:\Program Files\Vendor 1\VendorSuite0001",
            r"C:\Program Files\Vendor 2\VendorSuite0002",
        ),
        (Registry, Exact) => (
            r"HKCU\Software\Vendor1\App0001",
            r"HKLM\Software\Vendor2\App0002",
        ),
        (Any, Regex) => ("^Vendor Suite 000[12]$", "^Café Suite 00[0-9]{2}$"),
        (Name, Regex) => ("^Vendor Suite 000[12]$", "^Café Suite 00[0-9]{2}$"),
        (Publisher, Regex) => ("^Publisher (1|2)$", "^Éditeur Café$"),
        (Path, Regex) => (r"Vendor [12]\\VendorSuite", r"VendorSuite000[12]$"),
        (Registry, Regex) => (r"^HKCU\\Software\\Vendor1", r"App000[12]$"),
    };
    (pair.0.to_owned(), pair.1.to_owned())
}

fn field_slug(field: SearchField) -> &'static str {
    match field {
        SearchField::Any => "any",
        SearchField::Name => "name",
        SearchField::Publisher => "publisher",
        SearchField::Path => "path",
        SearchField::Registry => "registry",
    }
}

fn mode_slug(mode: SearchMode) -> &'static str {
    match mode {
        SearchMode::Contains => "contains",
        SearchMode::Exact => "exact",
        SearchMode::Regex => "regex",
    }
}

struct Frame {
    ctx: egui::Context,
    model: AppListModel,
    flat_rows: Vec<rbu_gui::state::grouping::FlatRow>,
    icons: IconCache,
    cache: TreemapCache,
    requests: mpsc::Sender<IconRequest>,
    actions: Vec<table::RowAction>,
    _sink: mpsc::Receiver<IconRequest>,
}

impl Frame {
    fn new() -> Self {
        Self::with_model(fixture())
    }

    fn with_model(model: AppListModel) -> Self {
        let ctx = egui::Context::default();
        rbu_gui::theme::install_fonts(&ctx);
        let (requests, sink) = mpsc::channel();
        let flat_rows = grouping::flatten(
            &model.apps,
            &model.filtered_indices,
            GroupBy::None,
            &BTreeSet::new(),
        );
        Self {
            ctx,
            model,
            flat_rows,
            icons: IconCache::default(),
            cache: TreemapCache::default(),
            requests,
            actions: Vec::new(),
            _sink: sink,
        }
    }

    fn refresh_flat_rows(&mut self) {
        self.flat_rows = grouping::flatten(
            &self.model.apps,
            &self.model.filtered_indices,
            GroupBy::None,
            &BTreeSet::new(),
        );
    }

    fn run(&mut self, treemap_panel: Option<(bool, bool)>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 800.0))),
            ..Default::default()
        };
        let model = &self.model;
        let flat_rows = &self.flat_rows;
        let icons = &mut self.icons;
        let cache = &mut self.cache;
        let requests = &self.requests;
        let actions = &mut self.actions;
        let _ = self.ctx.run_ui(input, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(1000.0);
                    let mut hover_sync = rbu_gui::state::table_prefs::HoverSync::default();
                    table::show(
                        ui,
                        model,
                        icons,
                        requests,
                        None,
                        false,
                        table::TableOptions {
                            group_by: GroupBy::None,
                            collapsed_groups: &BTreeSet::new(),
                            column_visibility:
                                rbu_gui::state::table_prefs::ColumnVisibility::default(),
                            inspector_open: false,
                            hover_sync: &mut hover_sync,
                            classic_row_tint: false,
                            flat_rows: Some(flat_rows),
                        },
                        actions,
                    );
                    if let Some((expanded, hide_games)) = treemap_panel {
                        treemap::show(
                            ui,
                            model,
                            cache,
                            expanded,
                            TreemapScale::Linear,
                            hide_games,
                            treemap::TREEMAP_DEFAULT_HEIGHT,
                            &mut hover_sync,
                            None,
                        );
                    }
                });
        });
    }

    fn run_typing(&mut self, query: &str, treemap_panel: Option<(bool, bool)>) {
        self.model.set_search(query.to_owned());
        self.refresh_flat_rows();
        self.run(treemap_panel);
    }
}

fn warm(frame: &mut Frame, treemap_panel: Option<(bool, bool)>) {
    // Two passes: the first builds fonts and galleys, the second paints them.
    for _ in 0..2 {
        frame.run(treemap_panel);
    }
}

fn bench_frames(c: &mut Criterion) {
    let mut frame = Frame::new();
    warm(&mut frame, Some((true, false)));
    c.bench_function("paint_table_500_apps", |b| {
        b.iter(|| frame.run(None));
    });

    let mut frame = Frame::new();
    warm(&mut frame, Some((true, false)));
    c.bench_function("paint_treemap_500_apps", |b| {
        b.iter(|| frame.run(Some((true, false))));
    });

    let mut frame = Frame::new();
    warm(&mut frame, Some((true, true)));
    c.bench_function("paint_treemap_hide_games_500_apps", |b| {
        b.iter(|| frame.run(Some((true, true))));
    });

    for count in [APP_COUNT, STRESS_COUNT] {
        let mut idle = Frame::with_model(realistic_fixture(count));
        warm(&mut idle, Some((true, false)));
        c.bench_function(&format!("paint_table_idle_{count}_apps"), |b| {
            b.iter(|| idle.run(None));
        });

        let mut tree_idle = Frame::with_model(realistic_fixture(count));
        warm(&mut tree_idle, Some((true, false)));
        c.bench_function(&format!("paint_treemap_idle_{count}_apps"), |b| {
            b.iter(|| tree_idle.run(Some((true, false))));
        });

        let mut typing = Frame::with_model(realistic_fixture(count));
        typing.model.set_search_options(SearchOptions {
            field: SearchField::Any,
            mode: SearchMode::Contains,
            invert: false,
        });
        warm(&mut typing, None);
        let mut flip = false;
        c.bench_function(
            &format!("paint_table_typing_contains_any_{count}_apps"),
            |b| {
                b.iter(|| {
                    let query = if flip {
                        "vendor suite 01"
                    } else {
                        "vendor suite 00"
                    };
                    flip = !flip;
                    typing.run_typing(query, None);
                });
            },
        );

        let mut tree_typing = Frame::with_model(realistic_fixture(count));
        tree_typing.model.set_search_options(SearchOptions {
            field: SearchField::Any,
            mode: SearchMode::Contains,
            invert: false,
        });
        warm(&mut tree_typing, Some((true, false)));
        let mut flip = false;
        c.bench_function(
            &format!("paint_treemap_typing_contains_any_{count}_apps"),
            |b| {
                b.iter(|| {
                    let query = if flip {
                        "vendor suite 01"
                    } else {
                        "vendor suite 00"
                    };
                    flip = !flip;
                    tree_typing.run_typing(query, Some((true, false)));
                });
            },
        );
    }
}

fn bench_recompute(c: &mut Criterion) {
    let mut model = fixture();
    c.bench_function("model_recompute_500_apps", |b| {
        b.iter(|| model.recompute());
    });
    c.bench_function("model_search_recompute_500_apps", |b| {
        b.iter(|| model.set_search("vendor".to_string()));
    });
}

fn bench_search_matrix(c: &mut Criterion) {
    for count in [APP_COUNT, STRESS_COUNT] {
        for (field, _) in SearchField::ALL {
            for (mode, _) in SearchMode::ALL {
                for invert in [false, true] {
                    let mut model = realistic_fixture(count);
                    model.set_search_options(SearchOptions {
                        field,
                        mode,
                        invert,
                    });
                    let (first, second) = search_queries(field, mode);
                    let mut flip = false;
                    let name = format!(
                        "search_{count}_{}_{}{}",
                        field_slug(field),
                        mode_slug(mode),
                        if invert { "_invert" } else { "" }
                    );
                    c.bench_function(&name, |b| {
                        b.iter(|| {
                            let query: &str = if flip { &second } else { &first };
                            flip = !flip;
                            model.set_search(query.to_owned());
                            black_box(model.filtered_indices.len());
                        });
                    });
                }
            }
        }
    }
}

fn combined_model(count: usize, field: SearchField, mode: SearchMode) -> AppListModel {
    let mut model = realistic_fixture(count);
    model.filters.hide_system = true;
    model.filters.show_store = true;
    model.filters.show_orphaned = true;
    model.filters.invalid_only = false;
    model.filters.unsigned_only = true;
    model.filters.protected_only = false;
    model.filters.sources = vec![
        AppSource::Registry,
        AppSource::Msi,
        AppSource::Winget,
        AppSource::Steam,
    ];
    model.filters.tag_filter = Some(AppTag::Bloatware);
    model.sort = SortSpec {
        key: SortKey::Size,
        ascending: false,
    };
    model.set_search_options(SearchOptions {
        field,
        mode,
        invert: false,
    });
    model
}

fn bench_combined(c: &mut Criterion) {
    for count in [APP_COUNT, STRESS_COUNT] {
        for (field, mode, variant) in [
            (SearchField::Any, SearchMode::Contains, "contains_any"),
            (SearchField::Publisher, SearchMode::Regex, "regex_publisher"),
        ] {
            let mut model = combined_model(count, field, mode);
            let (first, second) = search_queries(field, mode);
            let collapsed = BTreeSet::new();
            let mut flip = false;
            c.bench_function(
                &format!("combined_search_filters_group_sort_{count}_{variant}"),
                |b| {
                    b.iter(|| {
                        let query: &str = if flip { &second } else { &first };
                        flip = !flip;
                        model.set_search(query.to_owned());
                        let rows = grouping::flatten(
                            &model.apps,
                            &model.filtered_indices,
                            GroupBy::Publisher,
                            &collapsed,
                        );
                        black_box(rows.len());
                    });
                },
            );
        }
    }
}

criterion_group!(
    gui_frames,
    bench_frames,
    bench_recompute,
    bench_search_matrix,
    bench_combined
);
criterion_main!(gui_frames);

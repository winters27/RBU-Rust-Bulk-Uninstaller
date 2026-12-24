use std::collections::BTreeSet;
use std::sync::mpsc::Sender;

use egui::{
    pos2, Align, Align2, Color32, CornerRadius, FontId, Layout, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};
use egui_extras::{Column, TableBuilder};
use rbu_core::{AppEntry, AppSource, CertificateStatus, QuietSupport};

use crate::state::filters::AppTag;
use crate::state::grouping::{self, FlatRow};
use crate::state::sort::{source_label, SortKey};
use crate::state::table_prefs::{ColumnVisibility, GroupBy, HoverSync};
use crate::state::view_model::{
    architecture_label, installer_label, quiet_label, registry_path, AppListModel,
};
use crate::theme;
use crate::ui::column_resize::{self, ColumnSpec};
use crate::ui::{app_icon, fluent_checkbox, sort_chevron, table_pill, Tone};
use crate::worker::icons::{IconCache, IconRequest};

pub enum RowAction {
    /// Selection checkbox click. `extend` is the `Shift` state at click time.
    ToggleSelection {
        id: String,
        extend: bool,
    },
    SelectAllFiltered,
    DeselectVisible,
    Focus(String),
    ClearFocus,
    /// Jump from the Boot pill or Applications Inspector to one Startup entry.
    OpenStartupEntry(String),
    /// Quick tag from the row context menu: replace this app's local tags.
    SetTags {
        id: String,
        tags: BTreeSet<AppTag>,
    },
    Sort(SortKey),
    EditNote(String),
    Uninstall(String),
    /// Open the uninstall wizard with Quiet mode enabled for this run only.
    UninstallQuietly(String),
    /// Open the wizard in Force mode (skip the vendor uninstaller).
    ForceUninstall(String),
    OpenInstallDir(String),
    OpenRegedit(String),
    VerifySignature(String),
    CopyUninstallerDigest(String),
    SearchWeb(String),
    Copy {
        label: String,
        text: String,
    },
    HideApps(Vec<String>),
    UnhideApps(Vec<String>),
    /// Toggle the protected flag, which keeps the app out of bulk uninstalls.
    ToggleProtect(String),
    /// Save the Inspector's custom silent flags for one app.
    ApplyQuietOverride {
        app_id: String,
        text: String,
    },
    ClearQuietOverride(String),
    RemoveDeadRegistry(String),
    /// Open the export dialog for the current selection.
    ExportSelected,
    /// Column chooser checkbox/reset: persist the new optional-column set.
    SetColumnVisibility(ColumnVisibility),
    /// Change the collapsible grouping mode.
    SetGroupBy(GroupBy),
    /// Click on a group header chevron/row: toggle that group's collapsed state.
    ToggleGroupCollapsed(String),
}

/// View wiring for the Applications table that lives outside `AppListModel`.
pub struct TableOptions<'a> {
    pub group_by: GroupBy,
    pub collapsed_groups: &'a BTreeSet<String>,
    pub column_visibility: ColumnVisibility,
    pub inspector_open: bool,
    pub hover_sync: &'a mut HoverSync,
    pub classic_row_tint: bool,
    /// Pre-flattened rows (cached by the app across frames). `None` flattens on
    /// the spot for standalone callers and tests.
    pub flat_rows: Option<&'a [FlatRow]>,
}

/// One-shot request to bring a row into view.
///
/// `align` is `Some(..)` for an explicit jump (clicking a treemap tile) and
/// `None` for keyboard stepping, where `TableBuilder::scroll_to_row(idx, None)`
/// only scrolls when the row is actually off screen.
#[derive(Clone, Debug)]
pub struct ScrollRequest {
    pub id: String,
    pub align: Option<Align>,
}

impl ScrollRequest {
    pub fn centered(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            align: Some(Align::Center),
        }
    }

    /// Keyboard stepping: minimal scroll, never a forced re-centering.
    pub fn minimal(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            align: None,
        }
    }
}

mod columns;
mod header;
mod menu;
mod rows;

pub(crate) use columns::SIZE_GUTTER;
use columns::*;

#[cfg(test)]
fn header_selection_state(model: &AppListModel) -> (bool, bool) {
    model.selection_state_in(model.filtered_indices.iter().copied())
}

/// Auto-hide the next optional column when user-dragged widths leave no room.
/// Overrides stay stored, so widening the window brings the column back at the
/// width the user chose.
fn drop_lowest_priority(columns: &mut TableColumns) -> bool {
    if columns.version {
        columns.version = false;
        return true;
    }
    if columns.quiet {
        columns.quiet = false;
        return true;
    }
    if columns.source {
        columns.source = false;
        return true;
    }
    if columns.install_date {
        columns.install_date = false;
        return true;
    }
    if columns.publisher {
        columns.publisher = false;
        return true;
    }
    if columns.certificate {
        columns.certificate = false;
        return true;
    }
    if columns.boot {
        columns.boot = false;
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    model: &AppListModel,
    icons: &mut IconCache,
    icon_requests: &Sender<IconRequest>,
    scroll_to: Option<&ScrollRequest>,
    can_remove: bool,
    options: TableOptions<'_>,
    actions: &mut Vec<RowAction>,
) {
    let TableOptions {
        group_by,
        collapsed_groups,
        column_visibility,
        inspector_open,
        hover_sync,
        classic_row_tint,
        flat_rows,
    } = options;
    // The Treemap painted earlier this frame already read the previous table
    // hover. Rewriting it below (Some for the hovered row, None otherwise)
    // keeps the hand-off one frame fresh in both directions.
    let previous_table_hover = hover_sync.table.take();
    let tokens = *theme::tokens(ui);
    let card = egui::Frame::new()
        .fill(tokens.surface)
        .stroke(egui::Stroke::new(1.0, tokens.border))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::ZERO);
    card.show(ui, |ui| {
        // Flush rows: vertical item spacing would open dead hover gaps.
        ui.spacing_mut().item_spacing = Vec2::new(COLUMN_GAP, 0.0);
        // Rows are click targets, not text: dragging must never select cell text.
        ui.style_mut().interaction.selectable_labels = false;
        ui.visuals_mut().widgets.noninteractive.bg_stroke = egui::Stroke::NONE;
        ui.visuals_mut().selection.stroke = egui::Stroke::new(1.0, tokens.text);

        let table_rect = ui.max_rect();
        let available = ui.available_width();
        let layout_width = (available - ui.spacing().scroll.allocated_width()).max(0.0);
        let mut columns = visible_columns(layout_width, column_visibility, inspector_open);
        let widths = column_widths(layout_width);
        let ctx = ui.ctx().clone();
        // Group header rows and leaf app rows share the virtualized table index
        // space. Production passes the revision-keyed cache; standalone callers
        // may fall back to flattening here.
        let computed;
        let flat: &[FlatRow] = match flat_rows {
            Some(rows) => rows,
            None => {
                computed = grouping::flatten(
                    &model.apps,
                    &model.filtered_indices,
                    group_by,
                    collapsed_groups,
                );
                &computed
            }
        };
        let specs_for = |columns: TableColumns| {
            let mut specs = vec![
                ColumnSpec::fixed("select", CHECKBOX_WIDTH),
                ColumnSpec::fixed("icon", ICON_WIDTH),
                ColumnSpec::flexible("name", NAME_MIN),
            ];
            if columns.publisher {
                specs.push(ColumnSpec::resizable(
                    "publisher",
                    PUBLISHER_MIN,
                    widths.publisher,
                    PUBLISHER_MAX,
                ));
            }
            if columns.version {
                specs.push(ColumnSpec::resizable(
                    "version",
                    VERSION_MIN,
                    widths.version,
                    VERSION_MAX,
                ));
            }
            specs.push(ColumnSpec::resizable(
                "size",
                SIZE_MIN,
                widths.size,
                SIZE_MAX,
            ));
            if columns.install_date {
                specs.push(ColumnSpec::resizable(
                    "install_date",
                    INSTALL_DATE_MIN,
                    widths.install_date,
                    INSTALL_DATE_MAX,
                ));
            }
            if columns.source {
                specs.push(ColumnSpec::resizable(
                    "source",
                    SOURCE_MIN,
                    widths.source,
                    SOURCE_MAX,
                ));
            }
            if columns.certificate {
                specs.push(ColumnSpec::resizable(
                    "certificate",
                    CERTIFICATE_MIN,
                    widths.certificate,
                    CERTIFICATE_MAX,
                ));
            }
            if columns.quiet {
                specs.push(ColumnSpec::resizable(
                    "quiet",
                    QUIET_MIN,
                    widths.quiet,
                    QUIET_MAX,
                ));
            }
            if columns.boot {
                specs.push(ColumnSpec::resizable(
                    "boot",
                    BOOT_MIN,
                    widths.boot,
                    BOOT_MAX,
                ));
            }
            specs
        };
        let (specs, resolved) = loop {
            let specs = specs_for(columns);
            let resolved =
                column_resize::layout(ui, "applications", &specs, layout_width, COLUMN_GAP);
            let total: f32 =
                resolved.iter().sum::<f32>() + COLUMN_GAP * resolved.len().saturating_sub(1) as f32;
            if total <= layout_width + 0.5 || !drop_lowest_priority(&mut columns) {
                break (specs, resolved);
            }
        };
        let mut resolved_index = 3;

        // Header band: inside the card stroke, so only the top corners round.
        let band =
            Rect::from_min_size(table_rect.min, Vec2::new(table_rect.width(), HEADER_HEIGHT));
        ui.painter().rect_filled(
            band,
            egui::CornerRadius {
                nw: 7,
                ne: 7,
                sw: 0,
                se: 0,
            },
            tokens.surface_subtle,
        );

        let (all_selected, some_selected) =
            model.selection_state_in(flat.iter().filter_map(|row| match row {
                FlatRow::App(index) => Some(*index),
                FlatRow::Group(_) => None,
            }));

        let mut header_bottom = None;
        let mut header_response: Option<egui::Response> = None;
        // Read the modifier once: `ui` is mutably borrowed by the builder below, so
        // the row closures cannot query input themselves.
        let shift_held = ui.input(|input| input.modifiers.shift);
        let mut builder = TableBuilder::new(ui)
            .id_salt(("apps-table", columns.mask()))
            .striped(false)
            .resizable(false)
            .auto_shrink([false, false])
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::exact(CHECKBOX_WIDTH))
            .column(Column::exact(ICON_WIDTH))
            .column(Column::exact(resolved[2]).clip(true));
        if columns.publisher {
            builder = builder.column(Column::exact(resolved[resolved_index]).clip(true));
            resolved_index += 1;
        }
        if columns.version {
            builder = builder.column(Column::exact(resolved[resolved_index]).clip(true));
            resolved_index += 1;
        }
        builder = builder.column(Column::exact(resolved[resolved_index]).clip(true));
        resolved_index += 1;
        if columns.install_date {
            builder = builder.column(Column::exact(resolved[resolved_index]).clip(true));
            resolved_index += 1;
        }
        if columns.source {
            builder = builder.column(Column::exact(resolved[resolved_index]).clip(true));
            resolved_index += 1;
        }
        if columns.certificate {
            builder = builder.column(Column::exact(resolved[resolved_index]).clip(true));
            resolved_index += 1;
        }
        if columns.quiet {
            builder = builder.column(Column::exact(resolved[resolved_index]).clip(true));
            resolved_index += 1;
        }
        if columns.boot {
            builder = builder.column(Column::exact(resolved[resolved_index]).clip(true));
        }
        let table = builder;
        let scroll_row = scroll_to.and_then(|scroll| {
            flat.iter()
                .position(|row| match row {
                    FlatRow::App(index) => model
                        .apps
                        .get(*index)
                        .is_some_and(|app| app.id == scroll.id),
                    FlatRow::Group(_) => false,
                })
                .map(|row| (row, scroll.align))
        });
        let table = match scroll_row {
            Some((row, align)) => table.scroll_to_row(row, align),
            None => table,
        };

        let sorted = model.sort.key;
        let ascending = model.sort.ascending;
        let mut group_hits: Vec<rows::GroupHit> = Vec::new();
        table
            .header(HEADER_HEIGHT, |mut header| {
                let (bottom, response) = header::header(
                    &mut header,
                    columns,
                    sorted,
                    ascending,
                    all_selected,
                    some_selected,
                    actions,
                );
                header_bottom = Some(bottom);
                header_response = Some(response);
            })
            .body(|body| {
                let heights = flat.iter().map(|row| match row {
                    FlatRow::Group(_) => rows::GROUP_HEADER_HEIGHT,
                    FlatRow::App(_) => ROW_HEIGHT,
                });
                body.heterogeneous_rows(heights, |mut row| match &flat[row.index()] {
                    FlatRow::Group(header) => {
                        rows::group_header(&mut row, header, table_rect, &tokens, &mut group_hits);
                    }
                    FlatRow::App(index) => {
                        let index = *index;
                        let app = &model.apps[index];
                        let app_id = app.id.as_str();
                        row.set_selected(model.focused.as_deref() == Some(app_id));
                        let mut view = rows::RowView {
                            model,
                            app,
                            app_id,
                            size_text: model.size_text(index),
                            date_text: model.date_text(index),
                            columns,
                            table_rect,
                            tokens,
                            shift_held,
                            can_remove,
                            classic_row_tint,
                            hover_sync: &mut *hover_sync,
                            actions: &mut *actions,
                        };
                        rows::row(&mut row, &mut view, &mut *icons, icon_requests);
                    }
                });
            });

        // Group headers span every column, so their click targets are registered
        // once the virtualized body has painted their visible rectangles.
        for hit in group_hits {
            let id = egui::Id::new(("apps-group-header", hit.key.as_str()));
            let response = ui.interact(hit.rect, id, Sense::click());
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                ui.painter()
                    .rect_filled(hit.rect, 0.0, tokens.overlay_hover);
            }
            crate::ui::focus_ring(ui, &response, 4);
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Button,
                    true,
                    !hit.collapsed,
                    format!("{} group", hit.label),
                )
            });
            if response.clicked() {
                actions.push(RowAction::ToggleGroupCollapsed(hit.key.clone()));
            }
        }
        let chooser_id = egui::Id::new("apps-column-chooser");
        // Raw pointer hit-test against the header band: right-clicking any
        // header label (a sort button child) must open the chooser too, which
        // the cell-union response cannot observe once a child claims the click.
        let header_band =
            Rect::from_min_size(table_rect.min, Vec2::new(table_rect.width(), HEADER_HEIGHT));
        let chooser_requested = ctx.input(|input| {
            input.pointer.secondary_clicked()
                && input
                    .pointer
                    .interact_pos()
                    .is_some_and(|position| header_band.contains(position))
        });
        if chooser_requested {
            egui::Popup::open_id(&ctx, chooser_id);
        }
        if let Some(band) = header_response {
            menu::column_chooser(ui, &band, column_visibility, actions);
        }

        if let Some(bottom) = header_bottom {
            let y = (bottom - 0.5).round();
            ui.painter().rect_filled(
                Rect::from_min_max(
                    pos2(table_rect.left(), y),
                    pos2(table_rect.right(), y + 1.0),
                ),
                0.0,
                tokens.border,
            );
        }
        column_resize::dividers(
            ui,
            "applications",
            table_rect,
            &specs,
            &resolved,
            COLUMN_GAP,
        );
        if hover_sync.table != previous_table_hover {
            ui.ctx().request_repaint();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    static NO_GROUPS: BTreeSet<String> = BTreeSet::new();

    fn default_options(hover: &mut HoverSync) -> TableOptions<'_> {
        TableOptions {
            group_by: GroupBy::None,
            collapsed_groups: &NO_GROUPS,
            column_visibility: ColumnVisibility::default(),
            inspector_open: false,
            hover_sync: hover,
            classic_row_tint: false,
            flat_rows: None,
        }
    }

    fn paint_apps_table(
        theme_setting: crate::state::settings::ThemeSetting,
        model: &AppListModel,
    ) -> Vec<egui::epaint::ClippedShape> {
        paint_apps_table_at_scale(theme_setting, model, 1.0)
    }

    fn paint_apps_table_at_scale(
        theme_setting: crate::state::settings::ThemeSetting,
        model: &AppListModel,
        scale: f32,
    ) -> Vec<egui::epaint::ClippedShape> {
        use crate::test_support::paint_at_scale;
        use crate::worker::icons::{IconCache, IconRequest};
        use std::sync::mpsc;

        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let mut actions = Vec::new();
        paint_at_scale(960.0, 600.0, theme_setting, scale, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    let mut hover = HoverSync::default();
                    show(
                        ui,
                        model,
                        &mut icons,
                        &requests,
                        None,
                        false,
                        default_options(&mut hover),
                        &mut actions,
                    );
                });
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn run_apps_frame(
        ctx: &egui::Context,
        model: &AppListModel,
        icons: &mut IconCache,
        requests: &std::sync::mpsc::Sender<IconRequest>,
        actions: &mut Vec<RowAction>,
        width: f32,
        time: f64,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 700.0),
            )),
            time: Some(time),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    let mut hover = HoverSync::default();
                    show(
                        ui,
                        model,
                        icons,
                        requests,
                        None,
                        false,
                        default_options(&mut hover),
                        actions,
                    );
                });
        })
    }

    fn status_pill_model() -> AppListModel {
        let mut apps = Vec::new();
        for (id, name, certificate, quiet) in [
            (
                "signed",
                "Signed App",
                CertificateStatus::Valid,
                QuietSupport::Supported,
            ),
            (
                "unsigned",
                "Unsigned App",
                CertificateStatus::Unsigned,
                QuietSupport::Unknown,
            ),
            (
                "unchecked",
                "Unchecked App",
                CertificateStatus::Unchecked,
                QuietSupport::Uncertain,
            ),
            (
                "checking",
                "Checking App",
                CertificateStatus::Unchecked,
                QuietSupport::Unsupported,
            ),
            (
                "invalid",
                "Invalid App",
                CertificateStatus::Invalid,
                QuietSupport::Supported,
            ),
        ] {
            let mut app = AppEntry::new(id, name, AppSource::Registry);
            app.certificate_status = certificate;
            app.quiet_support = quiet;
            apps.push(app);
        }
        let mut orphan = AppEntry::new("orphan", "Orphaned App", AppSource::Orphaned);
        orphan.is_orphaned = true;
        orphan.certificate_status = CertificateStatus::Valid;
        orphan.quiet_support = QuietSupport::Supported;
        apps.push(orphan);
        let mut model = AppListModel::default();
        model.set_apps(apps);
        model.mark_verifying("checking");
        model
    }

    fn text_rect(text: &egui::epaint::TextShape) -> Rect {
        Rect::from_min_size(text.pos, text.galley.size())
    }

    fn text_run_color(text: &egui::epaint::TextShape) -> Color32 {
        text.galley
            .job
            .sections
            .first()
            .map(|section| section.format.color)
            .unwrap_or(text.fallback_color)
    }

    fn relative_luminance(color: Color32) -> f32 {
        fn channel(value: u8) -> f32 {
            let value = value as f32 / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
    }

    fn contrast_ratio(first: Color32, second: Color32) -> f32 {
        let first = relative_luminance(first);
        let second = relative_luminance(second);
        let (lighter, darker) = if first > second {
            (first, second)
        } else {
            (second, first)
        };
        (lighter + 0.05) / (darker + 0.05)
    }

    #[test]
    fn scroll_requests_choose_centered_or_minimal() {
        // A treemap jump centers the row; a keyboard step must not, so a normal
        // mouse scroll is never fought.
        assert_eq!(ScrollRequest::centered("alpha").align, Some(Align::Center));
        assert_eq!(ScrollRequest::minimal("alpha").align, None);
        assert_eq!(ScrollRequest::minimal("alpha").id, "alpha");
    }

    #[test]
    fn header_selection_state_excludes_protected_rows() {
        let mut model = AppListModel::default();
        model.set_apps(vec![
            AppEntry::new("alpha", "Alpha", AppSource::Registry),
            AppEntry::new("beta", "Beta", AppSource::Registry),
            AppEntry::new("gamma", "Gamma", AppSource::Registry),
        ]);
        model.toggle_protected("beta");
        assert_eq!(model.visible_count(), 3);

        // Protected + visible, nothing selected.
        assert_eq!(header_selection_state(&model), (false, false));

        model.toggle_selection("alpha");
        assert_eq!(header_selection_state(&model), (false, true));

        model.select_all_filtered();
        assert!(!model.selected.contains("beta"));
        assert_eq!(
            header_selection_state(&model),
            (true, false),
            "every selectable row is selected, so the header clears on the next click"
        );

        model.toggle_selection("beta");
        assert!(model.selected.contains("beta"));
        model.toggle_select_all_filtered();
        assert!(model.selected.is_empty());

        // No selectable rows at all: never vacuously all-selected.
        model.toggle_protected("alpha");
        model.toggle_protected("gamma");
        assert_eq!(header_selection_state(&model), (false, false));
    }

    #[test]
    fn header_selection_state_ignores_off_filter_selection() {
        let mut model = AppListModel::default();
        model.set_apps(vec![
            AppEntry::new("alpha", "Alpha", AppSource::Registry),
            AppEntry::new("beta", "Beta", AppSource::Registry),
        ]);
        model.toggle_selection("Beta");
        model.set_search("alpha".into());
        assert_eq!(model.selected_count(), 1);
        assert_eq!(model.visible_count(), 1);
        assert_eq!(header_selection_state(&model), (false, false));

        model.select_all_filtered();
        assert_eq!(header_selection_state(&model), (true, false));
        model.toggle_select_all_filtered();
        assert!(!model.selected.contains("Alpha"));
        assert!(model.selected.contains("Beta"));
    }

    /// The Hidden tab reuses this table: a hidden-mode paint must show the hidden
    /// rows (and only those) without letting text escape the card.
    #[test]
    fn hidden_mode_paints_only_the_hidden_rows() {
        use crate::test_support::{paint, text_color, text_past, texts, THEMES};
        use crate::worker::icons::{IconCache, IconRequest};
        use std::sync::mpsc;

        for theme_setting in THEMES {
            let mut model = AppListModel::default();
            model.set_apps(vec![
                AppEntry::new("alpha", "Alpha", AppSource::Registry),
                AppEntry::new("beta", "Beta", AppSource::Msi),
            ]);
            model.hide_apps(&["beta".to_string()]);
            model.show_hidden = true;
            model.recompute();
            assert_eq!(model.visible_count(), 1);

            let mut icons = IconCache::default();
            let (requests, _service) = mpsc::channel::<IconRequest>();
            let mut actions = Vec::new();
            let mut hover = HoverSync::default();
            let shapes = paint(960.0, 600.0, theme_setting, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        show(
                            ui,
                            &model,
                            &mut icons,
                            &requests,
                            None,
                            false,
                            default_options(&mut hover),
                            &mut actions,
                        );
                    });
            });

            assert!(
                text_color(&shapes, "Beta").is_some(),
                "{theme_setting:?}: the hidden row is missing"
            );
            assert!(
                !texts(&shapes).iter().any(|(text, _)| text == "Alpha"),
                "{theme_setting:?}: the Applications row leaked into the Hidden view"
            );
            assert!(
                text_past(&shapes, 960.0).is_empty(),
                "{theme_setting:?}: the Hidden table painted past the window"
            );
            assert!(actions.is_empty(), "a static render requests no action");
        }
    }

    /// A protected row names the state with the compact accent pill, painted
    /// inside the row and never as a text suffix.
    #[test]
    fn protected_rows_paint_the_accent_pill_in_both_themes() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::{paint, texts, THEMES};
        use crate::worker::icons::{IconCache, IconRequest};
        use std::sync::mpsc;

        for theme_setting in THEMES {
            let mut model = AppListModel::default();
            model.set_apps(vec![
                AppEntry::new("alpha", "Alpha", AppSource::Registry),
                AppEntry::new("beta", "Beta", AppSource::Msi),
            ]);
            model.toggle_protected("alpha");
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);

            let mut icons = IconCache::default();
            let (requests, _service) = mpsc::channel::<IconRequest>();
            let mut actions = Vec::new();
            let mut hover = HoverSync::default();
            let shapes = paint(960.0, 600.0, theme_setting, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        show(
                            ui,
                            &model,
                            &mut icons,
                            &requests,
                            None,
                            false,
                            default_options(&mut hover),
                            &mut actions,
                        );
                    });
            });

            assert!(
                texts(&shapes).iter().any(|(text, _)| text == "Protected"),
                "{theme_setting:?}: the protected row pill is missing"
            );
            let pill = shapes.iter().find_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect)
                    if rect.fill == tokens.accent_soft
                        && rect.corner_radius.nw == 4
                        && (rect.rect.height() - 17.0).abs() < 0.5 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            });
            let pill = pill.unwrap_or_else(|| panic!("{theme_setting:?}: accent pill missing"));
            assert!(
                pill.width() >= 58.0,
                "{theme_setting:?}: the pill is too narrow for its label"
            );
            assert!(actions.is_empty(), "a static render requests no action");
        }
    }

    #[test]
    fn orphaned_pill_is_danger_in_source_and_absent_from_name_in_both_themes() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::{texts, THEMES};

        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let mut app = AppEntry::new("orphan", "Alpha", AppSource::Orphaned);
            app.is_orphaned = true;
            let mut model = AppListModel::default();
            model.set_apps(vec![app]);
            let shapes = paint_apps_table(theme_setting, &model);
            let painted = texts(&shapes);
            let header_left = |label: &str| {
                painted
                    .iter()
                    .find(|(text, _)| text == label)
                    .map(|(_, rect)| rect.left())
                    .unwrap_or_else(|| panic!("{theme_setting:?}: {label} header missing"))
            };
            let name_left = header_left("Name");
            let source_left = header_left("Source");
            let certificate_left = header_left("Certificate");
            assert!(
                name_left < source_left && source_left < certificate_left,
                "{theme_setting:?}: expected Name before Source before Certificate"
            );

            let mut orphan_text = None;
            for clipped in &shapes {
                let egui::Shape::Text(text) = &clipped.shape else {
                    continue;
                };
                if text.galley.text() == "Orphaned" {
                    orphan_text = Some((text_rect(text), clipped.clip_rect, text_run_color(text)));
                }
            }
            let (text, clip, color) = orphan_text
                .unwrap_or_else(|| panic!("{theme_setting:?}: Orphaned pill text missing"));
            assert_eq!(
                color, tokens.badge_invalid_fg,
                "{theme_setting:?}: Orphaned pill must use the danger foreground"
            );
            assert!(
                text.center().x >= source_left - 1.0 && text.center().x < certificate_left,
                "{theme_setting:?}: Orphaned text is not in Source: {text:?}"
            );
            assert!(
                text.left() >= clip.left() - 0.5 && text.right() <= clip.right() + 0.5,
                "{theme_setting:?}: Orphaned text is clipped: {text:?} in {clip:?}"
            );
            let pill = shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == tokens.badge_invalid_bg
                            && rect.stroke.width == 0.0
                            && rect.corner_radius.nw == 9
                            && (rect.rect.height() - 20.0).abs() < 0.01
                            && rect.rect.contains(text.center()) =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{theme_setting:?}: danger Orphaned pill missing"));
            assert!(
                pill.left() >= source_left - 1.0 && pill.right() <= certificate_left - 1.0,
                "{theme_setting:?}: Orphaned pill is not in Source: {pill:?}"
            );
            assert!(
                shapes.iter().any(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) => {
                        rect.rect == pill
                            && rect.stroke.width == 1.0
                            && rect.stroke.color == tokens.badge_invalid_border
                    }
                    _ => false,
                }),
                "{theme_setting:?}: Orphaned pill needs its danger hairline border"
            );
            assert!(
                shapes.iter().all(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == tokens.badge_invalid_bg
                            && rect.stroke.width == 0.0
                            && rect.corner_radius.nw == 9 =>
                    {
                        rect.rect.left() >= source_left - 0.5
                    }
                    _ => true,
                }),
                "{theme_setting:?}: a danger pill leaked into Name"
            );
        }
    }

    #[test]
    fn boot_column_renders_enabled_disabled_and_none_states_at_minimum_viewport() {
        use crate::state::settings::ThemeSetting;
        use crate::state::startup::StartupLinkIndex;
        use crate::test_support::{texts, THEMES};
        use std::path::PathBuf;

        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let mut model = AppListModel::default();
            let mut apps = vec![
                AppEntry::new("enabled", "Enabled App", AppSource::Registry),
                AppEntry::new("disabled", "Disabled App", AppSource::Msi),
                AppEntry::new("none", "No Startup App", AppSource::Registry),
            ];
            for app in &mut apps {
                app.install_location = Some(PathBuf::from(format!(r"C:\Apps\{}", app.id)));
            }
            model.set_apps(apps);
            let entries = vec![
                rbu_core::StartupEntry::new(
                    "Enabled One",
                    r"C:\Apps\enabled\one.exe",
                    rbu_core::StartupSource::Run,
                    rbu_core::StartupScope::User,
                    true,
                    "run:enabled-one",
                ),
                rbu_core::StartupEntry::new(
                    "Enabled Two",
                    r"C:\Apps\enabled\two.exe",
                    rbu_core::StartupSource::Run,
                    rbu_core::StartupScope::User,
                    true,
                    "run:enabled-two",
                ),
                rbu_core::StartupEntry::new(
                    "Disabled One",
                    r"C:\Apps\disabled\one.exe",
                    rbu_core::StartupSource::Run,
                    rbu_core::StartupScope::User,
                    false,
                    "run:disabled-one",
                ),
            ];
            model.set_startup_links(StartupLinkIndex::build(&entries, model.install_owners()));
            let shapes = paint_apps_table(theme_setting, &model);
            let mut origins = Vec::new();
            for (label, pill_colors) in [
                ("On (2)", tokens.boot_enabled),
                ("Off", tokens.boot_disabled),
                ("None", tokens.boot_none),
            ] {
                let pill = shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some((text_rect(text), clipped.clip_rect, text_run_color(text)))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{theme_setting:?}: Boot pill {label:?} missing"));
                assert_eq!(
                    pill.2, pill_colors.text,
                    "{theme_setting:?}: {label} pill text colour"
                );
                assert!(
                    pill.0.left() >= pill.1.left() - 0.5
                        && pill.0.right() <= pill.1.right() + 0.5
                        && pill.0.top() >= pill.1.top() - 0.5
                        && pill.0.bottom() <= pill.1.bottom() + 0.5,
                    "{theme_setting:?}: Boot pill {label} clipped: {:?} in {:?}",
                    pill.0,
                    pill.1
                );
                let pill_rect = shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        egui::Shape::Rect(rect)
                            if rect.fill == pill_colors.fill
                                && rect.stroke.width == 0.0
                                && rect.corner_radius.nw == 9
                                && (rect.rect.height() - 20.0).abs() < 0.01
                                && rect.rect.contains(pill.0.center()) =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{theme_setting:?}: {label} pill rect missing"));
                assert!(
                    pill.1.right() - pill_rect.right() >= 2.0,
                    "{theme_setting:?}: {label} pill hugs the column edge: {pill_rect:?} in {:?}",
                    pill.1
                );
                origins.push((label, pill_rect.left()));
            }
            for (label, left) in &origins {
                assert!(
                    (*left - origins[0].1).abs() <= 0.5,
                    "{theme_setting:?}: {label} Boot pill drifted from the shared left origin: {origins:?}"
                );
            }
            let painted = texts(&shapes);
            let boot_left = painted
                .iter()
                .find(|(text, _)| text == "Boot")
                .map(|(_, rect)| rect.left())
                .expect("Boot header painted");
            let none_pills: Vec<_> = shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text)
                        if text.galley.text() == "None"
                            && text_rect(text).center().x >= boot_left - 1.0 =>
                    {
                        Some((text_rect(text), clipped.clip_rect, text_run_color(text)))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                none_pills.len(),
                1,
                "{theme_setting:?}: only the unlinked app shows the neutral None pill"
            );
            let (none, none_clip, none_color) = none_pills[0];
            assert_eq!(
                none_color, tokens.boot_none.text,
                "{theme_setting:?}: unlinked None pill must stay subtle"
            );
            assert!(
                none.left() >= none_clip.left() - 0.5
                    && none.right() <= none_clip.right() + 0.5
                    && none.top() >= none_clip.top() - 0.5
                    && none.bottom() <= none_clip.bottom() + 0.5,
                "{theme_setting:?}: unlinked None pill clipped: {none:?} in {none_clip:?}"
            );
        }
    }

    #[test]
    fn boot_pill_click_emits_open_startup_entry_for_primary_enabled_row() {
        use crate::state::settings::ThemeSetting;
        use crate::state::startup::StartupLinkIndex;
        use crate::test_support::texts;
        use crate::worker::icons::{IconCache, IconRequest};
        use rbu_core::{StartupEntry, StartupScope, StartupSource};
        use std::path::PathBuf;
        use std::sync::mpsc;

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        let mut model = AppListModel::default();
        let mut alpha = AppEntry::new("alpha", "Alpha", AppSource::Registry);
        alpha.install_location = Some(PathBuf::from(r"C:\Apps\alpha"));
        model.set_apps(vec![alpha, AppEntry::new("beta", "Beta", AppSource::Msi)]);
        let disabled = StartupEntry::new(
            "Alpha Disabled",
            r"C:\Apps\alpha\off.exe",
            StartupSource::Run,
            StartupScope::User,
            false,
            "run:alpha-off",
        );
        let enabled = StartupEntry::new(
            "Alpha Enabled",
            r"C:\Apps\alpha\on.exe",
            StartupSource::Run,
            StartupScope::User,
            true,
            "run:alpha-on",
        );
        model.set_startup_links(StartupLinkIndex::build(
            &[disabled, enabled.clone()],
            model.install_owners(),
        ));
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let mut actions = Vec::new();
        let mut run = |events: Vec<egui::Event>, actions: &mut Vec<RowAction>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 600.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                let mut hover = HoverSync::default();
                show(
                    ui,
                    &model,
                    &mut icons,
                    &requests,
                    None,
                    false,
                    default_options(&mut hover),
                    actions,
                );
            })
        };
        let output = run(Vec::new(), &mut actions);
        let center = texts(&output.shapes)
            .into_iter()
            .find(|(text, _)| text == "On (2)")
            .map(|(_, rect)| rect.center())
            .expect("the Boot pill paints On (2)");
        let _ = run(vec![egui::Event::PointerMoved(center)], &mut actions);
        let _ = run(
            vec![egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut actions,
        );
        let _ = run(
            vec![egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut actions,
        );
        assert!(
            actions.iter().any(|action| matches!(
                action,
                RowAction::OpenStartupEntry(id) if id == &enabled.id
            )),
            "Boot pill must open the first enabled entry"
        );
    }

    #[test]
    fn boot_column_render_fits_without_clipping_at_default_and_minimum_viewports() {
        use crate::state::startup::StartupLinkIndex;
        use crate::test_support::{paint, texts, THEMES};
        use crate::worker::icons::{IconCache, IconRequest};
        use rbu_core::{StartupEntry, StartupScope, StartupSource};
        use std::path::PathBuf;
        use std::sync::mpsc;

        for theme_setting in THEMES {
            for (width, height, viewport) in [(1280.0, 800.0, "default"), (960.0, 600.0, "960x600")]
            {
                let mut model = AppListModel::default();
                let mut apps = vec![
                    AppEntry::new("on", "On App", AppSource::Registry),
                    AppEntry::new("off", "Off App", AppSource::Msi),
                    AppEntry::new("none", "None App", AppSource::Registry),
                ];
                for app in &mut apps {
                    app.install_location = Some(PathBuf::from(format!(r"C:\Apps\{}", app.id)));
                }
                model.set_apps(apps);
                let entries = vec![
                    StartupEntry::new(
                        "On One",
                        r"C:\Apps\on\one.exe",
                        StartupSource::Run,
                        StartupScope::User,
                        true,
                        "run:on-one",
                    ),
                    StartupEntry::new(
                        "On Two",
                        r"C:\Apps\on\two.exe",
                        StartupSource::Run,
                        StartupScope::User,
                        true,
                        "run:on-two",
                    ),
                    StartupEntry::new(
                        "Off One",
                        r"C:\Apps\off\one.exe",
                        StartupSource::Run,
                        StartupScope::User,
                        false,
                        "run:off-one",
                    ),
                ];
                model.set_startup_links(StartupLinkIndex::build(&entries, model.install_owners()));
                let shapes = paint(width, height, theme_setting, |ui| {
                    let mut icons = IconCache::default();
                    let (requests, _service) = mpsc::channel::<IconRequest>();
                    let mut actions = Vec::new();
                    let mut hover = HoverSync::default();
                    show(
                        ui,
                        &model,
                        &mut icons,
                        &requests,
                        None,
                        false,
                        default_options(&mut hover),
                        &mut actions,
                    );
                });
                let painted = texts(&shapes);
                let labels: Vec<&str> = painted.iter().map(|(text, _)| text.as_str()).collect();
                for expected in ["Boot", "On (2)", "Off"] {
                    assert!(
                        labels.contains(&expected),
                        "{theme_setting:?} {viewport}: expected {expected:?}, got {labels:?}"
                    );
                }
                for clipped in &shapes {
                    let egui::Shape::Text(text) = &clipped.shape else {
                        continue;
                    };
                    let rect = text_rect(text);
                    let clip = clipped.clip_rect;
                    assert!(
                        rect.left() >= clip.left() - 0.5
                            && rect.right() <= clip.right() + 0.5
                            && rect.top() >= clip.top() - 0.5
                            && rect.bottom() <= clip.bottom() + 0.5,
                        "{theme_setting:?} {viewport}: clipped text {:?} {rect:?} in {clip:?}",
                        text.galley.text()
                    );
                }
            }
        }
    }

    #[test]
    fn every_source_pill_paints_without_clipping_at_minimum_viewport() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::THEMES;

        let sources = crate::state::filters::SOURCE_FILTERS.map(|(source, _)| source);
        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let apps = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    AppEntry::new(
                        format!("source-{index}"),
                        format!("Source App {index}"),
                        *source,
                    )
                })
                .collect();
            let mut model = AppListModel::default();
            model.filters.show_windows_features = true;
            model.filters.show_windows_updates = true;
            model.set_apps(apps);
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let shapes = paint_apps_table_at_scale(theme_setting, &model, scale);
                for source in sources {
                    let label = source_label(source);
                    let expected = tokens.source_pill(source);
                    let (text_rect, text_clip, color, rows) = shapes
                        .iter()
                        .find_map(|clipped| match &clipped.shape {
                            egui::Shape::Text(text) if text.galley.text() == label => Some((
                                text_rect(text),
                                clipped.clip_rect,
                                text_run_color(text),
                                text.galley.rows.len(),
                            )),
                            _ => None,
                        })
                        .unwrap_or_else(|| {
                            panic!("{theme_setting:?}: {source:?} Source pill text missing")
                        });
                    assert_eq!(
                        rows, 1,
                        "{theme_setting:?}: {source:?} Source label wrapped"
                    );
                    assert_eq!(
                        color, expected.text,
                        "{theme_setting:?}: {source:?} Source pill text colour mismatch"
                    );
                    let (pill, pill_clip) = shapes
                        .iter()
                        .find_map(|clipped| match &clipped.shape {
                            egui::Shape::Rect(rect)
                                if rect.fill == expected.fill
                                    && rect.stroke.width == 0.0
                                    && rect.corner_radius.nw == 9
                                    && (rect.rect.height() - 20.0).abs() < 0.01
                                    && rect.rect.contains(text_rect.center()) =>
                            {
                                Some((rect.rect, clipped.clip_rect))
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| {
                            panic!("{theme_setting:?}: {source:?} Source pill fill missing")
                        });
                    assert!(
                    text_rect.left() >= pill.left() + 7.5
                        && pill.right() - text_rect.right() >= 7.5,
                    "{theme_setting:?}: {source:?} pill text lacks padding: {text_rect:?} in {pill:?}"
                );
                    assert!(
                    pill.width() <= SOURCE_MIN,
                    "{theme_setting:?}: {source:?} pill is {:.2}px wide, wider than SOURCE_MIN {SOURCE_MIN}",
                    pill.width()
                );
                    assert!(
                    pill.left() >= pill_clip.left() - 0.5
                        && pill.right() <= pill_clip.right() + 0.5
                        && pill.top() >= pill_clip.top() - 0.5
                        && pill.bottom() <= pill_clip.bottom() + 0.5
                        && text_rect.left() >= text_clip.left() - 0.5
                        && text_rect.right() <= text_clip.right() + 0.5,
                    "{theme_setting:?}: {source:?} Source pill clipped: pill {pill:?} in {pill_clip:?}, text {text_rect:?} in {text_clip:?}"
                );
                    assert!(
                        shapes.iter().any(|clipped| match &clipped.shape {
                            egui::Shape::Rect(rect) => {
                                rect.rect == pill
                                    && rect.stroke.width == 1.0
                                    && rect.stroke.color == expected.border
                            }
                            _ => false,
                        }),
                        "{theme_setting:?}: {source:?} Source pill needs its toned hairline"
                    );
                }
            }
        }
    }

    #[test]
    fn source_default_width_fits_windows_components_without_truncation() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::THEMES;

        const {
            assert!(SOURCE_MIN >= 118.0, "Source minimum left no breathing room");
            assert!(SOURCE_MAX >= SOURCE_MIN);
        }
        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let mut model = AppListModel::default();
            model.filters.show_windows_features = true;
            model.filters.show_windows_updates = true;
            model.set_apps(vec![
                AppEntry::new("feature", "Feature", AppSource::WindowsFeature),
                AppEntry::new("update", "Update", AppSource::WindowsUpdate),
            ]);
            let shapes = paint_apps_table(theme_setting, &model);
            for (label, source) in [
                ("Windows feature", AppSource::WindowsFeature),
                ("Windows update", AppSource::WindowsUpdate),
            ] {
                let (text_rect, clip) = shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some((text_rect(text), clipped.clip_rect))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{theme_setting:?}: {label:?} pill text missing"));
                let pill = shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        egui::Shape::Rect(rect)
                            if rect.fill == tokens.source_pill(source).fill
                                && rect.stroke.width == 0.0
                                && rect.corner_radius.nw == 9
                                && (rect.rect.height() - 20.0).abs() < 0.01
                                && rect.rect.contains(text_rect.center()) =>
                        {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{theme_setting:?}: {label:?} pill missing"));
                assert!(
                    pill.width() <= SOURCE_MIN + 0.01,
                    "{theme_setting:?}: {label:?} pill {} wider than Source minimum {SOURCE_MIN}",
                    pill.width()
                );
                assert!(
                    text_rect.left() >= pill.left() + 7.5
                        && pill.right() - text_rect.right() >= 7.5,
                    "{theme_setting:?}: {label:?} lacks pill breathing room"
                );
                assert!(
                    pill.left() >= clip.left() - 0.5 && pill.right() <= clip.right() + 0.5,
                    "{theme_setting:?}: {label:?} pill is clipped: {pill:?} in {clip:?}"
                );
            }
        }
    }

    #[test]
    fn certificate_and_quiet_pills_fit_without_clipping_at_960x600() {
        use crate::test_support::THEMES;
        use std::collections::BTreeMap;

        let expected_counts = [
            ("Orphaned", 1),
            ("Signed", 2),
            ("Unsigned", 1),
            ("Unchecked", 1),
            ("Checking…", 1),
            ("Invalid", 1),
            ("Quiet", 3),
            ("Unknown", 1),
            ("Maybe", 1),
            ("Interactive", 1),
        ];
        for theme_setting in THEMES {
            let model = status_pill_model();
            let shapes = paint_apps_table(theme_setting, &model);
            let mut counts = BTreeMap::new();
            for clipped in &shapes {
                let egui::Shape::Text(text) = &clipped.shape else {
                    continue;
                };
                let label = text.galley.text();
                if !expected_counts
                    .iter()
                    .any(|(expected, _)| *expected == label)
                {
                    continue;
                }
                let text_rect = text_rect(text);
                let Some(pill) = shapes.iter().find_map(|candidate| match &candidate.shape {
                    egui::Shape::Rect(rect)
                        if rect.fill != Color32::TRANSPARENT
                            && rect.stroke.width == 0.0
                            && rect.corner_radius.nw == 9
                            && (rect.rect.height() - 20.0).abs() < 0.01
                            && rect.rect.contains(text_rect.center()) =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                }) else {
                    continue;
                };
                *counts.entry(label.to_owned()).or_insert(0) += 1;
                assert!(
                    text_rect.left() >= pill.left() + 7.5
                        && pill.right() - text_rect.right() >= 7.5,
                    "{theme_setting:?}: {label} pill lacks uniform horizontal padding: {text_rect:?} in {pill:?}"
                );
                assert!(
                    pill.left() >= clipped.clip_rect.left() - 0.5
                        && pill.right() <= clipped.clip_rect.right() + 0.5
                        && pill.top() >= clipped.clip_rect.top() - 0.5
                        && pill.bottom() <= clipped.clip_rect.bottom() + 0.5,
                    "{theme_setting:?}: {label} pill is clipped: {pill:?} in {:?}",
                    clipped.clip_rect
                );
                assert!(
                    shapes.iter().any(|candidate| match &candidate.shape {
                        egui::Shape::Rect(rect) => {
                            rect.rect == pill
                                && rect.stroke.width == 1.0
                                && rect.stroke.color != rect.fill
                        }
                        _ => false,
                    }),
                    "{theme_setting:?}: {label} pill is missing its 1px hairline"
                );
            }
            for (label, expected) in expected_counts {
                assert_eq!(
                    counts.get(label).copied().unwrap_or(0),
                    expected,
                    "{theme_setting:?}: wrong number of {label} pills: {counts:?}"
                );
            }
        }
    }

    #[test]
    fn light_status_pill_text_meets_wcag_aa_contrast() {
        use crate::state::settings::ThemeSetting;

        let model = status_pill_model();
        let shapes = paint_apps_table(ThemeSetting::Light, &model);
        let mut checked = 0;
        for clipped in &shapes {
            let egui::Shape::Text(text) = &clipped.shape else {
                continue;
            };
            let text_rect = text_rect(text);
            let Some(fill) = shapes.iter().find_map(|candidate| match &candidate.shape {
                egui::Shape::Rect(rect)
                    if rect.fill != Color32::TRANSPARENT
                        && rect.stroke.width == 0.0
                        && rect.corner_radius.nw == 9
                        && (rect.rect.height() - 20.0).abs() < 0.01
                        && rect.rect.contains(text_rect.center()) =>
                {
                    Some(rect.fill)
                }
                _ => None,
            }) else {
                continue;
            };
            let label = text.galley.text();
            let foreground = text_run_color(text);
            let ratio = contrast_ratio(foreground, fill);
            assert!(
                ratio >= 4.5,
                "Light {label:?} pill contrast {ratio:.2} < 4.5: {foreground:?} on {fill:?}"
            );
            checked += 1;
        }
        assert_eq!(
            checked, 24,
            "expected to check every painted Light status/source and Boot None pill"
        );
    }

    #[test]
    fn visible_columns_is_strictly_nested() {
        let mut previous = visible_columns(400.0, ColumnVisibility::default(), false);
        for width in 401..=1600 {
            let current = visible_columns(width as f32, ColumnVisibility::default(), false);
            assert!(
                current.contains(previous),
                "width {width} lost a column that was visible at {}",
                width - 1
            );
            previous = current;
        }
        assert_eq!(
            visible_columns(1600.0, ColumnVisibility::default(), false),
            TableColumns::all()
        );
    }

    #[test]
    fn minimum_widths_never_exceed_the_table() {
        for width in 400..=1600 {
            let columns = visible_columns(width as f32, ColumnVisibility::default(), false);
            assert!(
                columns.min_width() <= width as f32 + 0.01,
                "width {width}: set needs {:.1}",
                columns.min_width()
            );
        }
    }

    #[test]
    fn narrow_widths_keep_install_date_and_mandatory_columns() {
        for width in [800.0, 850.0, 900.0, 950.0] {
            let columns = visible_columns(width, ColumnVisibility::default(), false);
            assert!(columns.install_date, "Install date hidden at {width}");
            assert!(width >= columns.min_width());
        }
        // Drop order: Version -> Quiet -> Source -> Install date -> Publisher
        // -> Certificate -> Boot. With the wider Source column, 850 keeps
        // Source after Version and Quiet drop; 800 then drops Source too.
        let at_850 = visible_columns(850.0, ColumnVisibility::default(), false);
        assert!(!at_850.version && !at_850.quiet);
        assert!(
            at_850.source
                && at_850.install_date
                && at_850.publisher
                && at_850.certificate
                && at_850.boot
        );
        let at_800 = visible_columns(800.0, ColumnVisibility::default(), false);
        assert!(!at_800.version && !at_800.quiet && !at_800.source);
        assert!(at_800.install_date && at_800.publisher && at_800.boot);
        let at_900 = visible_columns(900.0, ColumnVisibility::default(), false);
        assert!(!at_900.version && !at_900.quiet && at_900.source);
        // User visibility is applied before auto-hide: hidden columns never
        // reappear and do not consume width.
        let user = ColumnVisibility {
            version: false,
            quiet: false,
            boot: false,
            ..ColumnVisibility::default()
        };
        let at_800_user = visible_columns(800.0, user, false);
        assert!(!at_800_user.boot && at_800_user.source && at_800_user.install_date);
        // An inspector-docked budget hides the lowest-priority column earlier.
        let plain = visible_columns(1000.0, ColumnVisibility::default(), false);
        let with_inspector = visible_columns(1000.0, ColumnVisibility::default(), true);
        assert!(
            !plain.version && plain.quiet,
            "1000px plain table drops Version for the wider Source/Boot minimums"
        );
        assert!(
            !with_inspector.version && !with_inspector.quiet,
            "the inspector reserve drops Quiet at 1000px as well"
        );
        // Boot is last to go when all other optional columns are already hidden.
        let only_boot = ColumnVisibility {
            publisher: false,
            version: false,
            install_date: false,
            source: false,
            certificate: false,
            quiet: false,
            boot: true,
        };
        let mut previous = visible_columns(380.0, only_boot, false);
        assert!(
            !previous.boot,
            "Boot auto-hides last once width is too tight"
        );
        for width in 381..=1200 {
            let current = visible_columns(width as f32, only_boot, false);
            assert!(
                current.contains(previous),
                "nested at width {width}: boot={} previous={}",
                current.boot,
                previous.boot
            );
            previous = current;
        }
        assert!(visible_columns(600.0, only_boot, false).boot);
    }

    /// Paints the real table headlessly: the painted sort chevron must appear
    /// for both the left-aligned and the right-aligned (Size) header and no
    /// header label may be cut by its cell.
    #[test]
    fn header_chevron_paints_without_clipping_labels() {
        use crate::state::settings::ThemeSetting;
        use crate::worker::icons::{IconCache, IconRequest};
        use rbu_core::{AppEntry, AppSource};
        use std::sync::mpsc;

        for theme_setting in [ThemeSetting::Light, ThemeSetting::Dark] {
            for sort in [
                crate::state::sort::SortSpec {
                    key: crate::state::sort::SortKey::Name,
                    ascending: true,
                },
                crate::state::sort::SortSpec {
                    key: crate::state::sort::SortKey::Size,
                    ascending: false,
                },
            ] {
                let ctx = egui::Context::default();
                theme::install_fonts(&ctx);
                let mut applied_theme = None;
                let mut applied_dark = None;
                theme::apply(&ctx, theme_setting, &mut applied_theme, &mut applied_dark);

                let mut model = AppListModel::default();
                model.sort = sort.clone();
                model.set_apps(vec![
                    AppEntry::new("a", "Alpha", AppSource::Registry),
                    AppEntry::new("b", "Beta", AppSource::Msi),
                ]);
                let mut icons = IconCache::default();
                let (requests, _service) = mpsc::channel::<IconRequest>();
                let mut actions = Vec::new();
                let mut hover = HoverSync::default();
                let mut chevrons = 0;
                let mut clipped = Vec::new();
                for _ in 0..2 {
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(960.0, 600.0),
                        )),
                        ..Default::default()
                    };
                    let output = ctx.run_ui(input, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                show(
                                    ui,
                                    &model,
                                    &mut icons,
                                    &requests,
                                    None,
                                    false,
                                    default_options(&mut hover),
                                    &mut actions,
                                );
                            });
                    });
                    chevrons = output
                        .shapes
                        .iter()
                        .filter(|clipped_shape| {
                            matches!(&clipped_shape.shape,
                                egui::Shape::Path(path) if path.closed && path.points.len() == 3)
                        })
                        .count();
                    for clipped_shape in &output.shapes {
                        let egui::Shape::Text(text) = &clipped_shape.shape else {
                            continue;
                        };
                        let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                        if rect.right() > clipped_shape.clip_rect.right() + 0.5 {
                            clipped.push(text.galley.text().to_owned());
                        }
                    }
                }
                assert_eq!(
                    chevrons, 1,
                    "{theme_setting:?} painted {chevrons} sort chevrons"
                );
                assert!(
                    clipped.is_empty(),
                    "{theme_setting:?} cut header text: {clipped:?}"
                );
            }
        }
    }

    #[test]
    fn publisher_grows_only_after_minimums_fit() {
        assert_eq!(column_widths(MIN_ALL).publisher, PUBLISHER_MIN);
        assert!(column_widths(1200.0).publisher > PUBLISHER_MIN);
        assert!(column_widths(4000.0).publisher <= 360.0);
        // Weighted caps: Publisher absorbs the largest share, then Version/Source.
        assert_eq!(column_widths(4000.0).publisher, PUBLISHER_MAX);
        assert_eq!(column_widths(4000.0).version, VERSION_MAX);
        assert_eq!(column_widths(4000.0).source, SOURCE_MAX);
    }

    #[test]
    fn dragged_application_column_survives_resize_without_reset() {
        use crate::state::settings::ThemeSetting;
        use crate::worker::icons::{IconCache, IconRequest};
        use rbu_core::{AppEntry, AppSource};
        use std::sync::mpsc;

        fn run(
            ctx: &egui::Context,
            model: &AppListModel,
            icons: &mut IconCache,
            requests: &mpsc::Sender<IconRequest>,
            actions: &mut Vec<RowAction>,
            width: f32,
            events: Vec<egui::Event>,
        ) -> egui::FullOutput {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        let mut hover = HoverSync::default();
                        show(
                            ui,
                            model,
                            icons,
                            requests,
                            None,
                            false,
                            default_options(&mut hover),
                            actions,
                        );
                    });
            })
        }

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        let mut model = AppListModel::default();
        model.set_apps(vec![
            AppEntry::new("a", "Alpha", AppSource::Registry),
            AppEntry::new("b", "Beta", AppSource::Msi),
        ]);
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let mut actions = Vec::new();
        let _ = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            1400.0,
            vec![],
        );
        let output = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            1400.0,
            vec![],
        );

        let header_left = |output: &egui::FullOutput, label: &str| {
            crate::test_support::texts(&output.shapes)
                .into_iter()
                .find(|(text, _)| text == label)
                .map(|(_, rect)| rect.left())
                .unwrap_or_else(|| panic!("the table paints the {label:?} header"))
        };
        let default_width = header_left(&output, "Version") - header_left(&output, "Publisher");
        let version = crate::test_support::texts(&output.shapes)
            .into_iter()
            .find(|(text, _)| text == "Version")
            .map(|(_, rect)| rect)
            .expect("Version header");
        let y = version.center().y;
        let separator = (1..=24)
            .map(|offset| version.left() - offset as f32)
            .find(|&x| {
                let output = run(
                    &ctx,
                    &model,
                    &mut icons,
                    &requests,
                    &mut actions,
                    1400.0,
                    vec![egui::Event::PointerMoved(egui::pos2(x, y))],
                );
                output.platform_output.cursor_icon == egui::CursorIcon::ResizeHorizontal
            })
            .expect("Publisher resize handle");
        let start = egui::pos2(separator, y);
        let end = egui::pos2(start.x + 90.0, y);
        let hovered = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            1400.0,
            vec![egui::Event::PointerMoved(start)],
        );
        assert_eq!(
            hovered.platform_output.cursor_icon,
            egui::CursorIcon::ResizeHorizontal
        );
        let guide = theme::tokens_for(false).accent;
        assert!(
            hovered.shapes.iter().any(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) => {
                    rect.fill == guide
                        && (rect.rect.width() - 2.0).abs() < 0.01
                        && rect.rect.height() > HEADER_HEIGHT
                }
                _ => false,
            }),
            "hovering a divider must paint the crisp vertical guide"
        );
        let _ = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            1400.0,
            vec![egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let _ = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            1400.0,
            vec![egui::Event::PointerMoved(end)],
        );
        let _ = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            1400.0,
            vec![egui::Event::PointerMoved(end)],
        );
        let _ = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            1400.0,
            vec![egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let _ = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            1400.0,
            vec![],
        );
        let dragged = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            1400.0,
            vec![],
        );
        let dragged_width = header_left(&dragged, "Version") - header_left(&dragged, "Publisher");
        assert!(
            dragged_width > default_width + 40.0,
            "Publisher should follow the drag: {default_width:.1} -> {dragged_width:.1}"
        );
        let install_before = header_left(&output, "Source") - header_left(&output, "Install date");
        let install_after = header_left(&dragged, "Source") - header_left(&dragged, "Install date");
        let certificate_before =
            header_left(&output, "Quiet") - header_left(&output, "Certificate");
        let certificate_after =
            header_left(&dragged, "Quiet") - header_left(&dragged, "Certificate");
        assert!(
            (install_after - install_before).abs() <= 0.75 && install_after >= INSTALL_DATE_MIN,
            "Publisher drag crushed Install date: {install_before:.1} -> {install_after:.1}"
        );
        assert!(
            (certificate_after - certificate_before).abs() <= 0.75
                && certificate_after >= CERTIFICATE_MIN,
            "Publisher drag shifted Certificate: {certificate_before:.1} -> {certificate_after:.1}"
        );

        let _ = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            1200.0,
            vec![],
        );
        let narrower = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            1200.0,
            vec![],
        );
        // The narrower viewport auto-hides Version instead of resetting the
        // dragged Publisher width; whichever header follows Publisher proves it.
        let labels = crate::test_support::texts(&narrower.shapes);
        let next_label = if labels.iter().any(|(label, _)| label == "Version") {
            "Version"
        } else {
            "Size"
        };
        let preserved = header_left(&narrower, next_label) - header_left(&narrower, "Publisher");
        let fresh_1200 = column_widths(1200.0).publisher + COLUMN_GAP;
        assert!(
            preserved > fresh_1200 + 30.0,
            "window resize reset the dragged Publisher column: fresh@1200={fresh_1200:.1}, dragged={dragged_width:.1}, preserved={preserved:.1}"
        );

        let _ = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            960.0,
            vec![],
        );
        let narrow = run(
            &ctx,
            &model,
            &mut icons,
            &requests,
            &mut actions,
            960.0,
            vec![],
        );
        let panel_right = 960.0 - 12.0;
        let mut escaped = Vec::new();
        let mut clipped = Vec::new();
        for shape in &narrow.shapes {
            let egui::Shape::Text(text) = &shape.shape else {
                continue;
            };
            let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
            let label = text.galley.text().to_owned();
            if rect.right() > panel_right + 0.5 && shape.clip_rect.right() > panel_right + 0.5 {
                escaped.push(label.clone());
            }
            if rect.right() > shape.clip_rect.right() + 0.5 {
                clipped.push(label);
            }
        }
        assert!(escaped.is_empty(), "{escaped:?}");
        assert!(clipped.is_empty(), "{clipped:?}");
        assert!(
            crate::test_support::texts(&narrow.shapes)
                .iter()
                .any(|(label, _)| label == "Name"),
            "Name must survive the narrowed table"
        );
    }

    #[test]
    fn hidden_table_drag_resizes_source_without_crushing_metadata() {
        use crate::state::settings::ThemeSetting;
        use rbu_core::{AppEntry, AppSource};
        use std::sync::mpsc;

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let mut model = AppListModel::default();
        model.set_apps(vec![
            AppEntry::new("a", "Alpha", AppSource::Registry),
            AppEntry::new("b", "Beta", AppSource::Msi),
        ]);
        let hidden: Vec<String> = model.apps.iter().map(|app| app.id.clone()).collect();
        model.hide_apps(&hidden);
        model.show_hidden = true;
        model.recompute();
        assert_eq!(model.visible_count(), 2);

        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let mut actions = Vec::new();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 1.0;
            run_apps_frame(
                &ctx,
                &model,
                &mut icons,
                &requests,
                &mut actions,
                1400.0,
                time,
                events,
            )
        };
        let _ = frame(Vec::new());
        let output = frame(Vec::new());
        let header_left = |output: &egui::FullOutput, label: &str| {
            crate::test_support::texts(&output.shapes)
                .into_iter()
                .find(|(text, _)| text == label)
                .map(|(_, rect)| rect.left())
                .unwrap_or_else(|| panic!("the hidden table paints {label:?}"))
        };
        let y = crate::test_support::texts(&output.shapes)
            .into_iter()
            .find(|(text, _)| text == "Source")
            .expect("Source header")
            .1
            .center()
            .y;
        let certificate = header_left(&output, "Certificate");
        let separator = (1..=24)
            .map(|offset| certificate - offset as f32)
            .find(|&x| {
                frame(vec![egui::Event::PointerMoved(egui::pos2(x, y))])
                    .platform_output
                    .cursor_icon
                    == egui::CursorIcon::ResizeHorizontal
            })
            .expect("Hidden Source resize handle");
        let before_source = certificate - header_left(&output, "Source");
        let before_install = header_left(&output, "Source") - header_left(&output, "Install date");
        let before_cert = header_left(&output, "Quiet") - certificate;

        let start = egui::pos2(separator, y);
        let end = egui::pos2(start.x + 50.0, y);
        let _ = frame(vec![egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        let _ = frame(vec![egui::Event::PointerMoved(end)]);
        let _ = frame(vec![egui::Event::PointerMoved(end)]);
        let _ = frame(vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let _ = frame(Vec::new());
        let dragged = frame(Vec::new());

        let certificate_after = header_left(&dragged, "Certificate");
        let after_source = certificate_after - header_left(&dragged, "Source");
        let after_install = header_left(&dragged, "Source") - header_left(&dragged, "Install date");
        let after_cert = header_left(&dragged, "Quiet") - certificate_after;
        assert!(
            after_source > before_source + 35.0,
            "Hidden Source did not follow the drag: {before_source:.1} -> {after_source:.1}"
        );
        assert!(
            (after_install - before_install).abs() <= 0.75 && after_install >= INSTALL_DATE_MIN,
            "Hidden Source drag crushed Install date: {before_install:.1} -> {after_install:.1}"
        );
        assert!(
            (after_cert - before_cert).abs() <= 0.75 && after_cert >= CERTIFICATE_MIN,
            "Hidden Source drag shifted Certificate: {before_cert:.1} -> {after_cert:.1}"
        );
    }

    #[test]
    fn divider_double_click_resets_only_the_resized_column() {
        use crate::state::settings::ThemeSetting;
        use rbu_core::{AppEntry, AppSource};
        use std::sync::mpsc;

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let mut model = AppListModel::default();
        model.set_apps(vec![
            AppEntry::new("a", "Alpha", AppSource::Registry),
            AppEntry::new("b", "Beta", AppSource::Msi),
        ]);
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let mut actions = Vec::new();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.05;
            run_apps_frame(
                &ctx,
                &model,
                &mut icons,
                &requests,
                &mut actions,
                1400.0,
                time,
                events,
            )
        };
        let _ = frame(Vec::new());
        let output = frame(Vec::new());
        let header_left = |output: &egui::FullOutput, label: &str| {
            crate::test_support::texts(&output.shapes)
                .into_iter()
                .find(|(text, _)| text == label)
                .map(|(_, rect)| rect.left())
                .unwrap_or_else(|| panic!("the table paints {label:?}"))
        };
        let default_width = header_left(&output, "Version") - header_left(&output, "Publisher");
        let y = crate::test_support::texts(&output.shapes)
            .into_iter()
            .find(|(text, _)| text == "Version")
            .expect("Version header")
            .1
            .center()
            .y;
        let version_left = header_left(&output, "Version");
        let separator = (1..=24)
            .map(|offset| version_left - offset as f32)
            .find(|&x| {
                frame(vec![egui::Event::PointerMoved(egui::pos2(x, y))])
                    .platform_output
                    .cursor_icon
                    == egui::CursorIcon::ResizeHorizontal
            })
            .expect("Publisher resize handle");
        let start = egui::pos2(separator, y);
        let end = egui::pos2(start.x + 60.0, y);
        let _ = frame(vec![egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        let _ = frame(vec![egui::Event::PointerMoved(end)]);
        let _ = frame(vec![egui::Event::PointerMoved(end)]);
        let _ = frame(vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let _ = frame(Vec::new());
        let dragged = frame(Vec::new());
        let dragged_width = header_left(&dragged, "Version") - header_left(&dragged, "Publisher");
        assert!(
            dragged_width > default_width + 40.0,
            "Publisher did not resize before reset: {default_width:.1} -> {dragged_width:.1}"
        );

        let version_left = header_left(&dragged, "Version");
        let reset_x = (1..=24)
            .map(|offset| version_left - offset as f32)
            .find(|&x| {
                frame(vec![egui::Event::PointerMoved(egui::pos2(x, y))])
                    .platform_output
                    .cursor_icon
                    == egui::CursorIcon::ResizeHorizontal
            })
            .expect("resized Publisher handle");
        let reset_at = egui::pos2(reset_x, y);
        let _ = frame(vec![egui::Event::PointerMoved(reset_at)]);
        for _ in 0..2 {
            let _ = frame(vec![egui::Event::PointerButton {
                pos: reset_at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }]);
            let _ = frame(vec![egui::Event::PointerButton {
                pos: reset_at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        let _ = frame(Vec::new());
        let reset = frame(Vec::new());
        let reset_width = header_left(&reset, "Version") - header_left(&reset, "Publisher");
        assert!(
            (reset_width - default_width).abs() <= 1.5,
            "double-click did not reset Publisher: default={default_width:.1}, reset={reset_width:.1}"
        );
    }

    /// Painted-geometry guard for the table spacing polish: pills stay compact
    /// instead of inheriting the 34px row, the checkbox clears the card edge and
    /// shares one x between header and body, and Size keeps its right gutter.
    #[test]
    fn polish_spacing_holds_in_painted_table() {
        use crate::state::settings::ThemeSetting;
        use crate::state::view_model::format_size;
        use crate::worker::icons::{IconCache, IconRequest};
        use std::sync::mpsc;

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );

        let mut app = AppEntry::new("a", "Alpha", AppSource::Registry);
        app.estimated_size_bytes = Some(132_276_000);
        app.install_date = Some(
            time::Date::from_calendar_date(2026, time::Month::November, 13).expect("valid date"),
        );
        app.certificate_status = CertificateStatus::Unsigned;
        app.quiet_support = QuietSupport::Uncertain;
        let mut model = AppListModel::default();
        model.set_apps(vec![app]);
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let mut actions = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(960.0, 600.0),
            )),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    let mut hover = HoverSync::default();
                    show(
                        ui,
                        &model,
                        &mut icons,
                        &requests,
                        None,
                        false,
                        default_options(&mut hover),
                        &mut actions,
                    );
                });
        });

        let mut header_band = None;
        let mut pills = Vec::new();
        let mut checkboxes = Vec::new();
        let mut size_header = None;
        let mut size_text = None;
        let mut size_cell = None;
        for shape in &output.shapes {
            match &shape.shape {
                egui::Shape::Rect(rect) => {
                    if rect.corner_radius.nw == 7 {
                        header_band = Some(rect.rect);
                    } else if rect.corner_radius.nw == 9 {
                        pills.push(rect.rect);
                    } else if rect.corner_radius.nw == 4 && rect.rect.width() == 16.0 {
                        checkboxes.push(rect.rect);
                    }
                }
                egui::Shape::Text(text) => {
                    if text.galley.text() == "Size" {
                        size_header = Some(egui::Rect::from_min_size(text.pos, text.galley.size()));
                    } else if text.galley.text() == format!("~{}", format_size(Some(132_276_000))) {
                        size_text = Some(egui::Rect::from_min_size(text.pos, text.galley.size()));
                        size_cell = Some(shape.clip_rect);
                    }
                }
                _ => {}
            }
        }

        let header_band = header_band.expect("header band was painted");
        // Four pills (Unsigned, Maybe, the Registry Source pill, and the
        // neutral Boot None pill), each painted as a fill plus an inside stroke.
        assert_eq!(
            pills.len(),
            8,
            "expected the Unsigned, Maybe, and Source pills"
        );
        for pill in &pills {
            assert!(
                (pill.height() - 20.0).abs() <= 0.01,
                "badge height {} is not compact",
                pill.height()
            );
        }
        assert_eq!(
            checkboxes.len(),
            4,
            "header and row checkbox fill + stroke expected"
        );
        let checkbox_x = checkboxes[0].left();
        for checkbox in &checkboxes {
            assert!(
                (checkbox.left() - checkbox_x).abs() <= 0.01,
                "checkbox column drifted: {checkboxes:?}"
            );
        }
        assert!(
            checkbox_x - header_band.left() >= 10.0,
            "checkbox hugs the card border: {checkbox_x} vs {}",
            header_band.left()
        );
        let row_center = header_band.bottom() + ROW_HEIGHT / 2.0;
        for pill in &pills {
            assert!(
                (pill.center().y - row_center).abs() <= 0.01,
                "badge is not vertically centered in the row: {} vs {row_center}",
                pill.center().y
            );
        }
        let size_text = size_text.expect("size text was painted");
        let size_cell = size_cell.expect("size cell clip was painted");
        let gutter = size_cell.right() - size_text.right();
        assert!(
            (gutter - SIZE_GUTTER).abs() <= 0.6,
            "size gutter {gutter} != {SIZE_GUTTER}"
        );
        let size_header = size_header.expect("Size header was painted");
        assert!(
            (size_header.right() - size_text.right()).abs() <= 0.6,
            "Size header and body right edges disagree: {} vs {}",
            size_header.right(),
            size_text.right()
        );
    }

    #[test]
    fn classic_row_tint_paints_status_wash_only_when_enabled() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::{paint, rects_with_radius, THEMES};
        use crate::worker::icons::{IconCache, IconRequest};
        use rbu_core::CertificateStatus;
        use std::sync::mpsc;

        for theme_setting in THEMES {
            let mut unsigned = AppEntry::new("alpha", "Alpha", AppSource::Registry);
            unsigned.certificate_status = CertificateStatus::Unsigned;
            unsigned.uninstall_string = Some("unins000.exe".to_owned());
            unsigned.publisher = Some("Acme Corp".to_owned());
            unsigned.estimated_size_bytes = Some(1_048_576);
            let mut model = AppListModel::default();
            model.set_apps(vec![unsigned]);
            let size_text = model.size_text(0).to_owned();
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let mut icons = IconCache::default();
            let (requests, _service) = mpsc::channel::<IconRequest>();
            let mut render = |tint: bool| {
                let mut actions = Vec::new();
                paint(960.0, 600.0, theme_setting, |ui| {
                    let mut hover = HoverSync::default();
                    let mut options = default_options(&mut hover);
                    options.classic_row_tint = tint;
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            show(
                                ui,
                                &model,
                                &mut icons,
                                &requests,
                                None,
                                false,
                                options,
                                &mut actions,
                            );
                        });
                })
            };
            let visible_wash = |shapes: &[egui::epaint::ClippedShape]| {
                shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        egui::epaint::Shape::Rect(rect)
                            if rect.fill == tokens.warning_soft && rect.rect.height() >= 30.0 =>
                        {
                            Some(rect.rect.intersect(clipped.clip_rect))
                        }
                        _ => None,
                    })
                    .filter(|rect| rect.is_positive())
                    .collect::<Vec<_>>()
            };
            let plain = render(false);
            let tinted = render(true);
            assert!(
                visible_wash(&plain).is_empty(),
                "{theme_setting:?}: default must stay untinted"
            );
            let tinted_wash = visible_wash(&tinted);
            assert!(
                !tinted_wash.is_empty(),
                "{theme_setting:?}: classic tint wash missing"
            );
            for label in ["Alpha", "Acme Corp", size_text.as_str()] {
                let cell = tinted
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        egui::epaint::Shape::Text(text) if text.galley.text() == label => {
                            Some(clipped.clip_rect)
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{theme_setting:?}: {label} cell was not painted"));
                assert!(
                    tinted_wash.iter().any(|wash| {
                        wash.contains(cell.center())
                            && wash.intersect(cell).width() >= cell.width() * 0.9
                    }),
                    "{theme_setting:?}: {label} cell {cell:?} did not receive the row wash {tinted_wash:?}"
                );
            }
            assert!(!rects_with_radius(&tinted, 8).is_empty());
        }
    }

    #[test]
    fn grouped_table_paints_headers_and_click_toggles_collapse() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::texts;
        use crate::worker::icons::{IconCache, IconRequest};
        use std::sync::mpsc;

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        let mut model = AppListModel::default();
        let mut alpha = AppEntry::new("alpha", "Alpha", AppSource::Registry);
        alpha.estimated_size_bytes = Some(1024);
        let mut beta = AppEntry::new("beta", "Beta", AppSource::Registry);
        beta.estimated_size_bytes = Some(2048);
        let gamma = AppEntry::new("gamma", "Gamma", AppSource::Msi);
        model.set_apps(vec![alpha, beta, gamma]);
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let mut actions = Vec::new();
        let mut hover = HoverSync::default();
        let no_groups = BTreeSet::new();
        let mut run = |events: Vec<egui::Event>,
                       actions: &mut Vec<RowAction>,
                       hover: &mut HoverSync,
                       collapsed: &BTreeSet<String>|
         -> egui::FullOutput {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(960.0, 600.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        show(
                            ui,
                            &model,
                            &mut icons,
                            &requests,
                            None,
                            false,
                            TableOptions {
                                group_by: GroupBy::Source,
                                collapsed_groups: collapsed,
                                column_visibility: ColumnVisibility::default(),
                                inspector_open: false,
                                hover_sync: hover,
                                classic_row_tint: false,
                                flat_rows: None,
                            },
                            actions,
                        );
                    });
            })
        };

        let first = run(Vec::new(), &mut actions, &mut hover, &no_groups);
        let painted = texts(&first.shapes);
        for expected in [
            "Registry",
            "2 apps · 3.0 KB",
            "MSI",
            "1 app",
            "Alpha",
            "Beta",
            "Gamma",
            "~1.0 KB",
            "~2.0 KB",
        ] {
            assert!(
                painted.iter().any(|(text, _)| text == expected),
                "grouped table did not paint {expected:?}: {:?}",
                painted.iter().map(|(text, _)| text).collect::<Vec<_>>()
            );
        }

        // Right now the group header is a non-selectable row: its label spans the
        // first column area, and clicking it reports only the collapse action.
        let header_center = painted
            .iter()
            .find(|(text, _)| text == "Registry")
            .map(|(_, rect)| rect.center())
            .expect("Registry group header painted");
        let click_frames = vec![
            (vec![egui::Event::PointerMoved(header_center)]),
            vec![egui::Event::PointerButton {
                pos: header_center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerButton {
                pos: header_center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ];
        for events in click_frames {
            let _ = run(events, &mut actions, &mut hover, &no_groups);
        }
        assert_eq!(
            actions.len(),
            1,
            "group header click emitted unexpected actions"
        );
        assert!(matches!(
            &actions[0],
            RowAction::ToggleGroupCollapsed(key) if key == "source:registry"
        ));
        actions.clear();

        // Collapsed rendering keeps the header and hides only that group's apps.
        let mut collapsed = BTreeSet::new();
        collapsed.insert("source:registry".to_owned());
        let after = run(Vec::new(), &mut actions, &mut hover, &collapsed);
        let painted = texts(&after.shapes);
        let labels: Vec<&str> = painted.iter().map(|(text, _)| text.as_str()).collect();
        assert!(labels.contains(&"Registry"));
        assert!(labels.contains(&"Gamma"));
        assert!(!labels.contains(&"Alpha") && !labels.contains(&"Beta"));
        assert!(actions.is_empty());
    }

    #[test]
    fn grouped_scroll_requests_use_the_flattened_row_index_for_every_alignment() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::texts;
        use crate::worker::icons::{IconCache, IconRequest};
        use std::sync::mpsc;

        // 40 distinct publishers: flat rows = 40 headers + 39 visible apps
        // (Vendor 00 is collapsed). Leaf index 38 of "id-39" is far from its
        // flattened index 78; using the wrong one would miss the target.
        let mut model = AppListModel::default();
        model.set_apps(
            (0..40)
                .map(|index| {
                    let mut app = AppEntry::new(
                        format!("id-{index:02}"),
                        format!("Anchor {index:02}"),
                        AppSource::Registry,
                    );
                    app.publisher = Some(format!("Vendor {index:02}"));
                    app
                })
                .collect(),
        );
        let collapsed = BTreeSet::from(["publisher:vendor 00".to_owned()]);

        for request in [
            ScrollRequest::centered("id-39"),
            ScrollRequest::minimal("id-39"),
        ] {
            let ctx = egui::Context::default();
            theme::install_fonts(&ctx);
            let mut applied_theme = None;
            let mut applied_dark = None;
            theme::apply(
                &ctx,
                ThemeSetting::Light,
                &mut applied_theme,
                &mut applied_dark,
            );
            let mut icons = IconCache::default();
            let (requests, _service) = mpsc::channel::<IconRequest>();
            let mut actions = Vec::new();
            let mut hover = HoverSync::default();
            let mut run = |time: f64, scroll: Option<&ScrollRequest>| -> egui::FullOutput {
                let input = egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 600.0),
                    )),
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            show(
                                ui,
                                &model,
                                &mut icons,
                                &requests,
                                scroll,
                                false,
                                TableOptions {
                                    group_by: GroupBy::Publisher,
                                    collapsed_groups: &collapsed,
                                    column_visibility: ColumnVisibility::default(),
                                    inspector_open: false,
                                    hover_sync: &mut hover,
                                    classic_row_tint: false,
                                    flat_rows: None,
                                },
                                &mut actions,
                            );
                        });
                })
            };
            let _ = run(1.0, Some(&request));
            // The request is one-shot (views.rs clears it after the same frame);
            // the second frame (past the smooth-scroll animation) verifies the
            // resulting scroll position persists.
            let mut after = run(1.1, None);
            for t in [1.2, 1.4, 2.0] {
                after = run(t, None);
            }
            let painted = texts(&after.shapes);
            let target = painted
                .iter()
                .find(|(text, _)| text == "Anchor 39")
                .unwrap_or_else(|| {
                    panic!(
                        "{:?} scroll missed the flattened target row: {:?}",
                        request.align,
                        painted.iter().map(|(text, _)| text).collect::<Vec<_>>()
                    )
                });
            assert!(
                target.1.top() >= 0.0 && target.1.bottom() <= 600.0,
                "{:?} scrolled the target outside the viewport: {:?}",
                request.align,
                target.1
            );
            assert!(actions.is_empty());
        }

        // A request for an app inside a collapsed group is a no-op, never a
        // stale header-index scroll or a panic.
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let mut actions = Vec::new();
        let mut hover = HoverSync::default();
        let request = ScrollRequest::centered("id-00");
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(960.0, 600.0),
            )),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    show(
                        ui,
                        &model,
                        &mut icons,
                        &requests,
                        Some(&request),
                        false,
                        TableOptions {
                            group_by: GroupBy::Publisher,
                            collapsed_groups: &collapsed,
                            column_visibility: ColumnVisibility::default(),
                            inspector_open: false,
                            hover_sync: &mut hover,
                            classic_row_tint: false,
                            flat_rows: None,
                        },
                        &mut actions,
                    );
                });
        });
        let painted = texts(&output.shapes);
        assert!(painted.iter().any(|(text, _)| text == "Vendor 00"));
        assert!(!painted.iter().any(|(text, _)| text == "Anchor 00"));
    }

    #[test]
    fn hover_sync_reports_the_hovered_row_and_clears_on_leave() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::texts;
        use crate::worker::icons::{IconCache, IconRequest};
        use std::sync::mpsc;

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        let mut model = AppListModel::default();
        model.set_apps(vec![
            AppEntry::new("alpha", "Alpha", AppSource::Registry),
            AppEntry::new("beta", "Beta", AppSource::Msi),
        ]);
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let mut actions = Vec::new();
        let mut hover = HoverSync::default();
        let mut run =
            |time: f64, events: Vec<egui::Event>, hover: &mut HoverSync| -> egui::FullOutput {
                let input = egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 600.0),
                    )),
                    events,
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            show(
                                ui,
                                &model,
                                &mut icons,
                                &requests,
                                None,
                                false,
                                default_options(hover),
                                &mut actions,
                            );
                        });
                })
            };
        let repaint_delay =
            |out: &egui::FullOutput| out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;

        let first = run(0.0, Vec::new(), &mut hover);
        assert_eq!(hover.table, None, "no pointer over a row yet");
        let alpha_center = texts(&first.shapes)
            .into_iter()
            .find(|(text, _)| text == "Alpha")
            .map(|(_, rect)| rect.center())
            .expect("Alpha row painted");
        let _ = run(
            0.1,
            vec![egui::Event::PointerMoved(alpha_center)],
            &mut hover,
        );
        assert_eq!(hover.table.as_deref(), Some("alpha"));
        // Stationary pointer: once the 80ms hover wash settles, no repaint is
        // requested even though HoverSync keeps reporting the hovered row.
        let _ = run(0.12, Vec::new(), &mut hover);
        let settled = run(0.3, Vec::new(), &mut hover);
        assert_eq!(hover.table.as_deref(), Some("alpha"));
        assert!(
            !repaint_delay(&settled).is_zero(),
            "stationary row hover must not spin the repaint loop: {:?}",
            repaint_delay(&settled)
        );
        // Moving the pointer away (outside the table) clears the hand-off.
        let _ = run(
            0.4,
            vec![egui::Event::PointerMoved(egui::pos2(2.0, 2.0))],
            &mut hover,
        );
        assert_eq!(hover.table, None);
        let mut after_leave = run(0.42, Vec::new(), &mut hover);
        for step in 1..=10 {
            after_leave = run(0.42 + step as f64 * 0.017, Vec::new(), &mut hover);
        }
        assert_eq!(hover.table, None);
        assert!(
            !repaint_delay(&after_leave).is_zero(),
            "clearing the hover hand-off must settle too: {:?}",
            repaint_delay(&after_leave)
        );
    }

    #[test]
    fn boot_column_is_present_by_default_and_obeys_the_visibility_toggle() {
        use crate::state::settings::ThemeSetting;
        use crate::state::startup::{StartupLinkIndex, StartupPresence};
        use crate::test_support::{paint, texts};
        use crate::worker::icons::{IconCache, IconRequest};
        use std::path::PathBuf;
        use std::sync::mpsc;

        let mut model = AppListModel::default();
        let mut apps = vec![
            AppEntry::new("alpha", "Alpha", AppSource::Registry),
            AppEntry::new("beta", "Beta", AppSource::Msi),
            AppEntry::new("gamma", "Gamma", AppSource::Msi),
        ];
        for app in &mut apps {
            app.install_location = Some(PathBuf::from(format!(r"C:\Apps\{}", app.id)));
        }
        model.set_apps(apps);
        let entries = vec![
            rbu_core::StartupEntry::new(
                "Alpha",
                r"C:\Apps\alpha\alpha.exe",
                rbu_core::StartupSource::Run,
                rbu_core::StartupScope::User,
                true,
                "run:alpha",
            ),
            rbu_core::StartupEntry::new(
                "Beta",
                r"C:\Apps\beta\beta.exe",
                rbu_core::StartupSource::Run,
                rbu_core::StartupScope::User,
                false,
                "run:beta",
            ),
        ];
        model.set_startup_links(StartupLinkIndex::build(&entries, model.install_owners()));
        assert_eq!(model.startup_presence("alpha"), StartupPresence::Enabled(1));
        assert_eq!(model.startup_presence("gamma"), StartupPresence::None);

        let mut visible_texts = Vec::new();
        for (visibility, expect_boot) in [
            (ColumnVisibility::default(), true),
            (
                ColumnVisibility {
                    boot: false,
                    ..ColumnVisibility::default()
                },
                false,
            ),
        ] {
            let shapes = paint(1280.0, 600.0, ThemeSetting::Light, |ui| {
                let mut icons = IconCache::default();
                let (requests, _service) = mpsc::channel::<IconRequest>();
                let mut actions = Vec::new();
                let mut hover = HoverSync::default();
                show(
                    ui,
                    &model,
                    &mut icons,
                    &requests,
                    None,
                    false,
                    TableOptions {
                        group_by: GroupBy::None,
                        collapsed_groups: &NO_GROUPS,
                        column_visibility: visibility,
                        inspector_open: false,
                        hover_sync: &mut hover,
                        classic_row_tint: false,
                        flat_rows: None,
                    },
                    &mut actions,
                );
                assert!(actions.is_empty());
            });
            let painted = texts(&shapes);
            let has_boot = painted.iter().any(|(text, _)| text == "Boot");
            assert_eq!(
                has_boot, expect_boot,
                "Boot header visibility mismatch for {visibility:?}"
            );
            visible_texts.push(
                painted
                    .iter()
                    .map(|(text, _)| text.clone())
                    .collect::<Vec<_>>(),
            );
        }
        assert!(visible_texts[0].iter().any(|text| text == "Boot"));
    }

    #[test]
    fn header_right_click_opens_column_chooser_and_toggling_boot_emits_visibility() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::texts;
        use crate::worker::icons::{IconCache, IconRequest};
        use std::sync::mpsc;

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        let mut model = AppListModel::default();
        model.set_apps(vec![
            AppEntry::new("alpha", "Alpha", AppSource::Registry),
            AppEntry::new("beta", "Beta", AppSource::Msi),
        ]);
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let mut actions = Vec::new();
        let mut hover = HoverSync::default();
        let mut run =
            |events: Vec<egui::Event>, actions: &mut Vec<RowAction>| -> egui::FullOutput {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 600.0),
                    )),
                    events,
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            show(
                                ui,
                                &model,
                                &mut icons,
                                &requests,
                                None,
                                false,
                                TableOptions {
                                    group_by: GroupBy::None,
                                    collapsed_groups: &NO_GROUPS,
                                    column_visibility: ColumnVisibility::default(),
                                    inspector_open: false,
                                    hover_sync: &mut hover,
                                    classic_row_tint: false,
                                    flat_rows: None,
                                },
                                actions,
                            );
                        });
                })
            };

        let first = run(Vec::new(), &mut actions);
        let name_header = texts(&first.shapes)
            .into_iter()
            .find(|(text, _)| text == "Name")
            .map(|(_, rect)| rect)
            .expect("Name header painted");
        let name_center = name_header.center();
        // Right-click directly on the "Name" sort label: the raw band
        // hit-test must still open the chooser when a child button claims it.
        let band_point = name_center;
        let _ = run(vec![egui::Event::PointerMoved(band_point)], &mut actions);
        for pressed in [true, false] {
            let _ = run(
                vec![egui::Event::PointerButton {
                    pos: band_point,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
                &mut actions,
            );
        }
        let opened = run(Vec::new(), &mut actions);
        let popup_texts = texts(&opened.shapes);
        assert!(
            popup_texts.iter().any(|(text, _)| text == "Columns"),
            "column chooser popup did not open: {:?}",
            popup_texts.iter().map(|(text, _)| text).collect::<Vec<_>>()
        );
        assert!(popup_texts.iter().any(|(text, _)| text == "Reset columns"));
        let boot_center = popup_texts
            .iter()
            .filter(|(text, rect)| text == "Boot" && rect.center().y > name_center.y + 16.0)
            .map(|(_, rect)| rect.center())
            .next()
            .expect("Boot checkbox label inside the chooser");
        let _ = run(vec![egui::Event::PointerMoved(boot_center)], &mut actions);
        for pressed in [true, false] {
            let _ = run(
                vec![egui::Event::PointerButton {
                    pos: boot_center,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
                &mut actions,
            );
        }
        let _ = run(Vec::new(), &mut actions);
        assert!(
            actions.iter().any(|action| matches!(
                action,
                RowAction::SetColumnVisibility(visibility)
                    if !visibility.boot && visibility.publisher && visibility.certificate
            )),
            "toggling Boot should emit the updated ColumnVisibility"
        );
    }
}

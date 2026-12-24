//! Collapsible, resizable left sidebar for the Applications and non-empty
//! Hidden views. Search, visibility, quick filters, grouped sources with live
//! counts, and the status legend live here; the centre toolbar is actions only.

use egui::{
    Align, CornerRadius, Id, Label, Layout, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, Ui,
    Vec2, WidgetInfo, WidgetType,
};
use rbu_core::util::format_bytes;
use rbu_core::AppSource;

use crate::state::filters::{AppTag, Filters, SOURCE_FILTERS};
use crate::state::search_query::{SearchField, SearchMode};
use crate::state::settings::{SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN};
use crate::state::sort::source_label;
use crate::state::table_prefs::GroupBy;
use crate::state::view_model::AppListModel;
use crate::theme;
use crate::ui::{chip_toned, fluent_checkbox_row, ghost_button, pill_button, tag_tone, Tone};

pub const SIDEBAR_ANIM_ID: &str = "rbu.sidebar.width";
pub const SIDEBAR_COLLAPSE_ANIM_ID: &str = "rbu.sidebar.collapse";
pub const SIDEBAR_WIDTH: f32 = SIDEBAR_WIDTH_DEFAULT;
pub const SIDEBAR_ANIMATION_SECONDS: f32 = 0.16;
const SIDEBAR_PAD_X: i8 = 12;
const SIDEBAR_PAD_Y: i8 = 10;
/// Space kept clear of the floating scrollbar inside the scroll viewport.
const SIDEBAR_SCROLL_GUTTER: f32 = 14.0;

/// What the sidebar asked the app to persist after this frame.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidebarOutput {
    /// Visibility, quick-filter, source, or search state changed.
    pub filters_changed: bool,
    /// The user resized the sidebar splitter; persist the new width.
    pub layout_changed: bool,
    /// The user picked a different Applications table grouping mode.
    pub group_by_changed: bool,
}

const SOURCE_GROUPS: [(&str, &[AppSource]); 4] = [
    (
        "Desktop & Package Managers",
        &[
            AppSource::Registry,
            AppSource::Msi,
            AppSource::Winget,
            AppSource::Scoop,
            AppSource::Chocolatey,
        ],
    ),
    (
        "Store & Game Launchers",
        &[
            AppSource::AppX,
            AppSource::Steam,
            AppSource::Epic,
            AppSource::Gog,
            AppSource::Ea,
            AppSource::Ubisoft,
        ],
    ),
    ("Orphaned", &[AppSource::Orphaned]),
    (
        "System Components",
        &[AppSource::WindowsFeature, AppSource::WindowsUpdate],
    ),
];

const SEARCH_FIELDS: [(SearchField, &str); 5] = [
    (SearchField::Any, "Any field"),
    (SearchField::Name, "Name"),
    (SearchField::Publisher, "Publisher"),
    (SearchField::Path, "Path"),
    (SearchField::Registry, "Registry"),
];

const SEARCH_MODES: [(SearchMode, &str); 3] = [
    (SearchMode::Contains, "Contains"),
    (SearchMode::Exact, "Exact"),
    (SearchMode::Regex, "Regex"),
];

pub(crate) fn section_title(ui: &mut Ui, text: &str) {
    let tokens = *theme::tokens(ui);
    ui.add_space(8.0);
    ui.label(
        RichText::new(text)
            .size(11.0)
            .color(tokens.text_faint)
            .strong(),
    );
    ui.add_space(2.0);
}

fn checkbox_row(ui: &mut Ui, checked: bool, label: &str, tooltip: &str) -> bool {
    fluent_checkbox_row(ui, checked, label, true)
        .on_hover_text(tooltip)
        .clicked()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn source_row_colors(
    ui: &mut Ui,
    label: &str,
    active_colors: theme::PillColors,
    included: bool,
    filter_active: bool,
    only_active: bool,
    count: usize,
    toggle_tooltip: &str,
    excluded_tooltip: &str,
    only_tooltip: &str,
    count_tooltip: &str,
) -> (bool, bool) {
    let tokens = *theme::tokens(ui);
    let selected = filter_active && included;
    let colors = if !included {
        theme::PillColors {
            fill: tokens.surface_subtle,
            border: tokens.border,
            text: tokens.text_muted,
        }
    } else if selected {
        theme::PillColors {
            border: tokens.accent,
            ..active_colors
        }
    } else {
        active_colors
    };
    let tooltip = if !included {
        excluded_tooltip
    } else {
        toggle_tooltip
    };
    let row_width = ui.available_width();
    let mut toggled = false;
    let mut only = false;
    let frame = egui::Frame::new()
        .fill(if selected {
            tokens.selection
        } else {
            egui::Color32::TRANSPARENT
        })
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(2, 0));
    let row = frame.show(ui, |ui| {
        ui.set_min_width((row_width - 4.0).max(0.0));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if pill_button(ui, label, colors, selected, tooltip).clicked() {
                toggled = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let only_response = if only_active {
                    let active = theme::PillColors {
                        fill: tokens.accent_soft,
                        border: tokens.accent_border,
                        text: tokens.accent_text,
                    };
                    pill_button(ui, "Only", active, true, only_tooltip)
                } else {
                    ghost_button(ui, "Only").on_hover_text(only_tooltip)
                };
                only_response
                    .widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, only_tooltip));
                if only_response.clicked() {
                    only = true;
                }
                ui.label(
                    RichText::new(count.to_string())
                        .size(11.5)
                        .monospace()
                        .color(if included {
                            tokens.text_muted
                        } else {
                            tokens.text_faint
                        }),
                )
                .on_hover_ui(|ui| {
                    ui.label(count_tooltip);
                });
            });
        });
    });
    if selected {
        let rect = row.response.rect;
        ui.painter().rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.left(), rect.top() + 3.0),
                Pos2::new(rect.left() + 3.0, rect.bottom() - 3.0),
            ),
            CornerRadius::same(1),
            tokens.accent,
        );
    }
    (toggled, only)
}

fn source_row(
    ui: &mut Ui,
    source: AppSource,
    label: &str,
    count: usize,
    included: bool,
    filter_active: bool,
    only_active: bool,
) -> (bool, bool) {
    let tokens = *theme::tokens(ui);
    source_row_colors(
        ui,
        label,
        tokens.source_pill(source),
        included,
        filter_active,
        only_active,
        count,
        &format!("Toggle the {label} source filter"),
        &format!("{label} is excluded — click to include it"),
        &format!("Show only {label}"),
        &format!("{count} {label} apps match the current search and filters"),
    )
}

fn drive_row(
    ui: &mut Ui,
    label: &str,
    count: usize,
    bytes: u64,
    included: bool,
    filter_active: bool,
    only_active: bool,
) -> (bool, bool) {
    let tokens = *theme::tokens(ui);
    source_row_colors(
        ui,
        label,
        tokens.drive_pill,
        included,
        filter_active,
        only_active,
        count,
        &format!("Toggle the {label} drive filter"),
        &format!("{label} is excluded — click to include it"),
        &format!("Show only apps on {label}"),
        &format!("{label} — {count} apps · {}", format_bytes(bytes)),
    )
}

fn legend_row(ui: &mut Ui, label: &str, swatch: egui::Color32, tooltip: &str) {
    legend_row_optional(ui, label, Some(swatch), tooltip);
}

pub(crate) fn legend_row_optional(
    ui: &mut Ui,
    label: &str,
    swatch: Option<egui::Color32>,
    tooltip: &str,
) {
    let tokens = *theme::tokens(ui);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 14.0), Sense::hover());
        if let Some(swatch) = swatch {
            let bar = Rect::from_min_size(
                Pos2::new(rect.center().x - 1.5, rect.top() + 1.0),
                Vec2::new(3.0, rect.height() - 2.0),
            );
            ui.painter().rect_filled(bar, CornerRadius::same(1), swatch);
        }
        ui.label(RichText::new(label).size(11.5).color(tokens.text_muted))
            .on_hover_text(tooltip);
    });
}

/// Renders the left sidebar panel and returns whether filters/layout changed.
///
/// While the width animates (`progress < 0.99`) the panel is non-resizable
/// with `min_size(0.0)` and `exact_size(animated_width)`: egui 0.35 clamps a
/// resizable panel to its `min_size`, so passing the expanded minimum during
/// the animation would break the collapse/reveal. The normal resizable bounds
/// return only once fully open. Dragging the splitter bypasses animation.
#[allow(clippy::too_many_arguments)]
pub fn show_panel(
    root: &mut egui::Ui,
    model: &mut AppListModel,
    search_id: Id,
    focus_search: &mut bool,
    width: &mut f32,
    collapsed: &mut bool,
    force_collapsed: bool,
    group_by: &mut GroupBy,
) -> SidebarOutput {
    let (layout_changed, content) = show_panel_shell(
        root,
        width,
        collapsed,
        force_collapsed,
        |ui, tokens, row_width| {
            let mut output = SidebarOutput::default();
            let mut search_changed = false;
            let mut options_changed = false;
            let _ = ui.scope(|ui| {
                ui.set_width(row_width);
                let search_response = crate::ui::toolbar::sidebar_search_field(
                    ui,
                    search_id,
                    &mut model.search,
                    "Search apps, publishers, paths…",
                    focus_search,
                );
                search_changed = search_response.changed();
                // At 200–240px the picker labels plus their icon/padding chrome
                // (Publisher/Contains is the widest common pair) leave no reliable
                // budget for a side-by-side row. Stack until the padded row exceeds
                // that measured worst-case width instead of letting a ComboBox grow
                // the panel past its clip edge.
                let stacked = row_width < 208.0;
                let combo_width = if stacked {
                    (row_width - 16.0).max(60.0)
                } else {
                    ((row_width - 12.0) / 2.0).clamp(70.0, 122.0)
                };
                let field_combo = |ui: &mut Ui,
                                   model: &mut AppListModel,
                                   options_changed: &mut bool| {
                    egui::ComboBox::from_id_salt("search-field-selector")
                        .selected_text(model.search_options.field.label())
                        .width(combo_width)
                        .show_ui(ui, |ui| {
                            for (field, label) in SEARCH_FIELDS {
                                if ui
                                    .selectable_label(model.search_options.field == field, label)
                                    .clicked()
                                {
                                    model.search_options.field = field;
                                    *options_changed = true;
                                    ui.close();
                                }
                            }
                        });
                };
                let mode_combo =
                    |ui: &mut Ui, model: &mut AppListModel, options_changed: &mut bool| {
                        egui::ComboBox::from_id_salt("search-mode-selector")
                            .selected_text(model.search_options.mode.label())
                            .width(combo_width)
                            .show_ui(ui, |ui| {
                                for (mode, label) in SEARCH_MODES {
                                    if ui
                                        .selectable_label(model.search_options.mode == mode, label)
                                        .clicked()
                                    {
                                        model.search_options.mode = mode;
                                        *options_changed = true;
                                        ui.close();
                                    }
                                }
                            });
                    };
                if stacked {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        field_combo(ui, model, &mut options_changed);
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        mode_combo(ui, model, &mut options_changed);
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        field_combo(ui, model, &mut options_changed);
                        mode_combo(ui, model, &mut options_changed);
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if chip_toned(
                        ui,
                        model.search_options.invert,
                        Tone::Accent,
                        "Invert",
                        "Show only apps that do not match the search",
                    )
                    .clicked()
                    {
                        model.search_options.invert = !model.search_options.invert;
                        options_changed = true;
                    }
                    if !model.search.is_empty() && ghost_button(ui, "Clear").clicked() {
                        model.search.clear();
                        search_changed = true;
                    }
                });
                if let Some(error) = &model.search_error {
                    let error_response = ui.add(
                        Label::new(
                            RichText::new(format!("Invalid search: {error}"))
                                .size(11.0)
                                .color(tokens.danger),
                        )
                        .wrap(),
                    );
                    error_response.on_hover_text(format!("Search error: {error}"));
                }
            });
            if search_changed || options_changed {
                model.recompute();
                output.filters_changed = true;
            }
            ui.add_space(6.0);
            ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_width(row_width);
                ui.set_max_width(row_width);

                section_title(ui, "VISIBILITY");
                if checkbox_row(
                    ui,
                    model.filters.hide_system,
                    "Hide system",
                    "Exclude entries flagged as system components",
                ) {
                    model.filters.hide_system = !model.filters.hide_system;
                    output.filters_changed = true;
                }
                if checkbox_row(
                    ui,
                    model.filters.show_store,
                    "Store apps",
                    "Include Microsoft Store / AppX packages",
                ) {
                    model.filters.show_store = !model.filters.show_store;
                    output.filters_changed = true;
                }
                if checkbox_row(
                    ui,
                    model.filters.show_orphaned,
                    "Orphaned",
                    "Include orphaned apps",
                ) {
                    model.filters.show_orphaned = !model.filters.show_orphaned;
                    output.filters_changed = true;
                }
                if checkbox_row(
                    ui,
                    model.filters.show_windows_features,
                    "Windows features",
                    "Include Windows Optional Features (uninstall requires Administrator)",
                ) {
                    model.filters.show_windows_features = !model.filters.show_windows_features;
                    output.filters_changed = true;
                }
                if checkbox_row(
                    ui,
                    model.filters.show_windows_updates,
                    "Windows updates",
                    "Include removable Windows Updates (uninstall requires Administrator)",
                ) {
                    model.filters.show_windows_updates = !model.filters.show_windows_updates;
                    output.filters_changed = true;
                }

                let _ = ui.push_id("sidebar-group-by", |ui| {
                    section_title(ui, "GROUP BY");
                    let before = *group_by;
                    egui::ComboBox::from_id_salt("group-by-selector")
                        .selected_text(group_by.label())
                        .width((row_width - 8.0).max(80.0))
                        .show_ui(ui, |ui| {
                            for option in GroupBy::ALL {
                                if ui
                                    .selectable_label(*group_by == option, option.label())
                                    .clicked()
                                {
                                    *group_by = option;
                                    ui.close();
                                }
                            }
                        });
                    if *group_by != before {
                        output.group_by_changed = true;
                    }
                });

                section_title(ui, "QUICK FILTERS");
                ui.horizontal_wrapped(|ui| {
                    if chip_toned(
                        ui,
                        model.filters.invalid_only,
                        Tone::Danger,
                        "Invalid uninstallers",
                        "Registered apps whose uninstaller executable is missing or broken (excludes Orphaned folders)",
                    )
                    .clicked()
                    {
                        model.filters.invalid_only = !model.filters.invalid_only;
                        output.filters_changed = true;
                    }
                    if chip_toned(
                        ui,
                        model.filters.unsigned_only,
                        Tone::Warning,
                        "Unsigned",
                        "Show only apps whose uninstaller is unsigned",
                    )
                    .clicked()
                    {
                        model.filters.unsigned_only = !model.filters.unsigned_only;
                        output.filters_changed = true;
                    }
                    if chip_toned(
                        ui,
                        model.filters.protected_only,
                        Tone::Accent,
                        "Protected",
                        "Show only protected apps",
                    )
                    .clicked()
                    {
                        model.filters.protected_only = !model.filters.protected_only;
                        output.filters_changed = true;
                    }
                });

                if model.filters.active_count() > 0 {
                    ui.add_space(4.0);
                    if ghost_button(
                        ui,
                        format!("Clear filters ({})", model.filters.active_count()),
                    )
                    .on_hover_text("Reset visibility, quick filters, source and drive filters")
                    .clicked()
                    {
                        model.filters = Filters::default();
                        output.filters_changed = true;
                    }
                }

                let _ = ui.push_id("sidebar-tags", |ui| {
                    section_title(ui, "YOUR TAGS");
                    ui.horizontal_wrapped(|ui| {
                        for tag in AppTag::ALL {
                            let active = model.filters.tag_filter == Some(tag);
                            let count = model.tag_count(tag);
                            let label = format!("{} {count}", tag.label());
                            let tooltip = format!(
                                "Your custom '{}' tags ({count} tagged) — right-click an app or use the Inspector to tag apps",
                                tag.label()
                            );
                            if chip_toned(
                                ui,
                                active,
                                tag_tone(tag),
                                &label,
                                &tooltip,
                            )
                            .clicked()
                            {
                                model.filters.tag_filter = if active { None } else { Some(tag) };
                                output.filters_changed = true;
                            }
                        }
                    });
                });

                let _ = ui.push_id("sidebar-sources", |ui| {
                    section_title(ui, "SOURCES");
                    let counts = model.source_counts();
                    for (group_label, sources) in SOURCE_GROUPS {
                        ui.label(
                            RichText::new(group_label)
                                .size(10.5)
                                .color(tokens.text_faint),
                        );
                        for source in sources {
                            let Some(index) = SOURCE_FILTERS
                                .iter()
                                .position(|(candidate, _)| *candidate == *source)
                            else {
                                continue;
                            };
                            let label = source_label(*source);
                            let filter_active = !model.filters.sources.is_empty();
                            let active = model.filters.sources.contains(source);
                            let included = !filter_active || active;
                            let only_active =
                                model.filters.sources.as_slice() == [*source] && active;
                            let (toggled, only) =
                                source_row(
                                    ui,
                                    *source,
                                    label,
                                    counts[index],
                                    included,
                                    filter_active,
                                    only_active,
                                );
                            if toggled {
                                model.filters.toggle_source(*source);
                                output.filters_changed = true;
                            }
                            if only {
                                if model.filters.sources == vec![*source] {
                                    model.filters.clear_sources();
                                } else {
                                    model.filters.sources = vec![*source];
                                }
                                output.filters_changed = true;
                            }
                        }
                    }
                });

                let _ = ui.push_id("sidebar-drives", |ui| {
                    let drive_len = model.detected_drives().len();
                    if drive_len == 0 {
                        return;
                    }
                    section_title(ui, "DRIVES");
                    for index in 0..drive_len {
                        let drive = model.detected_drives()[index];
                        let label = format!("{drive}:\\");
                        let filter_active = !model.filters.drives.is_empty();
                        let active = model.filters.drives.contains(&drive);
                        let included = !filter_active || active;
                        let only_active =
                            model.filters.drives.as_slice() == [drive] && active;
                        let (toggled, only) = drive_row(
                            ui,
                            &label,
                            model.drive_count(drive),
                            model.drive_bytes(drive),
                            included,
                            filter_active,
                            only_active,
                        );
                        if toggled {
                            model.filters.toggle_drive(drive);
                            output.filters_changed = true;
                        }
                        if only {
                            if model.filters.drives.as_slice() == [drive] {
                                model.filters.clear_drives();
                            } else {
                                model.filters.drives = vec![drive];
                            }
                            output.filters_changed = true;
                        }
                    }
                });

                let _ = ui.push_id("sidebar-legend", |ui| {
                    section_title(ui, "COLOR LEGEND");
                    legend_row(
                        ui,
                        "Signed",
                        tokens.rail_success,
                        "Valid digital signature (success)",
                    );
                    legend_row(
                        ui,
                        "Unsigned",
                        tokens.rail_warning,
                        "No valid signature (warning)",
                    );
                    legend_row(
                        ui,
                        "Orphaned",
                        tokens.rail_danger,
                        "Installed files or registry entries without a live app (danger)",
                    );
                    legend_row(
                        ui,
                        "Invalid",
                        tokens.rail_danger,
                        "Missing or unusable uninstaller (danger)",
                    );
                    legend_row(
                        ui,
                        "Protected",
                        tokens.rail_info,
                        "Protected apps are never bulk-selected or queued (accent)",
                    );
                });
            });
            output
        },
    );
    let mut output = content.unwrap_or_default();
    output.layout_changed |= layout_changed;
    if output.filters_changed {
        model.recompute();
    }
    output
}

/// Shared collapsible, resizable panel shell (width animation, splitter,
/// surface fill, and right hairline) used by Applications, Hidden, and Startup.
pub(crate) fn show_panel_shell<R>(
    root: &mut egui::Ui,
    width: &mut f32,
    collapsed: &mut bool,
    force_collapsed: bool,
    content: impl FnOnce(&mut egui::Ui, &theme::Tokens, f32) -> R,
) -> (bool, Option<R>) {
    let ctx = root.ctx().clone();
    let tokens = *theme::tokens(root);
    let mut layout_changed = false;
    let expanded = !*collapsed && !force_collapsed;
    let clamped_width = if width.is_finite() {
        width.clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX)
    } else {
        SIDEBAR_WIDTH_DEFAULT
    };
    if expanded && (!width.is_finite() || (*width - clamped_width).abs() > 0.5) {
        *width = clamped_width;
        layout_changed = true;
    }
    let target_width = if expanded { clamped_width } else { 0.0 };
    let animation_time = ctx.global_style().animation_time;
    let resize_id = Id::new("applications-sidebar").with("__resize");
    let resizing = ctx
        .read_response(resize_id)
        .is_some_and(|response| response.dragged() || response.drag_stopped());
    let animated_width = if animation_time <= 0.0 || resizing {
        ctx.animate_value_with_time(Id::new(SIDEBAR_ANIM_ID), target_width, 0.0)
    } else {
        ctx.animate_value_with_time(
            Id::new(SIDEBAR_ANIM_ID),
            target_width,
            SIDEBAR_ANIMATION_SECONDS,
        )
    };
    // Keep the collapse animation ID alive for the chevron/content reveal.
    let reveal = ctx.animate_bool_with_time(
        Id::new(SIDEBAR_COLLAPSE_ANIM_ID),
        expanded,
        animation_time.min(0.12),
    );
    if animated_width <= 0.5 {
        return (layout_changed, None);
    }
    let fully_open = expanded
        && (animated_width - target_width).abs() <= 0.5
        && animated_width >= SIDEBAR_WIDTH_MIN - 0.5
        && reveal >= 0.99;
    let animating = !fully_open;

    let frame = egui::Frame::new()
        .fill(tokens.bg_panel)
        .inner_margin(egui::Margin::symmetric(SIDEBAR_PAD_X, SIDEBAR_PAD_Y));
    let panel = egui::Panel::left("applications-sidebar")
        .frame(frame)
        .show_separator_line(false);
    let panel = if animating {
        panel
            .resizable(false)
            .min_size(0.0)
            .exact_size(animated_width)
    } else {
        panel
            .resizable(true)
            .min_size(SIDEBAR_WIDTH_MIN)
            .max_size(SIDEBAR_WIDTH_MAX)
            .default_size(target_width)
    };

    let response = panel.show(root, |ui| {
        let content_width = ui.available_width().max(0.0);
        ui.set_min_width(content_width);
        ui.set_max_width(content_width);
        // The panel's scrollbar floats over its viewport; reserve a trailing
        // gutter so the fixed search and scrolled rows clear it.
        let row_width = (content_width - SIDEBAR_SCROLL_GUTTER).max(0.0);
        content(ui, &tokens, row_width)
    });

    // Opaque 1px right hairline; the panel itself paints no frame stroke.
    let panel_rect = response.response.rect;
    let divider = if root.visuals().dark_mode {
        tokens.hairline
    } else {
        tokens.divider
    };
    root.painter().line_segment(
        [
            Pos2::new(panel_rect.right() - 0.5, panel_rect.top()),
            Pos2::new(panel_rect.right() - 0.5, panel_rect.bottom()),
        ],
        Stroke::new(1.0, divider),
    );

    if fully_open && resizing {
        let actual = panel_rect.width();
        if actual.is_finite() && (actual - *width).abs() > 0.5 {
            *width = actual.clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX);
            layout_changed = true;
            // Keep the animation value on the live splitter width so the
            // release frame never springs back toward the previous frame.
            ctx.animate_value_with_time(Id::new(SIDEBAR_ANIM_ID), *width, 0.0);
        }
    } else if !fully_open {
        ctx.request_repaint();
    }
    (layout_changed, Some(response.inner))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::settings::ThemeSetting;
    use egui::{Context, Pos2, RawInput, Rect, Vec2};

    #[test]
    fn sidebar_animation_constants_and_bounds_match_plan() {
        assert_eq!(SIDEBAR_ANIM_ID, "rbu.sidebar.width");
        assert_eq!(SIDEBAR_COLLAPSE_ANIM_ID, "rbu.sidebar.collapse");
        assert_eq!(SIDEBAR_WIDTH_DEFAULT, 252.0);
        assert_eq!(SIDEBAR_WIDTH_MIN, 200.0);
        assert_eq!(SIDEBAR_WIDTH_MAX, 320.0);
        assert_eq!(SIDEBAR_ANIMATION_SECONDS, 0.16);
    }

    #[test]
    fn source_groups_cover_every_source_filter_exactly_once() {
        let mut grouped = Vec::new();
        for (_, sources) in SOURCE_GROUPS {
            grouped.extend_from_slice(sources);
        }
        assert_eq!(grouped.len(), SOURCE_FILTERS.len());
        for (source, _) in SOURCE_FILTERS {
            assert_eq!(
                grouped
                    .iter()
                    .filter(|candidate| **candidate == source)
                    .count(),
                1,
                "source {source:?} must appear in exactly one sidebar group"
            );
        }
    }

    #[test]
    fn collapsed_panel_is_omitted_and_leaves_model_untouched() {
        let ctx = Context::default();
        let mut model = AppListModel::default();
        let mut width = SIDEBAR_WIDTH_DEFAULT;
        let mut collapsed = true;
        let mut focus = false;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(960.0, 600.0))),
            ..Default::default()
        };
        let mut output = SidebarOutput::default();
        let full = ctx.run_ui(input, |ui| {
            output = show_panel(
                ui,
                &mut model,
                Id::new("sidebar-test-search"),
                &mut focus,
                &mut width,
                &mut collapsed,
                false,
                &mut GroupBy::default(),
            );
        });
        assert!(!output.filters_changed);
        assert!(!output.layout_changed);
        assert!(width > 0.0);
        assert!(
            full.shapes.is_empty()
                || full
                    .shapes
                    .iter()
                    .all(|s| s.shape.visual_bounding_rect().width() < 1.0)
        );
    }

    #[test]
    fn expanded_panel_renders_and_clamps_out_of_range_width() {
        let ctx = Context::default();
        theme::install_fonts(&ctx);
        let mut model = AppListModel::default();
        let mut width = 9999.0;
        let mut collapsed = false;
        let mut focus = false;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
            ..Default::default()
        };
        let mut output = SidebarOutput::default();
        let _ = ctx.run_ui(input, |ui| {
            output = show_panel(
                ui,
                &mut model,
                Id::new("sidebar-test-search-2"),
                &mut focus,
                &mut width,
                &mut collapsed,
                false,
                &mut GroupBy::default(),
            );
        });
        assert!(!output.filters_changed);
        assert!(width <= SIDEBAR_WIDTH_MAX + 0.5);
    }

    fn paint_sidebar(width: f32, theme_setting: ThemeSetting) -> Vec<egui::epaint::ClippedShape> {
        use crate::test_support::paint;
        let mut model = AppListModel::default();
        let mut width = width;
        let mut collapsed = false;
        let mut focus = false;
        paint(1280.0, 600.0, theme_setting, |ui| {
            let _ = show_panel(
                ui,
                &mut model,
                Id::new("sidebar-paint-test"),
                &mut focus,
                &mut width,
                &mut collapsed,
                false,
                &mut GroupBy::default(),
            );
        })
    }

    /// Locate the filled shared pill around `label` and return its rectangle
    /// and exact `(fill, border, text)` triplet.
    fn painted_pill_for(
        shapes: &[egui::epaint::ClippedShape],
        label: &str,
    ) -> Option<(Rect, theme::PillColors)> {
        for clipped in shapes {
            let egui::Shape::Text(text) = &clipped.shape else {
                continue;
            };
            if text.galley.text() != label {
                continue;
            }
            let text_rect = Rect::from_min_size(text.pos, text.galley.size());
            let Some(rect) = shapes.iter().find_map(|candidate| match &candidate.shape {
                egui::Shape::Rect(rect)
                    if rect.corner_radius.nw == 9
                        && (rect.rect.height() - 20.0).abs() < 0.1
                        && rect.fill != egui::Color32::TRANSPARENT
                        && rect.rect.contains(text_rect.center()) =>
                {
                    Some(rect.rect)
                }
                _ => None,
            }) else {
                continue;
            };
            let fill = shapes
                .iter()
                .find_map(|candidate| match &candidate.shape {
                    egui::Shape::Rect(shape) if shape.rect == rect && shape.stroke.width == 0.0 => {
                        Some(shape.fill)
                    }
                    _ => None,
                })
                .unwrap_or(egui::Color32::TRANSPARENT);
            let border = shapes
                .iter()
                .find_map(|candidate| match &candidate.shape {
                    egui::Shape::Rect(shape)
                        if shape.rect == rect
                            && (shape.stroke.width - 1.0).abs() < f32::EPSILON =>
                    {
                        Some(shape.stroke.color)
                    }
                    _ => None,
                })
                .unwrap_or(egui::Color32::TRANSPARENT);
            let color = text
                .galley
                .job
                .sections
                .first()
                .map(|section| section.format.color)
                .unwrap_or(text.fallback_color);
            return Some((
                rect,
                theme::PillColors {
                    fill,
                    border,
                    text: color,
                },
            ));
        }
        None
    }

    fn search_rect(shapes: &[egui::epaint::ClippedShape]) -> Rect {
        shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect)
                    if rect.corner_radius.nw == 6
                        && rect.rect.top() < 50.0
                        && rect.rect.height() > 24.0
                        && rect.rect.height() < 40.0
                        && rect.rect.width() > 100.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("sidebar search field rect")
    }

    fn hint_shape<'a>(
        shapes: &'a [egui::epaint::ClippedShape],
        label: &str,
    ) -> &'a egui::epaint::TextShape {
        shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == label => Some(text),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing painted text {label:?}"))
    }

    #[test]
    fn sidebar_pads_content_keeps_search_clear_and_matches_legend_rails() {
        use crate::test_support::{texts, THEMES};

        for theme_setting in THEMES {
            let shapes = paint_sidebar(SIDEBAR_WIDTH_DEFAULT, theme_setting);
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let texts = texts(&shapes);
            let row_right =
                SIDEBAR_WIDTH_DEFAULT - f32::from(SIDEBAR_PAD_X) - SIDEBAR_SCROLL_GUTTER;

            for (text, rect) in &texts {
                assert!(
                    rect.left() >= f32::from(SIDEBAR_PAD_X) - 0.5,
                    "{theme_setting:?}: {text:?} touches the panel edge at {:.1}",
                    rect.left()
                );
            }
            let only_rects: Vec<Rect> = texts
                .iter()
                .filter(|(text, _)| text == "Only")
                .map(|(_, rect)| *rect)
                .collect();
            assert!(!only_rects.is_empty(), "source Only buttons were painted");
            for rect in only_rects {
                assert!(
                    rect.right() <= row_right + 0.5,
                    "{theme_setting:?}: Only button enters the scrollbar gutter: {:.1} > {row_right:.1}",
                    rect.right()
                );
            }

            let search = search_rect(&shapes);
            assert!(
                (search.left() - f32::from(SIDEBAR_PAD_X)).abs() <= 0.6,
                "{theme_setting:?}: search field lost its left padding: {search:?}"
            );
            assert!(
                (search.right() - row_right).abs() <= 0.6,
                "{theme_setting:?}: search field does not fill the row: {search:?} vs {row_right:.1}"
            );
            let hint = hint_shape(&shapes, "Search apps, publishers, paths…");
            assert!(
                !hint.galley.elided,
                "{theme_setting:?}: sidebar search placeholder was elided"
            );
            let hint_rect = Rect::from_min_size(hint.pos, hint.galley.size());
            let icon = shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Circle(circle)
                        if (circle.radius - 3.4).abs() < 0.1
                            && circle.center.x < search.left() + 20.0 =>
                    {
                        Some(circle)
                    }
                    _ => None,
                })
                .expect("painted magnifier glyph");
            assert!(
                hint_rect.left() >= icon.center.x + 10.0,
                "{theme_setting:?}: search placeholder collides with the magnifier"
            );
            assert!(
                hint_rect.right() <= search.right() - 8.0 + 0.5,
                "{theme_setting:?}: search placeholder lacks right padding: {hint_rect:?} vs {search:?}"
            );
            assert!(
                !texts.iter().any(|(text, _)| text == "Ctrl+F"),
                "{theme_setting:?}: keycap must stay hidden at the default sidebar width"
            );

            let mut legend: Vec<egui::Color32> = shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect)
                        if (rect.rect.width() - 3.0).abs() < 0.1
                            && (rect.rect.height() - 12.0).abs() <= 1.0
                            && rect.corner_radius.nw == 1 =>
                    {
                        Some(rect.fill)
                    }
                    _ => None,
                })
                .collect();
            legend.sort_by_key(|color| (color.r(), color.g(), color.b()));
            let mut expected = vec![
                tokens.rail_success,
                tokens.rail_warning,
                tokens.rail_danger,
                tokens.rail_danger,
                tokens.rail_info,
            ];
            expected.sort_by_key(|color| (color.r(), color.g(), color.b()));
            assert_eq!(
                legend, expected,
                "{theme_setting:?}: color legend must match the row status rail tones"
            );
        }
    }

    #[test]
    fn sidebar_search_fills_wide_panel_and_adapts_to_min_width() {
        use crate::test_support::texts;

        let wide = paint_sidebar(SIDEBAR_WIDTH_MAX, ThemeSetting::Light);
        let wide_search = search_rect(&wide);
        let wide_right = SIDEBAR_WIDTH_MAX - f32::from(SIDEBAR_PAD_X) - SIDEBAR_SCROLL_GUTTER;
        assert!(
            (wide_search.right() - wide_right).abs() <= 0.6,
            "wide search should fill the row, not cap at 240px: {wide_search:?}"
        );
        assert!(wide_search.width() > 240.0);
        let wide_texts = texts(&wide);
        let wide_hint = hint_shape(&wide, "Search apps, publishers, paths…");
        assert!(!wide_hint.galley.elided);
        let wide_hint_right = wide_hint.pos.x + wide_hint.galley.size().x;
        let keycap = wide_texts
            .iter()
            .find_map(|(text, rect)| (text == "Ctrl+F").then_some(*rect))
            .expect("wide sidebar has room for the Ctrl+F keycap");
        assert!(
            keycap.left() >= wide_hint_right + 8.0,
            "Ctrl+F keycap overlaps the placeholder: {keycap:?} vs {wide_hint_right:.1}"
        );

        let narrow = paint_sidebar(SIDEBAR_WIDTH_MIN, ThemeSetting::Light);
        let narrow_search = search_rect(&narrow);
        let narrow_right = SIDEBAR_WIDTH_MIN - f32::from(SIDEBAR_PAD_X) - SIDEBAR_SCROLL_GUTTER;
        assert!(
            (narrow_search.right() - narrow_right).abs() <= 0.6,
            "narrow search should stay inside the padded row: {narrow_search:?}"
        );
        let narrow_hint = hint_shape(&narrow, "Search apps…");
        assert!(
            !narrow_hint.galley.elided,
            "minimum-width placeholder was elided"
        );
        assert!(!texts(&narrow).iter().any(|(text, _)| text == "Ctrl+F"));
    }

    #[test]
    fn sidebar_search_stays_pinned_while_scroll_content_moves() {
        let ctx = Context::default();
        crate::theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        crate::theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        let active = ctx.theme();
        let mut style = (*ctx.style_of(active)).clone();
        style.animation_time = 0.0;
        ctx.set_style_of(active, style);

        let mut model = AppListModel::default();
        let mut width = SIDEBAR_WIDTH_DEFAULT;
        let mut collapsed = false;
        let mut focus = false;
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 600.0));
        let mut run = |events: Vec<egui::Event>| {
            let input = RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                let _ = show_panel(
                    ui,
                    &mut model,
                    Id::new("sidebar-scroll-test"),
                    &mut focus,
                    &mut width,
                    &mut collapsed,
                    false,
                    &mut GroupBy::default(),
                );
            })
            .shapes
        };
        let text_top = |shapes: &[egui::epaint::ClippedShape], label: &str| {
            shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos.y),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing painted text {label:?}"))
        };

        let pointer = Pos2::new(100.0, 400.0);
        let _ = run(vec![egui::Event::PointerMoved(pointer)]);
        let before = run(vec![egui::Event::PointerMoved(pointer)]);
        let scroll = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -120.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = run(vec![egui::Event::PointerMoved(pointer), scroll.clone()]);
        let after = run(vec![egui::Event::PointerMoved(pointer), scroll]);
        let search_before = text_top(&before, "Search apps, publishers, paths…");
        let search_after = text_top(&after, "Search apps, publishers, paths…");
        let content_before = text_top(&before, "Registry");
        let content_after = text_top(&after, "Registry");
        assert!(
            (search_after - search_before).abs() <= 0.5,
            "search moved while scrolling: {search_before} -> {search_after}"
        );
        assert!(
            content_after < content_before - 20.0,
            "sidebar content did not scroll: {content_before} -> {content_after}"
        );
    }

    #[test]
    fn forced_collapse_does_not_overwrite_the_persisted_preference() {
        let ctx = Context::default();
        let mut model = AppListModel::default();
        let mut width = 288.0;
        let mut collapsed = false;
        let mut focus = false;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(960.0, 600.0))),
            ..Default::default()
        };
        let mut output = SidebarOutput::default();
        let _ = ctx.run_ui(input, |ui| {
            output = show_panel(
                ui,
                &mut model,
                Id::new("sidebar-force-collapse-test"),
                &mut focus,
                &mut width,
                &mut collapsed,
                true,
                &mut GroupBy::default(),
            );
        });
        assert!(
            !collapsed,
            "auto-collapse must not flip the persisted toggle"
        );
        assert!((width - 288.0).abs() < 0.5, "auto-collapse must keep width");
        assert!(!output.layout_changed);
    }

    fn run_drag_frame(
        ctx: &Context,
        model: &mut AppListModel,
        width: &mut f32,
        collapsed: &mut bool,
        focus: &mut bool,
        events: Vec<egui::Event>,
    ) -> (SidebarOutput, Vec<egui::epaint::ClippedShape>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
            events,
            ..Default::default()
        };
        let mut output = SidebarOutput::default();
        let full = ctx.run_ui(input, |ui| {
            output = show_panel(
                ui,
                model,
                Id::new("sidebar-drag-test"),
                focus,
                width,
                collapsed,
                false,
                &mut GroupBy::default(),
            );
        });
        (output, full.shapes)
    }

    #[test]
    fn sidebar_splitter_drag_keeps_its_width_on_the_release_frame() {
        let ctx = Context::default();
        theme::install_fonts(&ctx);
        let mut model = AppListModel::default();
        let mut width = SIDEBAR_WIDTH_DEFAULT;
        let mut collapsed = false;
        let mut focus = false;
        let pos = |x: f32| Pos2::new(x, 300.0);
        let _ = run_drag_frame(
            &ctx,
            &mut model,
            &mut width,
            &mut collapsed,
            &mut focus,
            Vec::new(),
        );
        let press = egui::Event::PointerButton {
            pos: pos(SIDEBAR_WIDTH_DEFAULT),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = run_drag_frame(
            &ctx,
            &mut model,
            &mut width,
            &mut collapsed,
            &mut focus,
            vec![press],
        );
        let _ = run_drag_frame(
            &ctx,
            &mut model,
            &mut width,
            &mut collapsed,
            &mut focus,
            vec![egui::Event::PointerMoved(pos(262.0))],
        );
        let (_, released_shapes) = run_drag_frame(
            &ctx,
            &mut model,
            &mut width,
            &mut collapsed,
            &mut focus,
            vec![egui::Event::PointerButton {
                pos: pos(262.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let (_, settled_shapes) = run_drag_frame(
            &ctx,
            &mut model,
            &mut width,
            &mut collapsed,
            &mut focus,
            Vec::new(),
        );
        assert!(
            (width - 262.0).abs() < 2.5,
            "drag should persist the live splitter width, got {width}"
        );
        let dark = ctx.style_of(ctx.theme()).visuals.dark_mode;
        let tokens = theme::tokens_for(dark);
        for (frame, shapes) in [("release", &released_shapes), ("settled", &settled_shapes)] {
            let panel = shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == tokens.bg_panel
                            && rect.rect.height() > 400.0
                            && rect.rect.width() > 150.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("sidebar background missing on {frame} frame"));
            assert!(
                (panel.width() - width).abs() < 1.0,
                "{frame} frame sprang back to {:.1} instead of {width:.1}",
                panel.width()
            );
        }
    }

    #[test]
    fn group_by_selector_changes_mode_and_marks_output() {
        use crate::test_support::texts;
        use egui::{Event, PointerButton};

        let ctx = Context::default();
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
        let mut width = SIDEBAR_WIDTH_DEFAULT;
        let mut collapsed = false;
        let mut focus = false;
        let mut group_by = GroupBy::None;
        type SidebarFrame = (SidebarOutput, Vec<egui::epaint::ClippedShape>);
        let mut run = |events: Vec<Event>, group_by: &mut GroupBy| -> SidebarFrame {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
                events,
                ..Default::default()
            };
            let mut output = SidebarOutput::default();
            let full = ctx.run_ui(input, |ui| {
                output = show_panel(
                    ui,
                    &mut model,
                    Id::new("sidebar-group-by-test"),
                    &mut focus,
                    &mut width,
                    &mut collapsed,
                    false,
                    group_by,
                );
            });
            (output, full.shapes)
        };
        let click = |run: &mut dyn FnMut(Vec<Event>, &mut GroupBy) -> SidebarFrame,
                     position: Pos2,
                     group_by: &mut GroupBy|
         -> SidebarOutput {
            let _ = run(vec![Event::PointerMoved(position)], group_by);
            let mut output = SidebarOutput::default();
            for pressed in [true, false] {
                output = run(
                    vec![Event::PointerButton {
                        pos: position,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    group_by,
                )
                .0;
            }
            output
        };

        let (first_output, first) = run(Vec::new(), &mut group_by);
        assert!(!first_output.group_by_changed);
        let painted = texts(&first);
        assert!(painted.iter().any(|(text, _)| text == "GROUP BY"));
        let combo_center = painted
            .iter()
            .find(|(text, _)| text == "None")
            .map(|(_, rect)| rect.center())
            .expect("the group-by combo paints its current mode");

        // Opening the combo shows every grouping mode.
        let _ = click(&mut run, combo_center, &mut group_by);
        let (_, opened) = run(Vec::new(), &mut group_by);
        let opened_texts = texts(&opened);
        for label in [
            "None",
            "Source",
            "Publisher",
            "Certificate",
            "Install date",
            "Size",
        ] {
            assert!(
                opened_texts.iter().any(|(text, _)| text == label),
                "combo options missing {label:?}"
            );
        }
        let publisher_center = opened_texts
            .iter()
            .filter(|(text, _)| text == "Publisher")
            .map(|(_, rect)| rect.center())
            .next()
            .expect("Publisher option painted");

        let picked = click(&mut run, publisher_center, &mut group_by);
        assert_eq!(group_by, GroupBy::Publisher);
        assert!(
            picked.group_by_changed,
            "selecting a new mode marks the sidebar output dirty"
        );
        let (settled, _) = run(Vec::new(), &mut group_by);
        assert!(!settled.group_by_changed);
        assert!(!settled.filters_changed);
    }

    #[test]
    fn advanced_search_controls_and_inline_regex_error_paint() {
        use crate::state::search_query::{SearchField, SearchMode, SearchOptions};
        use crate::test_support::{paint, texts};

        let shapes = paint(1280.0, 600.0, ThemeSetting::Light, |ui| {
            let mut model = AppListModel::default();
            model.set_search_options(SearchOptions {
                field: SearchField::Name,
                mode: SearchMode::Regex,
                invert: true,
            });
            model.set_search("([".into());
            assert!(model.search_error.is_some());
            let mut width = SIDEBAR_WIDTH_DEFAULT;
            let mut collapsed = false;
            let mut focus = false;
            let _ = show_panel(
                ui,
                &mut model,
                Id::new("sidebar-advanced-search-test"),
                &mut focus,
                &mut width,
                &mut collapsed,
                false,
                &mut GroupBy::default(),
            );
        });
        let labels: Vec<String> = texts(&shapes).into_iter().map(|(text, _)| text).collect();
        for expected in ["Name", "Regex", "Invert"] {
            assert!(
                labels.iter().any(|label| label == expected),
                "missing advanced search control label {expected:?}"
            );
        }
        assert!(
            labels
                .iter()
                .any(|label| label.starts_with("Invalid search:")),
            "inline search error must paint: {labels:?}"
        );
    }

    #[test]
    fn publisher_search_controls_stay_inside_200_and_240_sidebars() {
        use crate::state::search_query::{SearchField, SearchMode, SearchOptions};
        use crate::test_support::paint;

        for width in [200.0_f32, 240.0] {
            let shapes = paint(1280.0, 600.0, ThemeSetting::Light, |ui| {
                let mut model = AppListModel::default();
                model.set_search_options(SearchOptions {
                    field: SearchField::Publisher,
                    mode: SearchMode::Contains,
                    invert: true,
                });
                let mut w = width;
                let mut collapsed = false;
                let mut focus = false;
                let _ = show_panel(
                    ui,
                    &mut model,
                    Id::new(("sidebar-advanced-geometry", width as u32)),
                    &mut focus,
                    &mut w,
                    &mut collapsed,
                    false,
                    &mut GroupBy::default(),
                );
            });
            let row_right = width - f32::from(SIDEBAR_PAD_X) - SIDEBAR_SCROLL_GUTTER;
            let mut found = Vec::new();
            for clipped in &shapes {
                if let egui::Shape::Text(text) = &clipped.shape {
                    if matches!(text.galley.text(), "Publisher" | "Contains" | "Invert") {
                        let size = text.galley.size();
                        let rect = match text.galley.job.halign {
                            egui::Align::Min => egui::Rect::from_min_size(text.pos, size),
                            egui::Align::Center => egui::Rect::from_center_size(text.pos, size),
                            egui::Align::Max => egui::Rect::from_min_size(
                                egui::pos2(text.pos.x - size.x, text.pos.y),
                                size,
                            ),
                        };
                        assert!(
                            rect.left() >= f32::from(SIDEBAR_PAD_X) - 0.5
                                && rect.right() <= row_right + 0.5,
                            "width {width}: {:?} at {rect:?} crosses padded row 12..{row_right}",
                            text.galley.text()
                        );
                        found.push(text.galley.text().to_owned());
                    }
                }
                if let egui::Shape::Rect(rect) = &clipped.shape {
                    let combo_or_chip = (rect.corner_radius.nw == 4
                        && rect.rect.height() >= 20.0
                        && rect.rect.height() <= 35.0)
                        || (rect.corner_radius.nw == 9 && (rect.rect.height() - 20.0).abs() < 0.1);
                    if combo_or_chip {
                        assert!(
                            rect.rect.left() >= f32::from(SIDEBAR_PAD_X) - 0.5
                                && rect.rect.right() <= row_right + 0.5,
                            "width {width}: search control at {:?} crosses padded row 12..{row_right}",
                            rect.rect
                        );
                    }
                }
            }
            for required in ["Publisher", "Contains", "Invert"] {
                assert!(
                    found.iter().any(|label| label == required),
                    "width {width}: missing search control {required:?}"
                );
            }
        }
    }

    #[test]
    fn sidebar_active_unsigned_chip_matches_table_unsigned_pill_in_both_themes() {
        use crate::test_support::{paint, THEMES};

        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let mut model = AppListModel::default();
            model.filters.unsigned_only = true;
            let mut width = SIDEBAR_WIDTH_DEFAULT;
            let mut collapsed = false;
            let mut focus = false;
            let sidebar = paint(960.0, 600.0, theme_setting, |ui| {
                let _ = show_panel(
                    ui,
                    &mut model,
                    Id::new("sidebar-unsigned-pill-test"),
                    &mut focus,
                    &mut width,
                    &mut collapsed,
                    false,
                    &mut GroupBy::default(),
                );
            });
            let table = paint(960.0, 600.0, theme_setting, |ui| {
                crate::ui::table_pill(ui, "Unsigned", Tone::Warning, "tip");
            });
            let expected = theme::PillColors {
                fill: tokens.badge_unsigned_bg,
                border: tokens.badge_unsigned_border,
                text: tokens.badge_unsigned_fg,
            };
            let (_, chip) =
                painted_pill_for(&sidebar, "Unsigned").expect("active Unsigned sidebar chip");
            let (_, pill) = painted_pill_for(&table, "Unsigned").expect("Unsigned table pill");
            assert_eq!(
                chip, expected,
                "{theme_setting:?}: sidebar Unsigned triplet"
            );
            assert_eq!(pill, expected, "{theme_setting:?}: table Unsigned triplet");
            assert_eq!(chip, pill, "{theme_setting:?}: sidebar/table mismatch");
        }
    }

    #[test]
    fn sidebar_source_rows_render_matching_source_pills_without_clipping_at_960x600() {
        use crate::test_support::THEMES;
        use egui::Event;
        use rbu_core::AppEntry;

        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let ctx = Context::default();
            theme::install_fonts(&ctx);
            let mut applied_theme = None;
            let mut applied_dark = None;
            theme::apply(&ctx, theme_setting, &mut applied_theme, &mut applied_dark);
            let active = ctx.theme();
            let mut style = (*ctx.style_of(active)).clone();
            style.animation_time = 0.0;
            ctx.set_style_of(active, style);
            let mut model = AppListModel::default();
            let apps = SOURCE_FILTERS
                .iter()
                .enumerate()
                .map(|(index, (source, _))| {
                    AppEntry::new(
                        format!("source-{index}"),
                        format!("Source App {index}"),
                        *source,
                    )
                })
                .collect();
            model.filters.show_windows_features = true;
            model.filters.show_windows_updates = true;
            model.set_apps(apps);
            let mut width = SIDEBAR_WIDTH_DEFAULT;
            let mut collapsed = false;
            let mut focus = false;
            let pointer = Pos2::new(100.0, 400.0);
            let mut run = |events: Vec<Event>| -> Vec<egui::epaint::ClippedShape> {
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(960.0, 600.0))),
                    events,
                    ..Default::default()
                };
                let full = ctx.run_ui(input, |ui| {
                    let _ = show_panel(
                        ui,
                        &mut model,
                        Id::new(("sidebar-sources-pill-test", theme_setting as u8)),
                        &mut focus,
                        &mut width,
                        &mut collapsed,
                        false,
                        &mut GroupBy::default(),
                    );
                });
                full.shapes
            };
            let row_right =
                SIDEBAR_WIDTH_DEFAULT - f32::from(SIDEBAR_PAD_X) - SIDEBAR_SCROLL_GUTTER;
            let mut verified = std::collections::HashSet::new();
            let mut verify_source = |source: AppSource, shapes: &[egui::epaint::ClippedShape]| {
                let label = source_label(source);
                let expected = tokens.source_pill(source);
                let Some((pill_rect, colors)) = painted_pill_for(shapes, label) else {
                    return;
                };
                let Some(clipped) = shapes.iter().find(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) => {
                        rect.rect == pill_rect
                            && rect.fill == expected.fill
                            && rect.stroke.width == 0.0
                    }
                    _ => false,
                }) else {
                    return;
                };
                assert!(
                    pill_rect.left() >= clipped.clip_rect.left() - 0.5
                        && pill_rect.right() <= clipped.clip_rect.right() + 0.5,
                    "{theme_setting:?}: {label} pill is horizontally clipped: {pill_rect:?} in {:?}",
                    clipped.clip_rect
                );
                if pill_rect.top() < clipped.clip_rect.top() - 0.5
                    || pill_rect.bottom() > clipped.clip_rect.bottom() + 0.5
                {
                    return;
                }
                assert_eq!(
                    colors, expected,
                    "{theme_setting:?}: {label} source pill triplet mismatch"
                );
                assert_eq!(
                    source_pill_label(shapes, &pill_rect, label),
                    label,
                    "{theme_setting:?}: {label} pill is not labelled with the canonical source name"
                );
                let mut only_rect = None;
                let mut count_rect = None;
                for clipped in shapes {
                    let egui::Shape::Text(text) = &clipped.shape else {
                        continue;
                    };
                    let rect = Rect::from_min_size(text.pos, text.galley.size());
                    if (rect.center().y - pill_rect.center().y).abs() > 8.0 {
                        continue;
                    }
                    if text.galley.text() == "Only" {
                        only_rect = Some(rect);
                    } else if !text.galley.text().is_empty()
                        && text.galley.text().chars().all(|ch| ch.is_ascii_digit())
                    {
                        count_rect = Some(rect);
                    }
                }
                let only_rect = only_rect
                    .unwrap_or_else(|| panic!("{theme_setting:?}: {label} row has no Only"));
                let count_rect = count_rect
                    .unwrap_or_else(|| panic!("{theme_setting:?}: {label} row has no count"));
                assert!(
                    pill_rect.right() <= count_rect.left() + 0.5
                        && count_rect.right() <= only_rect.left() + 0.5,
                    "{theme_setting:?}: {label} pill overlaps count/Only: pill {pill_rect:?}, count {count_rect:?}, only {only_rect:?}"
                );
                assert!(
                    pill_rect.right() <= row_right + 0.5 && only_rect.right() <= row_right + 0.5,
                    "{theme_setting:?}: {label} row escapes the padded sidebar at {row_right}"
                );
                verified.insert(source);
            };
            let initial_shapes = run(vec![Event::PointerMoved(pointer)]);
            for (source, _) in SOURCE_FILTERS {
                verify_source(source, &initial_shapes);
            }
            for _ in 0..80 {
                let shapes = run(vec![
                    Event::PointerMoved(pointer),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: Vec2::new(0.0, -40.0),
                        phase: egui::TouchPhase::Move,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
                for (source, _) in SOURCE_FILTERS {
                    verify_source(source, &shapes);
                }
            }
            assert_eq!(
                verified.len(),
                SOURCE_FILTERS.len(),
                "{theme_setting:?}: some source rows were never fully visible while scrolling"
            );
        }
    }

    #[test]
    fn sidebar_drives_render_counts_and_only_in_both_themes_and_sizes() {
        use crate::test_support::THEMES;
        use egui::Event;
        use rbu_core::AppEntry;
        use std::path::PathBuf;

        for theme_setting in THEMES {
            for (width, height) in [(1280.0, 800.0), (960.0, 600.0)] {
                let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
                let ctx = Context::default();
                theme::install_fonts(&ctx);
                let mut applied_theme = None;
                let mut applied_dark = None;
                theme::apply(&ctx, theme_setting, &mut applied_theme, &mut applied_dark);
                let active = ctx.theme();
                let mut style = (*ctx.style_of(active)).clone();
                style.animation_time = 0.0;
                ctx.set_style_of(active, style);

                let mut model = AppListModel::default();
                let fixture = [
                    ("Alpha", 'C'),
                    ("Beta", 'C'),
                    ("Gamma", 'D'),
                    ("Delta", 'D'),
                    ("Epsilon", 'D'),
                    ("Zeta", 'E'),
                ];
                let apps = fixture
                    .iter()
                    .enumerate()
                    .map(|(index, (name, drive))| {
                        let mut app =
                            AppEntry::new(format!("drive-{index}"), *name, AppSource::Registry);
                        app.install_location =
                            Some(PathBuf::from(format!("{drive}:\\Apps\\{name}")));
                        app.estimated_size_bytes = Some(1_000_000_000);
                        app
                    })
                    .collect();
                model.set_apps(apps);

                let mut width_sidebar = SIDEBAR_WIDTH_DEFAULT;
                let mut collapsed = false;
                let mut focus = false;
                let pointer = Pos2::new(100.0, height * 0.65);
                let mut run = |events: Vec<Event>| -> Vec<egui::epaint::ClippedShape> {
                    let input = RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            Pos2::ZERO,
                            Vec2::new(width, height),
                        )),
                        events,
                        ..Default::default()
                    };
                    let full = ctx.run_ui(input, |ui| {
                        let _ = show_panel(
                            ui,
                            &mut model,
                            Id::new((
                                "sidebar-drives-render-test",
                                theme_setting as u8,
                                width as u32,
                            )),
                            &mut focus,
                            &mut width_sidebar,
                            &mut collapsed,
                            false,
                            &mut GroupBy::default(),
                        );
                    });
                    full.shapes
                };
                let drives = [("C:\\", "2"), ("D:\\", "3"), ("E:\\", "1")];
                let all_drives_visible = |shapes: &[egui::epaint::ClippedShape]| -> bool {
                    drives.iter().all(|(label, _)| {
                        let Some((pill_rect, colors)) = painted_pill_for(shapes, label) else {
                            return false;
                        };
                        colors == tokens.drive_pill && shapes.iter().any(|clipped| {
                            matches!(
                                &clipped.shape,
                                egui::Shape::Rect(rect)
                                    if rect.rect == pill_rect
                                        && rect.fill == tokens.drive_pill.fill
                                        && clipped.clip_rect.left() <= pill_rect.left() + 0.5
                                        && clipped.clip_rect.right() >= pill_rect.right() - 0.5
                                        && clipped.clip_rect.top() <= pill_rect.top() + 0.5
                                        && clipped.clip_rect.bottom() >= pill_rect.bottom() - 0.5
                            )
                        })
                    })
                };

                let mut shapes = run(vec![Event::PointerMoved(pointer)]);
                for _ in 0..40 {
                    if all_drives_visible(&shapes) {
                        break;
                    }
                    shapes = run(vec![
                        Event::PointerMoved(pointer),
                        Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: Vec2::new(0.0, -40.0),
                            phase: egui::TouchPhase::Move,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]);
                }
                shapes = run(vec![Event::PointerMoved(pointer)]);
                assert!(
                    all_drives_visible(&shapes),
                    "{theme_setting:?} {width}x{height}: drive pills missing or clipped"
                );
                assert!(
                    shapes.iter().any(|clipped| matches!(
                        &clipped.shape,
                        egui::Shape::Text(text) if text.galley.text() == "DRIVES"
                    )),
                    "{theme_setting:?} {width}x{height}: DRIVES heading missing"
                );
                for (label, expected_count) in drives {
                    let (pill_rect, _) = painted_pill_for(&shapes, label)
                        .unwrap_or_else(|| panic!("{theme_setting:?}: missing {label} drive pill"));
                    let mut has_only = false;
                    let mut has_count = false;
                    for clipped in &shapes {
                        let egui::Shape::Text(text) = &clipped.shape else {
                            continue;
                        };
                        let rect = Rect::from_min_size(text.pos, text.galley.size());
                        if (rect.center().y - pill_rect.center().y).abs() > 8.0 {
                            continue;
                        }
                        has_only |= text.galley.text() == "Only";
                        has_count |= text.galley.text() == expected_count;
                    }
                    assert!(
                        has_only && has_count,
                        "{theme_setting:?} {width}x{height}: {label} row missing count {expected_count} or Only"
                    );
                }
            }
        }
    }

    fn source_pill_label(
        shapes: &[egui::epaint::ClippedShape],
        pill: &Rect,
        label: &str,
    ) -> String {
        shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    let rect = Rect::from_min_size(text.pos, text.galley.size());
                    pill.contains(rect.center())
                        .then(|| text.galley.text().to_owned())
                }
                _ => None,
            })
            .unwrap_or_default()
    }

    #[test]
    fn excluded_source_pills_are_visually_muted_in_both_themes() {
        use crate::test_support::{paint, THEMES};
        use rbu_core::AppEntry;

        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let mut model = AppListModel::default();
            let apps = SOURCE_FILTERS
                .iter()
                .enumerate()
                .map(|(index, (source, _))| {
                    AppEntry::new(
                        format!("muted-source-{index}"),
                        format!("Muted Source App {index}"),
                        *source,
                    )
                })
                .collect();
            model.set_apps(apps);
            model.filters.sources = vec![AppSource::Registry];
            model.recompute();
            let mut width = SIDEBAR_WIDTH_DEFAULT;
            let mut collapsed = false;
            let mut focus = false;
            let shapes = paint(960.0, 600.0, theme_setting, |ui| {
                let _ = show_panel(
                    ui,
                    &mut model,
                    Id::new("sidebar-muted-sources-test"),
                    &mut focus,
                    &mut width,
                    &mut collapsed,
                    false,
                    &mut GroupBy::default(),
                );
            });
            let muted = theme::PillColors {
                fill: tokens.surface_subtle,
                border: tokens.border,
                text: tokens.text_muted,
            };
            for (source, _) in SOURCE_FILTERS {
                let label = source_label(source);
                let (_, colors) = painted_pill_for(&shapes, label)
                    .unwrap_or_else(|| panic!("{theme_setting:?}: missing {label} source pill"));
                let expected = if source == AppSource::Registry {
                    theme::PillColors {
                        border: tokens.accent,
                        ..tokens.source_pill(source)
                    }
                } else {
                    muted
                };
                assert_eq!(
                    colors, expected,
                    "{theme_setting:?}: {label} source pill mismatch in filtered state"
                );
            }
        }
    }

    #[test]
    fn sidebar_your_tags_shows_counts_and_clicking_filters_tagged_apps() {
        use crate::state::filters::AppTag;
        use crate::test_support::texts;
        use egui::{Event, PointerButton};
        use rbu_core::AppEntry;
        use std::collections::BTreeSet;

        let ctx = Context::default();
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
            AppEntry::new("Alpha", "Alpha", AppSource::Registry),
            AppEntry::new("Beta", "Beta", AppSource::Msi),
            AppEntry::new("Gamma", "Gamma", AppSource::Winget),
        ]);
        model.set_tags("Alpha", BTreeSet::from([AppTag::Safe]));
        model.set_tags("Beta", BTreeSet::from([AppTag::Caution]));
        let mut width = SIDEBAR_WIDTH_DEFAULT;
        let mut collapsed = false;
        let mut focus = false;
        let mut run = |model: &mut AppListModel,
                       events: Vec<Event>|
         -> (SidebarOutput, Vec<egui::epaint::ClippedShape>) {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(960.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut output = SidebarOutput::default();
            let full = ctx.run_ui(input, |ui| {
                output = show_panel(
                    ui,
                    model,
                    Id::new("sidebar-tags-test"),
                    &mut focus,
                    &mut width,
                    &mut collapsed,
                    false,
                    &mut GroupBy::default(),
                );
            });
            (output, full.shapes)
        };

        let (_, first) = run(&mut model, Vec::new());
        let painted = texts(&first);
        for expected in ["YOUR TAGS", "Safe 1", "Bloatware 0", "Caution 1"] {
            assert!(
                painted.iter().any(|(text, _)| text == expected),
                "missing {expected:?} in {painted:?}"
            );
        }
        let safe_center = painted
            .iter()
            .find(|(text, _)| text == "Safe 1")
            .map(|(_, rect)| rect.center())
            .expect("Safe tag chip");
        let _ = run(&mut model, vec![Event::PointerMoved(safe_center)]);
        let mut clicked = SidebarOutput::default();
        for pressed in [true, false] {
            clicked = run(
                &mut model,
                vec![Event::PointerButton {
                    pos: safe_center,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            )
            .0;
        }
        assert!(clicked.filters_changed);
        assert_eq!(model.filters.tag_filter, Some(AppTag::Safe));
        assert_eq!(model.visible_count(), 1);
        assert_eq!(model.row_app(0).unwrap().id, "Alpha");
        assert!(
            (0..model.visible_count())
                .filter_map(|row| model.row_app(row))
                .all(|app| app.id == "Alpha"),
            "untagged Beta/Gamma must be excluded"
        );

        let (_, active) = run(&mut model, Vec::new());
        let tokens = theme::tokens_for(false);
        let (_, colors) = painted_pill_for(&active, "Safe 1").expect("active Safe chip");
        assert_eq!(
            colors,
            theme::PillColors {
                fill: tokens.badge_signed_bg,
                border: tokens.badge_signed_border,
                text: tokens.badge_signed_fg,
            }
        );
    }

    #[test]
    fn active_source_row_paints_selection_tint_accent_bar_and_check_in_both_themes() {
        use crate::test_support::{paint, THEMES};
        use rbu_core::AppEntry;

        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let mut model = AppListModel::default();
            let mut apps: Vec<AppEntry> = SOURCE_FILTERS
                .iter()
                .enumerate()
                .map(|(index, (source, _))| {
                    AppEntry::new(
                        format!("active-source-{index}"),
                        format!("Active Source App {index}"),
                        *source,
                    )
                })
                .collect();
            if apps.is_empty() {
                apps.push(AppEntry::new("fallback", "Fallback", AppSource::Registry));
            }
            model.set_apps(apps);
            model.filters.sources = vec![AppSource::Registry];
            model.recompute();
            let mut width = SIDEBAR_WIDTH_DEFAULT;
            let mut collapsed = false;
            let mut focus = false;
            let shapes = paint(960.0, 1400.0, theme_setting, |ui| {
                let _ = show_panel(
                    ui,
                    &mut model,
                    Id::new(("sidebar-active-row-test", theme_setting as u8)),
                    &mut focus,
                    &mut width,
                    &mut collapsed,
                    false,
                    &mut GroupBy::default(),
                );
            });
            let (pill, colors) = painted_pill_for(&shapes, source_label(AppSource::Registry))
                .expect("Registry pill");
            assert_eq!(
                colors.border, tokens.accent,
                "{theme_setting:?}: bright border"
            );
            assert!(
                shapes.iter().any(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) => {
                        rect.fill == tokens.selection
                            && rect.rect.contains(pill.center())
                            && rect.rect.width() > pill.width()
                    }
                    _ => false,
                }),
                "{theme_setting:?}: active source row lacks its selection tint"
            );
            assert!(
                shapes.iter().any(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) => {
                        rect.fill == tokens.accent
                            && (rect.rect.width() - 3.0).abs() < 0.01
                            && rect
                                .rect
                                .contains(Pos2::new(rect.rect.center().x, pill.center().y))
                    }
                    _ => false,
                }),
                "{theme_setting:?}: active source row lacks its left accent bar"
            );
            let check_strokes = shapes
                .iter()
                .filter(|clipped| match &clipped.shape {
                    egui::Shape::LineSegment { points, stroke }
                        if stroke.color == colors.text && (stroke.width - 1.4).abs() < 0.01 =>
                    {
                        pill.contains(points[0]) && pill.contains(points[1])
                    }
                    _ => false,
                })
                .count();
            assert!(
                check_strokes >= 2,
                "{theme_setting:?}: active source pill lacks its check indicator"
            );
        }
    }

    #[test]
    fn active_windows_component_pills_clear_count_and_only_in_both_themes() {
        use crate::test_support::{paint, THEMES};
        use rbu_core::AppEntry;

        for theme_setting in THEMES {
            let mut model = AppListModel::default();
            model.filters.show_windows_features = true;
            model.filters.show_windows_updates = true;
            let apps = SOURCE_FILTERS
                .iter()
                .enumerate()
                .map(|(index, (source, _))| {
                    AppEntry::new(
                        format!("windows-component-{index}"),
                        format!("Windows Component App {index}"),
                        *source,
                    )
                })
                .collect();
            model.set_apps(apps);
            model.filters.sources = vec![AppSource::WindowsFeature];
            model.recompute();
            let mut width = SIDEBAR_WIDTH_DEFAULT;
            let mut collapsed = false;
            let mut focus = false;
            let shapes = paint(960.0, 1400.0, theme_setting, |ui| {
                let _ = show_panel(
                    ui,
                    &mut model,
                    Id::new(("sidebar-windows-crowding-test", theme_setting as u8)),
                    &mut focus,
                    &mut width,
                    &mut collapsed,
                    false,
                    &mut GroupBy::default(),
                );
            });
            let row_right =
                SIDEBAR_WIDTH_DEFAULT - f32::from(SIDEBAR_PAD_X) - SIDEBAR_SCROLL_GUTTER;
            for label in ["Windows feature", "Windows update"] {
                let (pill, _) = painted_pill_for(&shapes, label)
                    .unwrap_or_else(|| panic!("{theme_setting:?}: missing {label} pill"));
                let mut only_rect = None;
                let mut count_rect = None;
                for clipped in &shapes {
                    let egui::Shape::Text(text) = &clipped.shape else {
                        continue;
                    };
                    let rect = Rect::from_min_size(text.pos, text.galley.size());
                    if (rect.center().y - pill.center().y).abs() > 8.0 {
                        continue;
                    }
                    if text.galley.text() == "Only" {
                        only_rect = Some(rect);
                    } else if !text.galley.text().is_empty()
                        && text.galley.text().chars().all(|ch| ch.is_ascii_digit())
                    {
                        count_rect = Some(rect);
                    }
                }
                let only_rect =
                    only_rect.unwrap_or_else(|| panic!("{theme_setting:?}: {label} has no Only"));
                let count_rect =
                    count_rect.unwrap_or_else(|| panic!("{theme_setting:?}: {label} has no count"));
                assert!(
                    pill.right() <= count_rect.left() + 0.5
                        && count_rect.right() <= only_rect.left() + 0.5
                        && pill.left() >= 12.0
                        && only_rect.right() <= row_right + 0.5,
                    "{theme_setting:?}: {label} crowds its count/Only: pill {pill:?}, count {count_rect:?}, Only {only_rect:?}, row_right {row_right}"
                );
            }
        }
    }

    #[test]
    fn windows_component_rows_clear_two_digit_counts_at_minimum_sidebar_width() {
        use crate::test_support::{paint, THEMES};
        use rbu_core::AppEntry;

        for theme_setting in THEMES {
            let mut model = AppListModel::default();
            model.filters.show_windows_features = true;
            model.filters.show_windows_updates = true;
            let mut apps: Vec<AppEntry> = (0..22)
                .map(|index| {
                    AppEntry::new(
                        format!("feature-{index}"),
                        format!("Windows Feature {index}"),
                        AppSource::WindowsFeature,
                    )
                })
                .collect();
            apps.extend((0..3).map(|index| {
                AppEntry::new(
                    format!("update-{index}"),
                    format!("Windows Update {index}"),
                    AppSource::WindowsUpdate,
                )
            }));
            model.set_apps(apps);
            model.recompute();

            for width in [SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_MIN] {
                let mut width_value = width;
                let mut collapsed = false;
                let mut focus = false;
                let shapes = paint(960.0, 1400.0, theme_setting, |ui| {
                    let _ = show_panel(
                        ui,
                        &mut model,
                        Id::new(("sidebar-windows-min-width", theme_setting as u8)),
                        &mut focus,
                        &mut width_value,
                        &mut collapsed,
                        false,
                        &mut GroupBy::default(),
                    );
                });
                let row_right = width - f32::from(SIDEBAR_PAD_X) - SIDEBAR_SCROLL_GUTTER;
                for (label, expected_count) in [("Windows feature", "22"), ("Windows update", "3")]
                {
                    let (pill, _) = painted_pill_for(&shapes, label)
                        .unwrap_or_else(|| panic!("{theme_setting:?}: missing {label} pill"));
                    let mut only_rect = None;
                    let mut count_rect = None;
                    for clipped in &shapes {
                        let egui::Shape::Text(text) = &clipped.shape else {
                            continue;
                        };
                        let rect = Rect::from_min_size(text.pos, text.galley.size());
                        if (rect.center().y - pill.center().y).abs() > 8.0 {
                            continue;
                        }
                        if text.galley.text() == "Only" {
                            only_rect = Some(rect);
                        } else if text.galley.text() == expected_count {
                            count_rect = Some(rect);
                        }
                    }
                    let only_rect = only_rect
                        .unwrap_or_else(|| panic!("{theme_setting:?}: {label} has no Only"));
                    let count_rect = count_rect.unwrap_or_else(|| {
                        panic!("{theme_setting:?}: {label} has no count {expected_count}")
                    });
                    assert!(
                        pill.right() <= count_rect.left() + 0.5
                            && count_rect.right() <= only_rect.left() + 0.5
                            && pill.left() >= 12.0
                            && only_rect.right() <= row_right + 0.5,
                        "{theme_setting:?} width {width}: {label} crowds its count/Only: \
                         pill {pill:?}, count {count_rect:?}, Only {only_rect:?}, \
                         row_right {row_right}"
                    );
                }
            }
        }
    }
}

//! Collapsible left sidebar for the Startup tab. Shares the Applications
//! panel shell, section typography, pill button geometry, and source-row
//! layout; Startup search and filters live here so the action toolbar only
//! carries commands.

use super::*;
use crate::state::startup::{scope_label, source_label, startup_source_index, STARTUP_SOURCES};
use crate::ui::sidebar::{legend_row_optional, section_title, show_panel_shell, source_row_colors};
use crate::ui::{chip_toned, pill_button};

fn inactive_pill(tokens: &theme::Tokens, included: bool) -> theme::PillColors {
    if !included {
        return theme::PillColors {
            fill: tokens.surface_subtle,
            border: tokens.border,
            text: tokens.text_faint,
        };
    }
    theme::PillColors {
        fill: egui::Color32::TRANSPARENT,
        border: tokens.border,
        text: tokens.text_muted,
    }
}

pub(crate) fn show_panel(
    root: &mut Ui,
    state: &mut StartupUiState,
    width: &mut f32,
    collapsed: &mut bool,
    force_collapsed: bool,
) -> bool {
    let (layout_changed, _) = show_panel_shell(
        root,
        width,
        collapsed,
        force_collapsed,
        |ui, tokens, row_width| {
            ui.scope(|ui| {
                ui.set_width(row_width);
                let response = crate::ui::toolbar::sidebar_search_field_with(
                    ui,
                    egui::Id::new("rbu-startup-search"),
                    &mut state.query,
                    "Search startup entries…",
                    "Search startup entries…",
                    "Search startup…",
                    &mut state.focus_search,
                );
                if !state.query.is_empty() && ghost_button(ui, "Clear").clicked() {
                    state.query.clear();
                }
                let _ = response;
            });
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_min_width(row_width);
                    ui.set_max_width(row_width);
                    let counts = state.sidebar_counts();

                    section_title(ui, "STATUS");
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if chip_toned(
                            ui,
                            state.filters.enabled == Some(true),
                            Tone::Success,
                            &format!("Enabled {}", counts.enabled),
                            "Show only entries that start with Windows",
                        )
                        .clicked()
                        {
                            state.filters.enabled = (state.filters.enabled != Some(true))
                                .then_some(true);
                        }
                        if chip_toned(
                            ui,
                            state.filters.enabled == Some(false),
                            Tone::Neutral,
                            &format!("Disabled {}", counts.disabled),
                            "Show only entries that are switched off",
                        )
                        .clicked()
                        {
                            state.filters.enabled = (state.filters.enabled != Some(false))
                                .then_some(false);
                        }
                        if state.warning_count() > 0
                            && chip_toned(
                                ui,
                                state.filters.warnings_only,
                                Tone::Warning,
                                &format!("Warnings {}", counts.warnings),
                                "Show only entries with startup warnings",
                            )
                            .clicked()
                        {
                            state.filters.warnings_only = !state.filters.warnings_only;
                        }
                    });

                    section_title(ui, "SCOPE");
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let filter_active = state.filters.scope.is_some();
                        for (scope, count, tooltip) in [
                            (StartupScope::User, counts.user, "Show only current-user entries"),
                            (
                                StartupScope::Machine,
                                counts.machine,
                                "Show only machine-wide entries",
                            ),
                        ] {
                            let active = state.filters.scope == Some(scope);
                            let included = !filter_active || active;
                            let colors = if active {
                                tokens.startup_scope_pill(scope)
                            } else {
                                inactive_pill(tokens, included)
                            };
                            if pill_button(
                                ui,
                                &format!("{} {count}", scope_label(scope)),
                                colors,
                                active,
                                tooltip,
                            )
                            .clicked()
                            {
                                state.filters.scope =
                                    (state.filters.scope != Some(scope)).then_some(scope);
                            }
                        }
                    });

                    let active = state.filters.active_count();
                    if active > 0 {
                        ui.add_space(4.0);
                        if ghost_button(ui, format!("Clear filters ({active})"))
                            .on_hover_text("Show every startup entry again")
                            .clicked()
                        {
                            state.filters = StartupFilters::default();
                        }
                    }

                    let _ = ui.push_id("startup-sidebar-sources", |ui| {
                        section_title(ui, "SOURCES");
                        for source in STARTUP_SOURCES {
                            let label = source_label(source);
                            let full = source.label();
                            let filter_active = state.filters.sources != 0;
                            let active = state.filters.source_active(source);
                            let included = !filter_active || active;
                            let only_active = state.filters.source_is_only(source);
                            let count = counts.sources[startup_source_index(source)];
                            let (toggled, only) = source_row_colors(
                                ui,
                                label,
                                tokens.startup_source_pill(source),
                                included,
                                filter_active,
                                only_active,
                                count,
                                &format!("Toggle the {full} source filter"),
                                &format!("{full} is excluded — click to include it"),
                                &format!("Show only {full}"),
                                &format!(
                                    "{count} {full} startup entries match the current search and filters"
                                ),
                            );
                            if toggled {
                                state.filters.toggle_source(source);
                            }
                            if only {
                                if state.filters.source_is_only(source) {
                                    state.filters.clear_sources();
                                } else {
                                    state.filters.only_source(source);
                                }
                            }
                        }
                    });

                    let _ = ui.push_id("startup-sidebar-legend", |ui| {
                        section_title(ui, "COLOR LEGEND");
                        legend_row_optional(
                            ui,
                            "Enabled",
                            Some(tokens.rail_success),
                            "Enabled entries carry a green status rail",
                        );
                        legend_row_optional(
                            ui,
                            "Warning",
                            Some(tokens.rail_warning),
                            "Enabled entries with missing targets carry an amber warning rail",
                        );
                        legend_row_optional(
                            ui,
                            "Disabled",
                            None,
                            "Disabled entries carry no status rail",
                        );
                    });
                });
        },
    );
    layout_changed
}

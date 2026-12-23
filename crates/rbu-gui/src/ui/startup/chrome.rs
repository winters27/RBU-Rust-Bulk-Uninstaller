//! Startup chrome: the unified command and filter bar, loading and warning
//! cards, and empty states.
//!
//! The bar is the Applications bar with startup actions on the right: same
//! search field, same chip groups and divider, same fixed wrap threshold, so both
//! tabs start at the same vertical offset.

use super::*;
use crate::ui::toolbar::{rescan_button, stacks};

/// What the command bar asked the view to apply after the paint.
#[derive(Default)]
pub(super) struct BarOutput {
    pub rescan: bool,
    pub uninstall: bool,
    pub action: Option<BulkAction>,
    pub restart_as_admin: bool,
}

pub(super) fn loading_card(ui: &mut Ui, tokens: &theme::Tokens) {
    egui::Frame::new()
        .fill(tokens.surface)
        .stroke(egui::Stroke::new(1.0, tokens.border))
        .corner_radius(6)
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Loading startup entries…")
                        .size(12.0)
                        .color(tokens.text_muted),
                );
            });
        });
}

pub(super) fn warnings(ui: &mut Ui, listing: &StartupListing, tokens: &theme::Tokens) {
    egui::Frame::new()
        .fill(tokens.warning_soft)
        .stroke(egui::Stroke::new(1.0, tokens.warning_border))
        .corner_radius(4)
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            egui::CollapsingHeader::new(
                RichText::new(format!("Startup warnings ({})", listing.failures.len()))
                    .size(12.0)
                    .color(tokens.warning),
            )
            .default_open(false)
            .show(ui, |ui| {
                for failure in &listing.failures {
                    ui.label(
                        RichText::new(format!("{}: {}", failure.source.label(), failure.message))
                            .size(12.0)
                            .color(tokens.text),
                    );
                }
            });
        });
}

/// The shared command and filter bar plus the startup bulk actions.
pub(super) fn toolbar(
    ui: &mut Ui,
    state: &mut StartupUiState,
    plan: &BulkPlan,
    owner: Option<&str>,
) -> BarOutput {
    let mut output = BarOutput::default();
    // The shared fixed threshold reserves the worst-case command and filter
    // labels; the decision depends only on viewport width.
    let stacked = stacks(ui.available_width());

    if ui.available_width() < 800.0 {
        ui.horizontal(|ui| search_cluster(ui, state));
        ui.horizontal_wrapped(|ui| filter_cluster(ui, state));
        ui.horizontal(|ui| action_cluster(ui, state, plan, owner, &mut output));
    } else if stacked {
        ui.horizontal(|ui| {
            search_cluster(ui, state);
            action_cluster(ui, state, plan, owner, &mut output);
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            filter_cluster(ui, state);
        });
    } else {
        ui.horizontal(|ui| {
            search_cluster(ui, state);
            filter_cluster(ui, state);
            // Last: the right-to-left child claims the remaining width.
            action_cluster(ui, state, plan, owner, &mut output);
        });
    }

    if plan.skipped > 0 {
        elevation_notice(ui, plan, &mut output);
    }
    output
}

fn search_cluster(ui: &mut Ui, state: &mut StartupUiState) {
    search_field(
        ui,
        egui::Id::new("rbu-startup-search"),
        &mut state.query,
        "Search startup entries…",
        &mut state.focus_search,
    );
    if !state.query.is_empty() && ghost_button(ui, "Clear").clicked() {
        state.query.clear();
    }
}

fn filter_cluster(ui: &mut Ui, state: &mut StartupUiState) {
    let tokens = *theme::tokens(ui);
    if neutral_toggle_chip(
        ui,
        state.filters.enabled == Some(true),
        "Enabled",
        "Show only entries that start with Windows",
    )
    .clicked()
    {
        state.filters.enabled = (state.filters.enabled != Some(true)).then_some(true);
    }
    if neutral_toggle_chip(
        ui,
        state.filters.enabled == Some(false),
        "Disabled",
        "Show only entries that are switched off",
    )
    .clicked()
    {
        state.filters.enabled = (state.filters.enabled != Some(false)).then_some(false);
    }

    // The same 1 x 16px rule Applications uses between its chip families.
    ui.add_space(2.0);
    let (rule, _) = ui.allocate_exact_size(Vec2::new(1.0, 16.0), Sense::hover());
    ui.painter().rect_filled(rule, 0.0, tokens.border);
    ui.add_space(2.0);

    if neutral_toggle_chip(
        ui,
        state.filters.scope == Some(StartupScope::User),
        "User",
        "Show only current-user entries",
    )
    .clicked()
    {
        state.filters.scope =
            (state.filters.scope != Some(StartupScope::User)).then_some(StartupScope::User);
    }
    if neutral_toggle_chip(
        ui,
        state.filters.scope == Some(StartupScope::Machine),
        "Machine",
        "Show only machine-wide entries",
    )
    .clicked()
    {
        state.filters.scope =
            (state.filters.scope != Some(StartupScope::Machine)).then_some(StartupScope::Machine);
    }

    let active = state.filters.active_count();
    if active > 0
        && ghost_button(ui, format!("Clear filters ({active})"))
            .on_hover_text("Show every startup entry again")
            .clicked()
    {
        state.filters = StartupFilters::default();
    }
}

fn action_cluster(
    ui: &mut Ui,
    state: &mut StartupUiState,
    plan: &BulkPlan,
    owner: Option<&str>,
    output: &mut BarOutput,
) {
    let selected = state.selection.count();
    let busy = state.busy;
    let blocked = selected > 0 && plan.is_empty();
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let label = if selected == 1 {
            "Remove entry".to_owned()
        } else if selected > 0 {
            format!("Remove entries ({selected})")
        } else {
            "Remove entries".to_owned()
        };
        let delete = ui
            .add_enabled_ui(!busy && selected > 0 && !blocked, |ui| {
                danger_button(ui, label)
            })
            .inner;
        let delete = if blocked {
            delete.on_disabled_hover_text(MACHINE_ELEVATION_REASON)
        } else if selected == 0 {
            delete.on_disabled_hover_text("Select startup entries to remove")
        } else {
            delete.on_hover_text(
                "Review removal of startup entries without running an app uninstaller.",
            )
        };
        if delete.clicked() {
            output.action = Some(BulkAction::Delete);
        }

        let rescan = ui
            .add_enabled_ui(!state.loading, |ui| rescan_button(ui, state.loading))
            .inner;
        if rescan
            .on_hover_text(if state.loading {
                "Reloading startup entries…"
            } else {
                "Reload startup entries (F5)"
            })
            .clicked()
        {
            output.rescan = true;
        }

        if let Some(name) = owner {
            output.uninstall = ui
                .add_enabled_ui(!busy && !state.loading, |ui| {
                    secondary_button(ui, "Uninstall app…")
                })
                .inner
                .on_hover_text(format!("Review uninstalling {name}"))
                .clicked();
        }

        // Present only with a selection, mirroring `Export selected` next to the
        // Applications Rescan.
        if selected > 0 {
            for (action, label) in [
                (BulkAction::Disable, "Disable"),
                (BulkAction::Enable, "Enable"),
            ] {
                let button = ui
                    .add_enabled_ui(!busy && !blocked, |ui| secondary_button(ui, label))
                    .inner;
                let button = if blocked {
                    button.on_disabled_hover_text(MACHINE_ELEVATION_REASON)
                } else {
                    button.on_hover_text(match action {
                        BulkAction::Enable => "Start every selected entry with Windows",
                        _ => "Stop every selected entry from starting with Windows",
                    })
                };
                if button.clicked() {
                    output.action = Some(action);
                }
            }
        }
    });
}

/// Compact administration notice under the bar, never a banner over the table.
fn elevation_notice(ui: &mut Ui, plan: &BulkPlan, output: &mut BarOutput) {
    let tokens = *theme::tokens(ui);
    let text = if plan.skipped == 1 {
        "1 machine-wide entry needs administrator".to_owned()
    } else {
        format!("{} machine-wide entries need administrator", plan.skipped)
    };
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(tokens.warning_soft)
        .stroke(egui::Stroke::new(1.0, tokens.warning_border))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(text).size(11.5).color(tokens.warning))
                    .on_hover_text(MACHINE_ELEVATION_REASON);
                if ghost_button(ui, "Restart as admin")
                    .on_hover_text("Relaunch RBU elevated to reach machine-wide entries")
                    .clicked()
                {
                    output.restart_as_admin = true;
                }
            });
        });
}

pub(super) fn filtered_empty(ui: &mut Ui, state: &mut StartupUiState, tokens: &theme::Tokens) {
    let mut cleared = false;
    egui::Frame::new()
        .fill(tokens.surface)
        .stroke(egui::Stroke::new(1.0, tokens.border))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(120.0);
            ui.vertical_centered(|ui| {
                ui.add_space(18.0);
                ui.label(theme::semibold("No startup entries match", 13.0));
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Adjust the search or clear the filter chips.")
                        .size(12.0)
                        .color(tokens.text_muted),
                );
                ui.add_space(8.0);
                if ghost_button(ui, "Clear search and filters").clicked() {
                    cleared = true;
                }
            });
        });
    if cleared {
        state.query.clear();
        state.filters = StartupFilters::default();
    }
}

pub(super) fn empty_hint(ui: &mut Ui) {
    let tokens = *theme::tokens(ui);
    egui::Frame::new()
        .fill(tokens.surface)
        .stroke(egui::Stroke::new(1.0, tokens.border))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(140.0);
            ui.vertical_centered(|ui| {
                ui.add_space(24.0);
                ui.label(theme::semibold("No startup entries found", 14.0));
                ui.add_space(2.0);
                ui.label(
                    RichText::new(
                        "No Run keys, Startup folder items, or scheduled tasks were found.",
                    )
                    .size(12.0)
                    .color(tokens.text_muted),
                );
            });
        });
}

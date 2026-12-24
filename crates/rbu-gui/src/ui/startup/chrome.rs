//! Startup chrome: the action toolbar, warning banner, loading card, and empty
//! states. Search and filters live in the collapsible left sidebar.

use super::*;
use crate::ui::toolbar::{rescan_button, sidebar_toggle_button};

/// What the command bar asked the view to apply after the paint.
#[derive(Default)]
pub(super) struct BarOutput {
    pub rescan: bool,
    pub uninstall: bool,
    pub action: Option<BulkAction>,
    pub restart_as_admin: bool,
    pub toggle_sidebar: bool,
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

pub(super) fn warnings(
    ui: &mut Ui,
    listing: &StartupListing,
    warning_ids: &BTreeSet<String>,
    tokens: &theme::Tokens,
) -> bool {
    let missing: Vec<&StartupEntry> = listing
        .entries
        .iter()
        .filter(|entry| warning_ids.contains(&entry.id))
        .collect();
    let total = listing.failures.len() + missing.len();
    if total == 0 {
        return false;
    }
    egui::Frame::new()
        .fill(tokens.warning_soft)
        .stroke(egui::Stroke::new(1.0, tokens.warning_border))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::CollapsingHeader::new(
                RichText::new(format!("Startup warnings ({total})"))
                    .size(12.0)
                    .strong()
                    .color(tokens.warning),
            )
            .id_salt("startup-warnings")
            .default_open(false)
            .show_background(false)
            .show(ui, |ui| {
                for failure in &listing.failures {
                    ui.label(
                        RichText::new(format!("{}: {}", failure.source.label(), failure.message))
                            .size(12.0)
                            .color(tokens.text),
                    );
                }
                for entry in &missing {
                    let target = entry
                        .missing_target
                        .clone()
                        .or_else(|| rbu_core::util::exe_path_from_command(&entry.command));
                    let reason = match target {
                        Some(path) => {
                            format!("{}: target not found ({})", entry.name, path.display())
                        }
                        None => format!("{}: missing startup command", entry.name),
                    };
                    ui.label(RichText::new(reason).size(12.0).color(tokens.text));
                }
            });
        });
    true
}

/// Applications-style action bar: the sidebar collapse toggle on the left and
/// the Startup actions right-aligned, matching the Applications toolbars.
pub(super) fn toolbar(
    ui: &mut Ui,
    state: &mut StartupUiState,
    plan: &BulkPlan,
    sidebar_collapsed: bool,
    owner: Option<&str>,
) -> BarOutput {
    let mut output = BarOutput::default();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if sidebar_toggle_button(ui, sidebar_collapsed).clicked() {
            output.toggle_sidebar = true;
        }
        action_cluster(ui, state, plan, owner, &mut output);
    });

    if plan.skipped > 0 {
        elevation_notice(ui, plan, &mut output);
    }
    output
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

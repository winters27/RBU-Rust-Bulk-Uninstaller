//! Done state: the result statistic grid and closing actions.

use super::*;

fn stat(ui: &mut Ui, label: &str, value: usize, tone: Tone) {
    let tokens = *theme::tokens(ui);
    egui::Frame::new()
        .fill(tokens.sunken)
        .stroke(egui::Stroke::new(1.0, tokens.border))
        .corner_radius(6)
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_width(120.0);
            ui.label(
                RichText::new(value.to_string())
                    .font(egui::FontId::new(18.0, theme::semibold_family()))
                    .color(crate::ui::tone_color(ui, tone)),
            );
            ui.label(RichText::new(label).size(11.0).color(tokens.text_muted));
        });
}

pub(super) fn show(
    ui: &mut Ui,
    wizard: &mut WizardState,
    commands: &Sender<GuiCommand>,
    elevated: bool,
    dead: &BTreeSet<String>,
) -> Option<Vec<String>> {
    let tokens = *theme::tokens(ui);
    let mut remove_dead = None;
    // Cloned: the opt-in action below mutates the wizard while the report is
    // still being rendered.
    if let Some(report) = wizard.cleanup.clone() {
        let recycled = report
            .results
            .iter()
            .filter(|result| result.status == CleanupStatus::Recycled)
            .count();
        let cleaned = report
            .results
            .iter()
            .filter(|result| result.status == CleanupStatus::Cleaned)
            .count();
        let scheduled = report.scheduled_on_reboot();
        let failed = report
            .results
            .iter()
            .filter(|result| result.status == CleanupStatus::Failed)
            .count();
        ui.horizontal(|ui| {
            section_title(ui, "Cleanup report");
            super::leftovers::rescan_button(ui, wizard, commands);
        });
        if wizard.leftover_scanning {
            return None;
        }
        if !wizard.partial.is_empty() {
            let (count, total, _) = wizard.selection_totals();
            ui.label(format!(
                "{} items kept by choice. Each result represents a file or a whole folder.",
                total - count
            ));
        }
        if let Some(skipped) = report
            .results
            .iter()
            .find(|r| r.status == CleanupStatus::Skipped)
        {
            let count = report
                .results
                .iter()
                .filter(|r| r.status == CleanupStatus::Skipped)
                .count();
            notice(
                ui,
                Tone::Warning,
                &format!("Skipped {count}. {}", skipped.message),
            );
        }
        ui.add_space(6.0);
        ui.columns(4, |columns| {
            stat(&mut columns[0], "Deleted", cleaned, Tone::Success);
            stat(&mut columns[1], "Recycled", recycled, Tone::Success);
            stat(
                &mut columns[2],
                "Scheduled for reboot",
                scheduled,
                if scheduled > 0 {
                    Tone::Warning
                } else {
                    Tone::Neutral
                },
            );
            stat(
                &mut columns[3],
                "Failed",
                failed,
                if failed > 0 {
                    Tone::Danger
                } else {
                    Tone::Neutral
                },
            );
        });
        if scheduled > 0 {
            ui.add_space(6.0);
            notice(
                ui,
                Tone::Warning,
                &format!(
                    "{scheduled} locked item(s) will be removed on the next restart. RBU will not reboot automatically."
                ),
            );
        }
        if let Some(directory) = &report.backup_directory {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Registry backup: {}", directory.display()))
                        .size(11.0)
                        .color(tokens.text_muted),
                );
                if secondary_button(ui, "Open backup folder")
                    .on_hover_text("Open the backup folder in Explorer")
                    .clicked()
                {
                    let _ = commands.send(GuiCommand::OpenFolder {
                        path: directory.clone(),
                    });
                }
            });
        }
        if report.aborted {
            ui.add_space(6.0);
            notice(
                ui,
                Tone::Danger,
                "Cleanup aborted before deleting candidates. Check the backup directory and permissions.",
            );
        }
        ui.add_space(8.0);
        // Locked leftovers are the one failure a reboot fixes, so the Done
        // screen offers it explicitly, with the elevation it needs.
        let locked: Vec<String> = wizard
            .locked_leftovers()
            .iter()
            .map(|candidate| candidate.id.clone())
            .collect();
        if !locked.is_empty() && wizard.finder_name.is_some() {
            notice(
                ui,
                Tone::Warning,
                "Close the programs using these files, then run Find leftovers again.",
            );
        } else if !locked.is_empty() {
            let count = locked.len();
            card(ui, |ui| {
                ui.label(theme::semibold("Locked files can still be removed", 12.0));
                ui.label(
                    RichText::new(format!(
                        "{count} locked leftover(s) were skipped because a running process holds them open. Retry with \"Schedule locked items for deletion on reboot\" enabled as Administrator; Windows removes them only after the next restart."
                    ))
                    .size(11.0)
                    .color(tokens.text_muted),
                );
                if !elevated {
                    ui.add_space(4.0);
                    notice(
                        ui,
                        Tone::Warning,
                        "Requires Administrator privileges. Restart RBU as administrator to schedule these items for deletion on reboot.",
                    );
                }
                ui.add_space(6.0);
                let label = format!("Schedule {count} locked file(s) for deletion on reboot");
                let clicked = ui
                    .add_enabled_ui(elevated && !wizard.cleanup_pending, |ui| {
                        secondary_button(ui, label)
                    })
                    .inner
                    .clicked();
                if clicked
                    && wizard.begin_reboot_schedule()
                    && commands
                        .send(GuiCommand::Cleanup {
                            choices: locked
                                .into_iter()
                                .map(|id| (id, rbu_core::junk::CleanupChoice::Whole))
                                .collect(),
                            backup_registry: false,
                            allow_risky: false,
                            delete_on_reboot: true,
                        })
                        .is_err()
                {
                    // The worker channel is gone: clear the spinner instead of
                    // leaving the action looking busy forever.
                    wizard.on_cleanup_failure("The engine worker is not running".to_owned());
                }
                if wizard.cleanup_pending {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("Scheduling deletion on reboot…")
                                .size(11.0)
                                .color(tokens.text_muted),
                        );
                    });
                }
            });
        }
        if !report.results.is_empty() {
            card(ui, |ui| {
                ScrollArea::vertical().max_height(260.0).show_rows(
                    ui,
                    24.,
                    report.results.len(),
                    |ui, range| {
                        for result in &report.results[range] {
                            ui.allocate_ui_with_layout(
                                egui::vec2(ui.available_width(), 24.),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(96., 24.),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            badge(
                                                ui,
                                                cleanup_status_label(result.status),
                                                cleanup_status_tone(result.status),
                                                &result.message,
                                            );
                                        },
                                    );
                                    ui.add_sized(
                                        egui::vec2(122., 24.),
                                        egui::Label::new(
                                            RichText::new(result.kind.label())
                                                .size(11.)
                                                .color(tokens.text_muted),
                                        )
                                        .truncate(),
                                    );
                                    ui.add(egui::Label::new(&result.display).truncate())
                                        .on_hover_text(format!(
                                            "{}\n{}",
                                            result.display, result.message
                                        ));
                                },
                            );
                        }
                    },
                );
            });
        }
    } else {
        let succeeded = wizard
            .results
            .iter()
            .filter(|result| {
                matches!(
                    result.status,
                    QueueItemStatus::Succeeded | QueueItemStatus::RebootRequired
                )
            })
            .count();
        let failed = wizard
            .results
            .iter()
            .filter(|result| {
                matches!(
                    result.status,
                    QueueItemStatus::Failed | QueueItemStatus::TimedOut | QueueItemStatus::Skipped
                )
            })
            .count();
        section_title(ui, "Uninstall summary");
        ui.add_space(6.0);
        ui.columns(2, |columns| {
            stat(&mut columns[0], "Succeeded", succeeded, Tone::Success);
            stat(
                &mut columns[1],
                "Failed",
                failed,
                if failed > 0 {
                    Tone::Danger
                } else {
                    Tone::Neutral
                },
            );
        });
        if wizard.aborted {
            ui.add_space(6.0);
            notice(ui, Tone::Warning, "The queue was aborted.");
        }
        let failures: Vec<_> = wizard
            .results
            .iter()
            .filter(|result| {
                matches!(
                    result.status,
                    QueueItemStatus::Failed | QueueItemStatus::TimedOut | QueueItemStatus::Skipped
                )
            })
            .collect();
        if !failures.is_empty() {
            ui.add_space(8.0);
            card(ui, |ui| {
                for result in failures {
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            result.display_name,
                            result.message.as_deref().unwrap_or("failed")
                        ))
                        .size(12.0)
                        .color(tokens.danger),
                    );
                }
            });
        }
    }
    ui.add_space(10.0);
    action_row(ui, |ui| {
        if primary_button(ui, "Close").clicked() {
            wizard.close();
        }
        let dead_failed = wizard.dead_registry_failed_ids(dead);
        if !dead_failed.is_empty() {
            let label = dead_action_label(dead_failed.len());
            if secondary_button(ui, label).clicked() {
                wizard.close();
                remove_dead = Some(dead_failed);
            }
        }
    });
    remove_dead
}

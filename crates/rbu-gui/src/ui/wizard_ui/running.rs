//! Progress stage: fraction, progress bar, log, and per-app results.

use super::*;

const LOG_COPY_CONFIRMATION: std::time::Duration = std::time::Duration::from_millis(1500);

/// Detail line for one result: the installer message when present, otherwise
/// the exit code. A launch that never produced a process has neither, and the
/// cell stays empty instead of printing `None`.
fn result_detail(result: &QueueResult) -> String {
    if let Some(message) = result
        .message
        .as_deref()
        .filter(|message| !message.is_empty())
    {
        return message.to_owned();
    }
    match result.exit_code {
        Some(code) => format!("exit {code}"),
        None => String::new(),
    }
}

fn active_row(
    ui: &mut Ui,
    wizard: &WizardState,
    app_id: &str,
    started: std::time::Instant,
) -> bool {
    let tokens = *theme::tokens(ui);
    let confirm_id = egui::Id::new(("confirm-end", app_id, started));
    let can_stop = wizard.can_terminate_app(app_id);
    let confirming = can_stop && ui.data(|d| d.get_temp::<bool>(confirm_id).unwrap_or(false));
    let name = wizard.app_display_name(app_id);
    let msi = wizard.apps.iter().any(|a| {
        a.id == app_id
            && (a.installer_type == rbu_core::InstallerType::Msi || a.source == AppSource::Msi)
    });
    let seconds = started.elapsed().as_secs();
    ui.horizontal(|ui| {
        ui.spinner();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if can_stop && !confirming {
                let response = secondary_button(ui, "End process").on_hover_text(
                    "Use only if the uninstaller is stuck. Stopping it can leave a partial installation.",
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        format!("End process for {name}"),
                    )
                });
                if response.clicked() {
                    ui.data_mut(|d| d.insert_temp(confirm_id, true));
                }
            }
            let time = format!("{}:{:02} elapsed", seconds / 60, seconds % 60);
            ui.label(RichText::new(time).monospace().size(11.5).color(tokens.text_muted));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(theme::semibold(&name, 13.0)).truncate())
                    .on_hover_text(name);
            });
        });
    });
    if confirming {
        ui.label("Stopping the uninstaller can leave a partial installation.");
        if msi {
            ui.label("Windows Installer may continue in the background.");
        }
        return ui
            .horizontal(|ui| {
                if secondary_button(ui, "Keep waiting").clicked() {
                    ui.data_mut(|d| d.remove::<bool>(confirm_id));
                }
                danger_button(ui, "Stop uninstaller").clicked()
            })
            .inner;
    }
    if wizard.stop_pending(app_id) {
        ui.label("Stop requested. Waiting for the uninstaller to exit…");
    } else if msi {
        ui.label(
            RichText::new("Waiting for Windows Installer to finish. This can take a few minutes.")
                .size(12.0)
                .color(tokens.text_muted),
        );
    }
    false
}

pub(super) fn show(
    ui: &mut Ui,
    wizard: &mut WizardState,
    commands: &Sender<GuiCommand>,
    dead: &BTreeSet<String>,
) -> Option<Vec<String>> {
    let tokens = *theme::tokens(ui);
    if wizard.is_force() {
        // Force mode never has a native queue: there is nothing to abort or
        // skip, and vendor-uninstaller results are not produced. Show only the
        // leftover-scanning progress state.
        ui.label(theme::semibold(
            if wizard.leftover_scanning {
                "Force scanning leftovers…"
            } else {
                "Starting Force Uninstall…"
            },
            13.0,
        ));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                RichText::new(
                    "Native uninstaller skipped. Scanning only for detected leftover files, registry keys, and shortcuts.",
                )
                .size(12.0)
                .color(tokens.text_muted),
            );
        });
        ui.add_space(8.0);
        return None;
    }
    let queue_finished = wizard.queue_finished();
    let mut remove_dead = None;
    if wizard.total > 1 {
        let fraction = (wizard.finished as f32 / wizard.total as f32).clamp(0.0, 1.0);
        ui.add(egui::ProgressBar::new(fraction).text(format!(
            "{} of {} apps finished",
            wizard.finished, wizard.total
        )));
        ui.add_space(6.0);
    } else if !queue_finished
        && wizard.active_running_apps.is_empty()
        && wizard.retrying_apps.is_empty()
    {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(if wizard.finished == 0 {
                "Preparing uninstall…"
            } else {
                "Finishing uninstall…"
            });
        });
    }
    let single_native = wizard.total == 1
        && wizard
            .active_running_apps
            .keys()
            .any(|id| wizard.can_terminate_app(id) || wizard.stop_pending(id));
    if !queue_finished && !single_native {
        ui.horizontal(|ui| {
            if danger_button(ui, "Abort")
                .on_hover_text("Stop the queue now and request termination of running uninstallers. This can leave partial installations.")
                .clicked()
            {
                let _ = commands.send(GuiCommand::QueueControl(QueueControl::Abort));
            }
            // SkipCurrent is consumed by whichever worker polls first.
            if wizard.total > 1
                && wizard.options.parallel_non_msi <= 1
                && wizard.active_running_apps.len() == 1
                && secondary_button(ui, "Skip current")
                    .on_hover_text("Interrupt this uninstaller and continue with the queue")
                    .clicked()
            {
                let _ = commands.send(GuiCommand::QueueControl(QueueControl::SkipCurrent));
            }
        });
    }
    if wizard.queue_running && !wizard.is_force() {
        let mut retry_target: Option<String> = None;
        let mut terminate_target: Option<String> = None;
        ui.add_space(6.0);
        egui::Frame::new()
            .fill(tokens.surface)
            .stroke(egui::Stroke::new(1.0, tokens.border))
            .corner_radius(6)
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                for (app_id, started) in &wizard.active_running_apps {
                    if active_row(ui, wizard, app_id, *started) {
                        terminate_target = Some(app_id.clone());
                    }
                }
                for app_id in wizard.retrying_apps.clone() {
                    let name = wizard.app_display_name(&app_id).to_owned();
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Retry wait: {name}"))
                                .size(12.0)
                                .color(tokens.text),
                        );
                        if wizard.can_retry_app(&app_id) {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let response = secondary_button(ui, "Retry")
                                    .on_hover_text("Wake the automatic retry wait immediately");
                                response.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        ui.is_enabled(),
                                        format!("Retry {name}"),
                                    )
                                });
                                if response.clicked() {
                                    retry_target = Some(app_id.clone());
                                }
                            });
                        }
                    });
                }
                let failed: Vec<(String, String)> = wizard
                    .results
                    .iter()
                    .filter(|result| wizard.can_retry_app(&result.app_id))
                    .map(|result| (result.app_id.clone(), result.display_name.clone()))
                    .collect();
                for (app_id, name) in failed {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Failed: {name}"))
                                .size(12.0)
                                .color(tokens.danger),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let response = secondary_button(ui, "Retry").on_hover_text(
                                "Re-enqueue this failed app (bounded manual retries)",
                            );
                            response.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    ui.is_enabled(),
                                    format!("Retry {name}"),
                                )
                            });
                            if response.clicked() {
                                retry_target = Some(app_id.clone());
                            }
                        });
                    });
                }
            });
        if let Some(app_id) = retry_target {
            wizard.note_retry_requested(&app_id);
            let _ = commands.send(GuiCommand::QueueControl(QueueControl::Retry { app_id }));
        }
        if let Some(app_id) = terminate_target {
            wizard.note_terminate_requested(&app_id);
            let _ = commands.send(GuiCommand::QueueControl(QueueControl::TerminateHung {
                app_id,
            }));
        }
    }
    ui.add_space(8.0);

    if queue_finished {
        let failed_count = wizard.failed_results().count();
        let succeeded = wizard.succeeded_count();
        let dead_failed = wizard.dead_registry_failed_ids(dead);
        if failed_count > 0 {
            notice(
                ui,
                Tone::Danger,
                &format!(
                    "{failed_count} uninstall(s) failed. Leftovers were only scanned for apps that uninstalled successfully."
                ),
            );
            ui.add_space(4.0);
            card(ui, |ui| {
                for result in wizard.failed_results() {
                    let exit = result
                        .exit_code
                        .map(|code| format!("exit {code}"))
                        .unwrap_or_else(|| "no exit code".into());
                    ui.label(
                        RichText::new(format!(
                            "{} — {} — {}",
                            result.display_name,
                            exit,
                            result.message.as_deref().unwrap_or("failed")
                        ))
                        .size(12.0)
                        .color(tokens.danger),
                    );
                }
            });
            ui.add_space(6.0);
        } else if succeeded == 0 {
            notice(
                ui,
                Tone::Warning,
                "No applications were uninstalled; leftovers were not scanned.",
            );
            ui.add_space(6.0);
        }
        let leftovers_ready = !wizard.leftover_scanning
            && (!wizard.leftovers.is_empty() || !wizard.leftover_failures.is_empty());
        action_row(ui, |ui| {
            if leftovers_ready {
                let review = primary_button(ui, "Review leftovers");
                if review.clicked() {
                    record_advance(ui, &review);
                    wizard.step = WizardStep::Leftovers;
                }
            }
            // Footer order is primary, secondary, ghost from the right edge in.
            if !dead_failed.is_empty() {
                let label = dead_action_label(dead_failed.len());
                if secondary_button(ui, label).clicked() {
                    wizard.close();
                    remove_dead = Some(dead_failed);
                }
            }
            if ghost_button(ui, "Close").clicked() {
                wizard.close();
            }
        });
        ui.add_space(8.0);
    }

    egui::Frame::new()
        .fill(tokens.sunken)
        .stroke(egui::Stroke::new(1.0, tokens.border))
        .corner_radius(6)
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Live log")
                        .size(11.0)
                        .color(tokens.text_muted),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let copy = ui
                        .add_enabled_ui(!wizard.log.is_empty(), |ui| ghost_button(ui, "Copy log"))
                        .inner;
                    if copy
                        .on_hover_text("Copy the full uninstall log to the clipboard")
                        .clicked()
                    {
                        ui.ctx().copy_text(wizard.log.join("\n"));
                        wizard.log_copied_at = Some(std::time::Instant::now());
                    }
                    if let Some(copied_at) = wizard.log_copied_at {
                        let elapsed = copied_at.elapsed();
                        if elapsed < LOG_COPY_CONFIRMATION {
                            ui.label(RichText::new("Copied").size(11.0).color(tokens.success));
                            ui.ctx()
                                .request_repaint_after(LOG_COPY_CONFIRMATION - elapsed);
                        } else {
                            wizard.log_copied_at = None;
                        }
                    }
                });
            });
            ui.add_space(2.0);
            ScrollArea::vertical()
                .stick_to_bottom(true)
                .max_height(220.0)
                .show(ui, |ui| {
                    for line in &wizard.log {
                        ui.label(
                            RichText::new(line)
                                .font(egui::FontId::monospace(11.5))
                                .color(tokens.text),
                        );
                    }
                });
        });

    if !wizard.results.is_empty() {
        ui.add_space(8.0);
        card(ui, |ui| {
            section_title(ui, "Results");
            ui.add_space(4.0);
            egui::Grid::new("wizard-results")
                .num_columns(3)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    for result in &wizard.results {
                        // A result without a message still needs a tooltip: an
                        // empty string pops an empty tooltip frame.
                        let tooltip = result
                            .message
                            .as_deref()
                            .filter(|message| !message.is_empty())
                            .unwrap_or_else(|| status_label(result.status));
                        badge(
                            ui,
                            status_label(result.status),
                            status_tone(result.status),
                            tooltip,
                        );
                        ui.label(&result.display_name);
                        ui.label(
                            RichText::new(result_detail(result))
                                .size(11.0)
                                .color(tokens.text_muted),
                        );
                        ui.end_row();
                    }
                });
        });
    }
    remove_dead
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_msi_shows_elapsed_time_without_implying_a_hang() {
        use crate::test_support::{texts, THEMES};
        use rbu_core::QueueEvent;

        for theme in THEMES {
            let mut wizard = WizardState::default();
            wizard.open(vec![AppEntry::new("demo", "Example Agent", AppSource::Msi)]);
            wizard.begin_options();
            wizard.start();
            wizard.apply_event(QueueEvent::Started {
                total: 1,
                dry_run: false,
            });
            wizard.apply_event(QueueEvent::AppStarted {
                app_id: "demo".into(),
                display_name: "Example Agent".into(),
                attempt: 1,
                command: "msiexec.exe /x {EXAMPLE} /qn".into(),
            });
            let (tx, rx) = std::sync::mpsc::channel();
            let ctx = egui::Context::default();
            crate::theme::install_fonts(&ctx);
            crate::theme::apply(&ctx, theme, &mut None, &mut None);
            let mut draw = |events| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(700., 540.),
                    )),
                    events,
                    ..Default::default()
                };
                let frame = ctx.run_ui(input, |ui| {
                    let _ = show(ui, &mut wizard, &tx, &BTreeSet::new());
                });
                texts(&frame.shapes)
            };
            draw(vec![]);
            let labels = draw(vec![]);
            for expected in [
                "Example Agent",
                "End process",
                " elapsed",
                "Waiting for Windows Installer",
            ] {
                assert!(
                    labels.iter().any(|(text, _)| text.contains(expected)),
                    "{expected}"
                );
            }
            assert!(!labels
                .iter()
                .any(|(text, _)| text.contains("Terminate Hung")
                    || text.contains("0 of 1")
                    || text == "Skip current"
                    || text == "Abort"));
            for button in [
                "End process",
                "Keep waiting",
                "End process",
                "Stop uninstaller",
            ] {
                let pos = draw(vec![])
                    .into_iter()
                    .find(|(text, _)| text == button)
                    .unwrap_or_else(|| panic!("Missing {button}"))
                    .1
                    .center();
                let click = |pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                draw(vec![egui::Event::PointerMoved(pos), click(true)]);
                draw(vec![click(false)]);
                if button != "Stop uninstaller" {
                    assert!(rx.try_recv().is_err());
                }
            }
            assert!(
                matches!(rx.try_recv(), Ok(GuiCommand::QueueControl(QueueControl::TerminateHung { app_id })) if app_id == "demo")
            );
            assert!(rx.try_recv().is_err());
            let pending = draw(vec![]);
            assert!(pending
                .iter()
                .any(|(text, _)| text.contains("Stop requested")));
            assert!(!pending
                .iter()
                .any(|(text, _)| text == "Abort" || text == "End process"));
        }
    }

    fn result(exit_code: Option<i32>, message: Option<&str>) -> QueueResult {
        QueueResult {
            app_id: "demo".into(),
            display_name: "Demo".into(),
            installer_type: rbu_core::InstallerType::Unknown,
            status: QueueItemStatus::Failed,
            exit_code,
            attempts: 1,
            message: message.map(str::to_owned),
        }
    }

    #[test]
    fn result_detail_prints_a_plain_exit_code() {
        assert_eq!(result_detail(&result(Some(3), None)), "exit 3");
        assert_eq!(result_detail(&result(Some(0), None)), "exit 0");
    }

    #[test]
    fn result_detail_omits_a_missing_exit_code() {
        assert_eq!(result_detail(&result(None, None)), "");
        assert_eq!(
            result_detail(&result(Some(3), Some("blocked by policy"))),
            "blocked by policy"
        );
    }
}

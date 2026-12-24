//! Tools dropdown and utility dialogs.

use egui::{Align, Button, Id, Layout, RichText, Stroke, TextEdit, Vec2};
use rbu_core::{ConfidenceLevel, ProgramFilesCandidate, ProgramFilesReport, RemoveOutcome};

use crate::state::tools::{is_selectable, ProgramFilesState, RestorePointState, ToolsState};
use crate::state::view_model::format_size;
use crate::theme;
use crate::ui::history::HistoryUiState;
use crate::ui::{
    self, badge, confidence_tone, danger_button, ghost_button, modal, notice, secondary_button,
    Tone,
};
use crate::worker::{FolderDeletion, GuiCommand};

enum MenuAction {
    Cleanup,
    DiskCleanup,
    RestorePoint,
    History,
}

const TRIGGER_HEIGHT: f32 = 28.0;
const MENU_WIDTH: f32 = 248.0;
const ITEM_HEIGHT: f32 = 30.0;

/// Frame inputs the Tools menu cannot derive from its own state.
pub struct MenuContext<'a> {
    pub commands: &'a std::sync::mpsc::Sender<GuiCommand>,
    pub wizard_open: bool,
    pub can_scan: bool,
    pub history_ready: bool,
    /// Selected rows; the Table group's export entry needs at least one.
    pub selected: usize,
}

/// What the dropdown asked the app to do this frame.
#[derive(Default)]
pub struct MenuOutput {
    pub find_leftovers: bool,
    /// The user picked "Export selected…"; the app opens the export dialog.
    pub export: bool,
    /// The user picked "Save preset…".
    pub save_preset: bool,
    /// The user picked "Load preset…".
    pub load_preset: bool,
}

/// Top-bar Tools dropdown.
pub fn menu(
    ui: &mut egui::Ui,
    tools: &mut ToolsState,
    history: &mut HistoryUiState,
    context: MenuContext<'_>,
) -> MenuOutput {
    let MenuContext {
        commands,
        wizard_open,
        can_scan,
        history_ready,
        selected,
    } = context;
    let tokens = *theme::tokens(ui);
    let font = egui::FontId::proportional(12.5);
    let text_width = ui
        .painter()
        .layout_no_wrap("Tools".to_owned(), font.clone(), tokens.text)
        .size()
        .x;
    // 10 px left inset, 7.5 px gap before the 8 px chevron, 10 px right inset.
    let trigger_width = 10.0 + text_width + 7.5 + 8.0 + 10.0;
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(trigger_width, TRIGGER_HEIGHT),
        egui::Sense::click(),
    );
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), "Tools")
    });

    let popup_id = egui::Popup::default_response_id(&response);
    if response.has_focus()
        && ui.input(|input| {
            input.key_pressed(egui::Key::Enter) || input.key_pressed(egui::Key::Space)
        })
    {
        egui::Popup::toggle_id(ui.ctx(), popup_id);
    }
    let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    let lit = response.hovered() || open;
    if lit {
        let fill = if open {
            tokens.overlay_pressed
        } else {
            tokens.overlay_hover
        };
        ui.painter().rect_filled(rect, 6.0, fill);
        ui.painter().rect_stroke(
            rect,
            6.0,
            Stroke::new(1.0, tokens.border),
            egui::StrokeKind::Inside,
        );
    }

    let text_color = if lit { tokens.text } else { tokens.text_muted };
    let galley = ui
        .painter()
        .layout_no_wrap("Tools".to_owned(), font, text_color);
    ui.painter().galley(
        egui::pos2(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0),
        galley,
        text_color,
    );

    let chevron_color = if lit { tokens.text } else { tokens.text_muted };
    let chevron = Stroke::new(1.5, chevron_color);
    let center = egui::pos2(rect.right() - 14.0, rect.center().y);
    let direction = if open { -1.0 } else { 1.0 };
    ui.painter().line_segment(
        [
            center + Vec2::new(-4.0, -2.0 * direction),
            center + Vec2::new(0.0, 2.0 * direction),
        ],
        chevron,
    );
    ui.painter().line_segment(
        [
            center + Vec2::new(0.0, 2.0 * direction),
            center + Vec2::new(4.0, -2.0 * direction),
        ],
        chevron,
    );

    let mut action = None;
    let mut find_leftovers = false;
    let mut export = false;
    let mut save_preset = false;
    let mut load_preset = false;
    egui::Popup::menu(&response)
        // Action rows close the menu explicitly.
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .style(move |style: &mut egui::Style| {
            style.visuals.window_fill = tokens.raised;
            style.visuals.window_stroke = Stroke::new(1.0, tokens.border);
            style.visuals.menu_corner_radius = egui::CornerRadius::same(8);
            style.spacing.menu_margin = egui::Margin::same(5);

            let widgets = &mut style.visuals.widgets;
            widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
            widgets.inactive.bg_stroke = Stroke::NONE;
            widgets.inactive.fg_stroke.color = tokens.text;
            widgets.hovered.weak_bg_fill = tokens.overlay_hover;
            widgets.hovered.bg_stroke = Stroke::NONE;
            widgets.active.weak_bg_fill = tokens.overlay_pressed;
            widgets.active.bg_stroke = Stroke::NONE;
            widgets.noninteractive.weak_bg_fill = egui::Color32::TRANSPARENT;
            widgets.noninteractive.fg_stroke.color = tokens.text_faint;
        })
        .show(|ui| {
            ui.set_min_width(MENU_WIDTH);
            let cleanup_enabled = can_scan && !wizard_open;
            if ui
                .add_enabled(cleanup_enabled, menu_item("Find leftovers…"))
                .on_hover_text(
                    "Find files, registry entries and empty task folders for a removed app",
                )
                .on_disabled_hover_text("Wait for scanning to finish and close the current wizard.")
                .clicked()
            {
                find_leftovers = true;
                ui.close();
            }
            let cleanup = ui
                .add_enabled(
                    cleanup_enabled,
                    menu_item("Clean up \"Program Files\" folders…"),
                )
                .on_disabled_hover_text(if wizard_open {
                    "Close the uninstall wizard first"
                } else {
                    "Wait for the app scan to finish"
                });
            if cleanup.clicked() {
                action = Some(MenuAction::Cleanup);
                ui.close();
            }
            if ui.add(menu_item("Start Disk Cleanup")).clicked() {
                action = Some(MenuAction::DiskCleanup);
                ui.close();
            }

            ui.add_space(3.0);
            ui.separator();
            ui.add_space(3.0);

            if ui.add(menu_item("Create a new restore point")).clicked() {
                action = Some(MenuAction::RestorePoint);
                ui.close();
            }
            // The log path is only known once the worker reports Ready, so the
            // entry stays disabled until then: opening an unloaded modal would
            // paint nothing while still suppressing every shortcut.
            if ui
                .add_enabled(history_ready, menu_item("Uninstall history…"))
                .on_disabled_hover_text("The app scan is still starting")
                .clicked()
            {
                action = Some(MenuAction::History);
                ui.close();
            }

            ui.add_space(3.0);
            ui.separator();
            ui.add_space(3.0);

            // Exporting acts on the table selection, so the entry is present
            // but disabled until at least one app is selected.
            if ui
                .add_enabled(selected > 0, menu_item("Export selected…"))
                .on_hover_text("Write the selected apps as app IDs, CSV, or JSON")
                .on_disabled_hover_text("Select one or more apps in the table first")
                .clicked()
            {
                export = true;
                ui.close();
            }
            ui.add_space(3.0);
            ui.separator();
            ui.add_space(3.0);
            let preset_enabled = can_scan && !wizard_open;
            let preset_disabled_hover = if wizard_open {
                "Close the uninstall wizard first"
            } else {
                "Wait for the app scan to finish"
            };
            if ui
                .add_enabled(preset_enabled, menu_item("Save preset…"))
                .on_hover_text("Save the current selection/filtered apps as a .rbul JSON preset")
                .on_disabled_hover_text(preset_disabled_hover)
                .clicked()
            {
                save_preset = true;
                ui.close();
            }
            if ui
                .add_enabled(preset_enabled, menu_item("Load preset…"))
                .on_hover_text("Review matched and missing apps before applying a .rbul preset or read-only .bcul list")
                .on_disabled_hover_text(preset_disabled_hover)
                .clicked()
            {
                load_preset = true;
                ui.close();
            }
        });

    match action {
        // Reading the history log stays available while the wizard is open.
        Some(MenuAction::History) => {
            history.begin();
            if commands.send(GuiCommand::LoadHistory).is_err() {
                history.error = Some(WORKER_NOT_RUNNING.into());
            }
        }
        _ if wizard_open => {}
        Some(MenuAction::Cleanup) => {
            begin_program_files_scan(&mut tools.program_files, commands);
        }
        Some(MenuAction::DiskCleanup) => {
            // Fire-and-forget launch of the OS tool: no dialog or optimistic
            // state exists to reset if the worker is gone, so discard intent.
            let _ = commands.send(GuiCommand::StartDiskCleanup);
        }
        // Restore point only opens its modal here; the create command is sent
        // from the modal footer via `create_restore_point`.
        Some(MenuAction::RestorePoint) => tools.restore.begin(),
        None => {}
    }
    MenuOutput {
        find_leftovers,
        export,
        save_preset,
        load_preset,
    }
}

fn menu_item(text: &str) -> Button<'_> {
    Button::new(RichText::new(text).size(12.5))
        .min_size(Vec2::new(MENU_WIDTH, ITEM_HEIGHT))
        .corner_radius(6)
}

const WORKER_NOT_RUNNING: &str = "The engine worker is not running.";

fn send_program_files_scan(
    state: &mut ProgramFilesState,
    commands: &std::sync::mpsc::Sender<GuiCommand>,
) {
    if commands.send(GuiCommand::ScanProgramFilesCleanup).is_err() {
        state.on_failed(WORKER_NOT_RUNNING.into());
    }
}

/// Menu entry: open the modal optimistic-scanning, then ask the worker.
fn begin_program_files_scan(
    state: &mut ProgramFilesState,
    commands: &std::sync::mpsc::Sender<GuiCommand>,
) {
    state.begin();
    send_program_files_scan(state, commands);
}

/// Footer Rescan: same optimistic scan without reopening a closed modal.
fn rescan_program_files(
    state: &mut ProgramFilesState,
    commands: &std::sync::mpsc::Sender<GuiCommand>,
) {
    state.begin_scan();
    send_program_files_scan(state, commands);
}

fn delete_program_files(
    state: &mut ProgramFilesState,
    commands: &std::sync::mpsc::Sender<GuiCommand>,
) {
    let paths = state.selected_paths();
    state.begin_delete();
    if commands
        .send(GuiCommand::DeleteProgramFilesFolders { paths })
        .is_err()
    {
        state.on_failed(WORKER_NOT_RUNNING.into());
        // `on_failed` does not clear the arm; a dead worker must re-enable the
        // close guard and force a fresh two-step confirmation next time.
        state.delete_armed = false;
    }
}

fn create_restore_point(
    state: &mut RestorePointState,
    commands: &std::sync::mpsc::Sender<GuiCommand>,
) {
    if let Some(description) = state.begin_create() {
        if commands
            .send(GuiCommand::CreateRestorePoint { description })
            .is_err()
        {
            state.on_finished(Err(WORKER_NOT_RUNNING.into()));
        }
    }
}

fn open_program_files_folder(
    state: &mut ProgramFilesState,
    path: std::path::PathBuf,
    commands: &std::sync::mpsc::Sender<GuiCommand>,
) {
    if commands.send(GuiCommand::OpenFolder { path }).is_err() {
        state.error = Some(WORKER_NOT_RUNNING.into());
    }
}

/// Program Files cleanup and restore point dialogs. Returns `true` to restart elevated.
pub fn show(
    ctx: &egui::Context,
    tools: &mut ToolsState,
    commands: &std::sync::mpsc::Sender<GuiCommand>,
    elevated: bool,
    can_scan: bool,
) -> bool {
    let mut restart = false;

    if tools.program_files.open {
        let tokens = theme::tokens_for(ctx.style_of(ctx.theme()).visuals.dark_mode);
        let show_spinner = tools.program_files.deleting || tools.program_files.scanning;
        let state = &mut tools.program_files;
        let keys = modal::show_with_keys(
            ctx,
            Id::new("rbu-program-files-modal"),
            "Clean up \"Program Files\" folders",
            640.0,
            false,
            true,
            |ui| {
                if show_spinner {
                    ui.spinner();
                }
            },
            |ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(
                            "Finds direct child folders that no installed app claims. \
                             Empty folders are selected by default; review everything else.",
                        )
                        .size(12.0)
                        .color(tokens.text_muted),
                    );

                    if !elevated {
                        ui.add_space(8.0);
                        notice(
                            ui,
                            Tone::Warning,
                            "Removing folders under Program Files requires Administrator privileges.",
                        );
                        if secondary_button(ui, "Restart as admin").clicked() {
                            restart = true;
                        }
                    }

                    ui.add_space(8.0);
                    if state.scanning {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Scanning Program Files…").size(12.0));
                        });
                    } else if let Some(report) = state.report.clone() {
                        folder_summary(ui, &report, state.selected_size(), tokens);
                        ui.add_space(6.0);
                        if report.candidates.is_empty() {
                            notice(ui, Tone::Success, "No loose Program Files folders found.");
                        } else {
                            egui::ScrollArea::vertical()
                                .max_height(340.0)
                                .show(ui, |ui| {
                                    for candidate in &report.candidates {
                                        folder_row(ui, candidate, state, commands, tokens);
                                    }
                                });
                        }
                        if !report.failures.is_empty() {
                            ui.add_space(6.0);
                            for failure in &report.failures {
                                ui.label(
                                    RichText::new(format!("{}: {}", failure.label, failure.message))
                                        .size(11.0)
                                        .color(tokens.warning),
                                );
                            }
                        }
                    }

                    if !state.deletions.is_empty() {
                        ui.add_space(6.0);
                        deletion_summary(ui, &state.deletions, tokens);
                    }
                    if let Some(error) = &state.error {
                        ui.add_space(6.0);
                        notice(ui, Tone::Danger, error);
                    }

                    modal::footer(ui, |ui| {
                    ui.horizontal(|ui| {
                        let can_delete =
                            elevated && can_scan && !state.deleting && !state.scanning
                                && !state.selected.is_empty();
                        let count = state.selected.len();
                        ui.add_enabled_ui(can_delete, |ui| {
                            if state.delete_armed {
                                if danger_button(ui, format!("Confirm delete ({count})")).clicked()
                                {
                                    delete_program_files(state, commands);
                                }
                                if ghost_button(ui, "Keep").clicked() {
                                    state.delete_armed = false;
                                }
                            } else if danger_button(ui, format!("Delete selected ({count})"))
                                .clicked()
                            {
                                // Deleting folders is irreversible, so the first
                                // click only arms the action.
                                state.delete_armed = true;
                            }
                        });

                        if ui
                            .add_enabled_ui(can_scan && !state.deleting, |ui| {
                                ghost_button(ui, "Rescan").clicked()
                            })
                            .inner
                        {
                            rescan_program_files(state, commands);
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ghost_button(ui, "Close").clicked() && !state.deleting {
                                state.open = false;
                            }
                        });
                    });
                    });
                });
            },
        );

        if keys.close_requested && !tools.program_files.deleting {
            tools.program_files.open = false;
        }
    }

    if tools.restore.open {
        let tokens = theme::tokens_for(ctx.style_of(ctx.theme()).visuals.dark_mode);
        let state = &mut tools.restore;
        let can_enter = elevated && !state.busy && !state.description.trim().is_empty();
        let keys = modal::show_with_keys(
            ctx,
            Id::new("rbu-restore-point-modal"),
            "Create a new restore point",
            460.0,
            can_enter,
            false,
            |_| {},
            |ui| {
                ui.label(
                    RichText::new(
                        "Windows may reject new restore points if System Protection is disabled \
                         or one was created in the last 24 hours.",
                    )
                    .size(12.0)
                    .color(tokens.text_muted),
                );
                ui.add_space(8.0);
                ui.label(RichText::new("Description").size(12.0));
                let edit = ui.add(
                    TextEdit::singleline(&mut state.description)
                        .char_limit(crate::state::tools::MAX_RESTORE_DESCRIPTION)
                        .desired_width(f32::INFINITY),
                );
                if state.focus_pending {
                    edit.request_focus();
                    state.focus_pending = false;
                }

                if !elevated {
                    ui.add_space(8.0);
                    notice(
                        ui,
                        Tone::Warning,
                        "Creating a restore point requires Administrator privileges.",
                    );
                    if secondary_button(ui, "Restart as admin").clicked() {
                        restart = true;
                    }
                }

                if state.busy {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Creating restore point…").size(12.0));
                    });
                }

                if let Some(result) = &state.result {
                    ui.add_space(8.0);
                    match result {
                        Ok(message) => notice(ui, Tone::Success, message),
                        Err(message) => notice(ui, Tone::Warning, message),
                    }
                }

                modal::footer(ui, |ui| {
                    ui.horizontal(|ui| {
                        let can_create =
                            elevated && !state.busy && !state.description.trim().is_empty();
                        let mut create = false;
                        ui.add_enabled_ui(can_create, |ui| {
                            create = ui::primary_button(ui, "Create").clicked();
                        });
                        if create {
                            create_restore_point(state, commands);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ghost_button(ui, "Close").clicked() && !state.busy {
                                state.open = false;
                            }
                        });
                    });
                });
            },
        );

        if keys.confirm && !tools.restore.busy {
            create_restore_point(&mut tools.restore, commands);
        }
        if keys.close_requested && !tools.restore.busy {
            tools.restore.open = false;
        }
    }

    restart
}

fn folder_summary(
    ui: &mut egui::Ui,
    report: &ProgramFilesReport,
    selected_size: u64,
    tokens: &theme::Tokens,
) {
    let empty = report
        .candidates
        .iter()
        .filter(|candidate| candidate.empty)
        .count();
    let loose = report.candidates.len().saturating_sub(empty);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("{empty} empty · {loose} unclaimed"))
                .size(12.0)
                .color(tokens.text_muted),
        );
        ui.separator();
        ui.label(
            RichText::new(format!("{} selected", format_size(Some(selected_size))))
                .size(12.0)
                .color(tokens.text_muted),
        );
    });
}

fn folder_row(
    ui: &mut egui::Ui,
    candidate: &ProgramFilesCandidate,
    state: &mut crate::state::tools::ProgramFilesState,
    commands: &std::sync::mpsc::Sender<GuiCommand>,
    tokens: &theme::Tokens,
) {
    let name = candidate
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| candidate.path.display().to_string());
    let checked = state.selected.contains(&candidate.path);
    let selectable = is_selectable(candidate) && !state.scanning && !state.deleting;

    ui.push_id(&candidate.path, |ui| {
        ui.horizontal(|ui| {
            if crate::ui::fluent_checkbox_row(ui, checked, &name, selectable)
                .on_hover_text(candidate.path.display().to_string())
                .clicked()
            {
                state.toggle(&candidate.path);
            }
            let tone = if candidate.empty {
                Tone::Success
            } else {
                confidence_tone(candidate.confidence)
            };
            badge(
                ui,
                if candidate.empty {
                    "Empty folder"
                } else {
                    "Unclaimed leftover"
                },
                tone,
                if candidate.empty {
                    "The folder is empty and can be removed safely"
                } else {
                    "No installed application claims this folder"
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format_size(Some(candidate.size_bytes)))
                        .monospace()
                        .size(11.5)
                        .color(tokens.text_muted),
                );
                if ghost_button(ui, "Open folder").clicked() {
                    open_program_files_folder(state, candidate.path.clone(), commands);
                }
            });
        });
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            let reason = if candidate.reasons.is_empty() {
                "no installed app claims this folder".to_string()
            } else {
                candidate.reasons.join(" · ")
            };
            ui.label(RichText::new(reason).size(11.0).color(tokens.text_faint));
        });
        if candidate.confidence == ConfidenceLevel::Bad {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.label(
                    RichText::new("Contains binaries outside an app install; not selectable.")
                        .size(11.0)
                        .color(tokens.warning),
                );
            });
        }
    });
}

fn deletion_summary(ui: &mut egui::Ui, deletions: &[FolderDeletion], tokens: &theme::Tokens) {
    let failed: Vec<&FolderDeletion> = deletions.iter().filter(|d| d.error.is_some()).collect();
    let removed = deletions.len().saturating_sub(failed.len());
    if failed.is_empty() {
        notice(
            ui,
            Tone::Success,
            &format!("Moved {removed} folder(s) to the Recycle Bin."),
        );
    } else {
        notice(
            ui,
            Tone::Warning,
            &format!(
                "Removed {removed} folder(s); {} could not be removed.",
                failed.len()
            ),
        );
        for deletion in failed {
            let reason = deletion.error.as_deref().unwrap_or("unknown error");
            ui.label(
                RichText::new(format!("{}: {reason}", deletion.path.display()))
                    .size(11.0)
                    .color(tokens.warning),
            );
        }
    }
    if let Some(outcome) = deletions
        .iter()
        .find_map(|deletion| deletion.outcome.as_ref())
    {
        let label = match outcome {
            RemoveOutcome::Recycled => "Moved to the Recycle Bin",
            RemoveOutcome::PermanentlyDeleted => "Deleted permanently",
        };
        ui.label(RichText::new(label).size(11.0).color(tokens.text_faint));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2};

    #[test]
    fn trigger_opens_menu_on_pointer_click() {
        let ctx = egui::Context::default();
        let mut tools = ToolsState::default();
        let (commands, _events) = std::sync::mpsc::channel();
        let pos = Pos2::new(30.0, 20.0);

        let mut frame = |events: Vec<Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(400.0, 300.0),
                )),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                menu(
                    ui,
                    &mut tools,
                    &mut HistoryUiState::default(),
                    MenuContext {
                        commands: &commands,
                        wizard_open: false,
                        can_scan: true,
                        history_ready: true,
                        selected: 0,
                    },
                );
            });
        };

        frame(vec![Event::PointerMoved(pos)]);
        frame(vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        frame(vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);

        assert!(
            egui::Popup::is_any_open(&ctx),
            "Tools menu should open after a click on the trigger"
        );
    }

    #[test]
    fn tools_menu_keeps_utility_rows_and_drops_settings_group() {
        let ctx = egui::Context::default();
        let mut tools = ToolsState::default();
        let (commands, _events) = std::sync::mpsc::channel();
        let pos = Pos2::new(30.0, 20.0);
        let mut frame = |events: Vec<Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(420.0, 460.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                let _ = menu(
                    ui,
                    &mut tools,
                    &mut HistoryUiState::default(),
                    MenuContext {
                        commands: &commands,
                        wizard_open: false,
                        can_scan: true,
                        history_ready: true,
                        selected: 0,
                    },
                );
            })
            .shapes
        };
        let click = |pos: Pos2, pressed: bool| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(pos)]);
        frame(vec![click(pos, true)]);
        frame(vec![click(pos, false)]);
        let shapes = frame(Vec::new());
        let labels: Vec<String> = shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        assert!(egui::Popup::is_any_open(&ctx));
        assert!(!labels.iter().any(|label| label == "Settings"));
        assert!(!labels.iter().any(|label| label == "Quiet mode"));
        assert!(labels.iter().any(|label| label.contains("Program Files")));
    }

    fn dead_commands() -> std::sync::mpsc::Sender<GuiCommand> {
        let (commands, commands_rx) = std::sync::mpsc::channel::<GuiCommand>();
        drop(commands_rx);
        commands
    }

    #[test]
    fn scan_with_dead_worker_clears_scanning_and_surfaces_error() {
        let commands = dead_commands();
        let mut state = ProgramFilesState::default();
        begin_program_files_scan(&mut state, &commands);
        assert!(state.open);
        assert!(
            !state.scanning,
            "dead worker must not leave the modal spinning"
        );
        assert_eq!(state.error.as_deref(), Some(WORKER_NOT_RUNNING));
    }

    #[test]
    fn rescan_with_dead_worker_clears_scanning() {
        let commands = dead_commands();
        let mut state = ProgramFilesState::default();
        rescan_program_files(&mut state, &commands);
        assert!(!state.scanning);
        assert_eq!(state.error.as_deref(), Some(WORKER_NOT_RUNNING));
    }

    #[test]
    fn delete_with_dead_worker_reenables_close_and_disarms() {
        let commands = dead_commands();
        let mut state = ProgramFilesState::default();
        state
            .selected
            .insert(std::path::PathBuf::from(r"C:\Temp\orphan"));
        state.delete_armed = true;
        delete_program_files(&mut state, &commands);
        assert!(
            !state.deleting,
            "close guard (should_close && !deleting) must re-enable"
        );
        assert!(!state.delete_armed);
        assert_eq!(state.error.as_deref(), Some(WORKER_NOT_RUNNING));
    }

    #[test]
    fn restore_create_with_dead_worker_clears_busy_and_reports_error() {
        let commands = dead_commands();
        let mut state = RestorePointState::default();
        state.begin();
        state.description = "Before cleanup".to_string();
        create_restore_point(&mut state, &commands);
        assert!(!state.busy);
        assert_eq!(state.result, Some(Err(WORKER_NOT_RUNNING.to_string())));
    }

    #[test]
    fn open_folder_with_dead_worker_surfaces_error() {
        let commands = dead_commands();
        let mut state = ProgramFilesState::default();
        open_program_files_folder(
            &mut state,
            std::path::PathBuf::from(r"C:\Temp\orphan"),
            &commands,
        );
        assert_eq!(state.error.as_deref(), Some(WORKER_NOT_RUNNING));
    }

    #[test]
    fn live_worker_receives_scan_and_delete_commands() {
        let (commands, rx) = std::sync::mpsc::channel::<GuiCommand>();
        let mut state = ProgramFilesState::default();
        begin_program_files_scan(&mut state, &commands);
        assert!(state.scanning);
        assert!(matches!(
            rx.try_recv(),
            Ok(GuiCommand::ScanProgramFilesCleanup)
        ));

        state
            .selected
            .insert(std::path::PathBuf::from(r"C:\Temp\orphan"));
        delete_program_files(&mut state, &commands);
        assert!(state.deleting);
        match rx.try_recv() {
            Ok(GuiCommand::DeleteProgramFilesFolders { paths }) => {
                assert_eq!(paths, vec![std::path::PathBuf::from(r"C:\Temp\orphan")]);
            }
            _other => panic!("expected delete command"),
        }
    }

    #[test]
    fn program_files_modal_paints_worker_error_in_both_themes() {
        use crate::test_support::{
            clipped_text, hairline_rects, is_opaque, paint, rects_with_radius, texts, THEMES,
        };

        for theme in THEMES {
            let (commands, _events) = std::sync::mpsc::channel::<GuiCommand>();
            let mut tools = ToolsState::default();
            tools.program_files.open = true;
            tools.program_files.error = Some(WORKER_NOT_RUNNING.to_string());
            let shapes = paint(900.0, 700.0, theme, |ui| {
                let _ = show(ui.ctx(), &mut tools, &commands, true, true);
            });
            let tokens =
                crate::theme::tokens_for(theme == crate::state::settings::ThemeSetting::Dark);
            let painted = texts(&shapes);
            assert!(
                painted
                    .iter()
                    .any(|(text, _)| text == "Clean up \"Program Files\" folders"),
                "{theme:?}: modal title missing from {painted:?}"
            );
            assert!(
                painted.iter().any(|(text, _)| text == WORKER_NOT_RUNNING),
                "{theme:?}: worker error notice missing from {painted:?}"
            );
            assert!(
                shapes.iter().any(|shape| matches!(
                    &shape.shape,
                    egui::Shape::Rect(rect) if rect.fill == egui::Color32::from_black_alpha(128)
                )),
                "{theme:?}: modal must paint the dim backdrop"
            );
            assert_eq!(
                rects_with_radius(&shapes, 8).len(),
                1,
                "{theme:?}: expected one radius-8 card"
            );
            assert!(
                hairline_rects(&shapes)
                    .iter()
                    .any(|(_, fill)| *fill == tokens.divider && is_opaque(*fill)),
                "{theme:?}: footer must sit above an opaque divider hairline"
            );
            assert!(
                clipped_text(&shapes).is_empty(),
                "{theme:?}: modal text must not clip"
            );
        }
    }

    fn key_context() -> egui::Context {
        use crate::state::settings::ThemeSetting;

        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        crate::theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        ctx
    }

    fn key_frame(
        ctx: &egui::Context,
        tools: &mut ToolsState,
        commands: &std::sync::mpsc::Sender<GuiCommand>,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            let _ = show(ui.ctx(), tools, commands, true, true);
        })
    }

    fn enter_event() -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    #[test]
    fn enter_never_confirms_the_program_files_delete() {
        let ctx = key_context();
        let mut tools = ToolsState::default();
        tools.program_files.open = true;
        tools
            .program_files
            .selected
            .insert(std::path::PathBuf::from(r"C:\Program Files\Orphan"));
        tools.program_files.delete_armed = true;
        let (commands, sent) = std::sync::mpsc::channel();
        for _ in 0..3 {
            let _ = key_frame(&ctx, &mut tools, &commands, Vec::new());
        }
        let _ = key_frame(&ctx, &mut tools, &commands, enter_event());
        assert!(
            sent.try_iter().collect::<Vec<_>>().is_empty(),
            "Enter must not send DeleteProgramFilesFolders even while armed"
        );
        assert!(
            tools.program_files.delete_armed,
            "the explicit two-step confirmation must remain armed"
        );
    }

    #[test]
    fn enter_creates_a_restore_point_only_when_allowed() {
        let ctx = key_context();
        let mut tools = ToolsState::default();
        tools.restore.open = true;
        tools.restore.description = "Before cleanup".to_owned();
        tools.restore.focus_pending = false;
        let (commands, sent) = std::sync::mpsc::channel();
        for _ in 0..3 {
            let _ = key_frame(&ctx, &mut tools, &commands, Vec::new());
        }
        let _ = key_frame(&ctx, &mut tools, &commands, enter_event());
        let sent = sent.try_iter().collect::<Vec<_>>();
        assert!(
            sent.iter().any(|command| matches!(
                command,
                GuiCommand::CreateRestorePoint { description }
                    if description == "Before cleanup"
            )),
            "Enter should create the restore point when the field is not focused"
        );
        assert!(tools.restore.busy);

        let ctx = key_context();
        let mut tools = ToolsState::default();
        tools.restore.open = true;
        tools.restore.description = "Before cleanup".to_owned();
        tools.restore.focus_pending = false;
        tools.restore.busy = true;
        let (commands, sent) = std::sync::mpsc::channel();
        for _ in 0..3 {
            let _ = key_frame(&ctx, &mut tools, &commands, Vec::new());
        }
        let _ = key_frame(&ctx, &mut tools, &commands, enter_event());
        assert!(
            sent.try_iter().collect::<Vec<_>>().is_empty(),
            "Enter must not create a second restore point while busy"
        );
    }
}

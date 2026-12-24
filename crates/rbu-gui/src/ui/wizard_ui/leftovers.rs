//! Leftovers stage: review groups, selection, manual-review actions, and
//! the clean action.

mod contents;

use super::*;
use crate::state::wizard::LeftoverGroup;

/// What a manual-review row asked for this frame.
///
/// Collected instead of sent inline because the row loop only holds `&wizard`;
/// mutating the wizard and the command channel happens once, after the scroll
/// area, exactly like the checkbox toggles below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ManualRequest {
    DisableTask,
    OpenRegedit,
    OpenServices,
}

fn search_heading(ui: &mut Ui, wizard: &mut WizardState) {
    let busy = wizard.is_busy();
    if wizard.finder_searched {
        ui.horizontal_wrapped(|ui| {
            ui.label(theme::semibold(
                wizard.finder_name.as_deref().unwrap_or_default(),
                14.0,
            ));
            if !busy && ghost_button(ui, "New search").clicked() {
                let name = wizard.finder_name.take();
                wizard.open_finder();
                wizard.finder_name = name;
            }
        });
    }
}

/// Kept outside the scrolling tree so bulk actions are reachable at any depth.
pub(super) fn toolbar(ui: &mut Ui, wizard: &mut WizardState) {
    if wizard.finder_name.is_some() {
        search_heading(ui, wizard);
        if !wizard.finder_searched {
            return;
        }
    }
    let tokens = *theme::tokens(ui);
    let groups = wizard.groups();
    let has_risky = wizard.leftovers.iter().any(is_risky);
    let risky_unlocked = wizard.leftover_risky_unlocked;
    let can_select_more = wizard.leftovers.iter().any(|candidate| {
        !candidate.separate_selection()
            && wizard.leftover_is_selectable(candidate)
            && (!wizard.leftover_selected.contains(&candidate.id)
                || wizard.partial.contains_key(&candidate.id))
    });
    ui.horizontal_wrapped(|ui| {
        if wizard.cleanup_pending {
            ui.disable();
        }
        if ui
            .add_enabled_ui(can_select_more && !wizard.cleanup_pending, |ui| {
                secondary_button(ui, "Select all")
            })
            .inner
            .on_hover_text(
                "Includes app data. Backups and Public launchers are selected separately.",
            )
            .on_disabled_hover_text(if wizard.cleanup_pending {
                "Cleanup is in progress."
            } else if wizard.leftover_selected.is_empty() {
                "No items are available for selection."
            } else {
                "All available items are selected."
            })
            .clicked()
        {
            wizard.select_all_leftovers();
        }
        if groups.contains_key(&LeftoverGroup::Likely)
            && secondary_button(ui, "Select likely")
                .on_hover_text("Select only likely leftovers. This clears all other selections.")
                .clicked()
        {
            wizard.select_safe_leftovers();
        }
        if ui
            .add_enabled_ui(!wizard.leftover_selected.is_empty(), |ui| {
                ghost_button(ui, "Clear")
            })
            .inner
            .clicked()
        {
            wizard.clear_leftovers();
        }
        if wizard
            .leftovers
            .iter()
            .any(|c| c.contents.as_ref().is_some_and(|t| !t.entries.is_empty()))
        {
            let label = if wizard.trees_open {
                "Collapse all"
            } else {
                "Expand all"
            };
            if ghost_button(ui, label).clicked() {
                wizard.set_trees_open(!wizard.trees_open);
            }
        }
        if has_risky {
            let label = if risky_unlocked {
                "Lock risky items"
            } else {
                "Unlock risky items"
            };
            if ghost_button(ui, label)
                .on_hover_text(
                    "Locking clears risky selections. Backups and Public launchers still require individual selection.",
                )
                .clicked()
            {
                wizard.set_leftover_risky_unlocked(!risky_unlocked);
            }
        }
        ui.add_space(6.0);
        let available = wizard
            .leftovers
            .iter()
            .filter(|candidate| wizard.leftover_is_selectable(candidate))
            .count();
        let unavailable = wizard.leftovers.len() - available;
        let (count, total, bytes) = wizard.selection_totals();
        let mut summary = format!("{count} of {total} selected");
        if count > 0 && bytes.is_some() {
            summary.push_str(&format!(" · {}", format_size(bytes)));
        }
        if unavailable > 0 {
            summary.push_str(&format!(" · {unavailable} unavailable"));
        }
        ui.label(RichText::new(summary).size(11.0).color(tokens.text_muted));
    });
    if wizard.leftover_risky_unlocked {
        ui.add_space(6.0);
        notice(
            ui,
            Tone::Danger,
            "Risky items are unlocked. Review each reason before selecting. Locking clears risky selections.",
        );
    }
    ui.separator();
}

/// Returns true while no results list should be shown.
fn finder(ui: &mut Ui, wizard: &mut WizardState, commands: &Sender<GuiCommand>) -> bool {
    if wizard.leftovers.is_empty() {
        search_heading(ui, wizard);
    }
    if !wizard.finder_searched {
        ui.label("Enter the name of an app you already removed.");
        ui.label("RBU checks app data, backups, launchers, registry entries and empty Task Scheduler folders.");
        ui.add_space(8.0);
        let name = wizard.finder_name.as_mut().expect("finder open");
        let input = ui.add(
            egui::TextEdit::singleline(name)
                .hint_text("App name")
                .desired_width(ui.available_width())
                .char_limit(255),
        );
        if !ui.data_mut(|d| {
            d.get_temp::<bool>(input.id.with("focused"))
                .unwrap_or_default()
        }) {
            input.request_focus();
            ui.data_mut(|d| d.insert_temp(input.id.with("focused"), true));
        }
        let enter = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let ready = !name.trim().is_empty();
        ui.add_space(8.0);
        action_row(ui, |ui| {
            let find = ui
                .add_enabled_ui(ready, |ui| primary_button(ui, "Find leftovers"))
                .inner;
            if ready && (enter || find.clicked()) {
                if commands
                    .send(GuiCommand::FindLeftovers(name.trim().to_owned()))
                    .is_ok()
                {
                    wizard.leftover_scanning = true;
                    wizard.finder_searched = true;
                    wizard.error = None;
                } else {
                    wizard.error = Some("The scanner is unavailable.".into());
                }
            }
            if ghost_button(ui, "Close").clicked() {
                wizard.open = false;
            }
        });
        return true;
    }
    if wizard.leftover_scanning {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Checking folders and registrations…");
        });
        return true;
    }
    if wizard.leftovers.is_empty() {
        if wizard.leftover_failures.is_empty() {
            ui.label("No matching leftovers found in the locations checked.");
        } else {
            for failure in &wizard.leftover_failures {
                notice(ui, Tone::Warning, &failure.message);
            }
        }
        if secondary_button(ui, "Close").clicked() {
            wizard.close();
        }
        return true;
    }
    false
}

fn startup_rows(
    ui: &mut Ui,
    wizard: &mut WizardState,
    commands: &Sender<GuiCommand>,
    elevated: bool,
) {
    if wizard.linked_startup.is_empty() {
        return;
    }
    card(ui, |ui| {
        section_title(ui, "Startup entries");
        ui.label(
            "These entries still point to a missing app. Removing an entry stops future launches.",
        );
        for entry in &wizard.linked_startup {
            let confirming = wizard.confirm_startup.as_ref() == Some(&entry.id);
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::semibold(&entry.name, 13.0));
                ui.label(entry.source.label());
                if entry.scope == rbu_core::StartupScope::Machine && !elevated {
                    ui.label("Administrator required");
                } else if !confirming && ghost_button(ui, "Remove entry…").clicked() {
                    wizard.confirm_startup = Some(entry.id.clone());
                }
            });
            ui.add(egui::Label::new(&entry.command).truncate())
                .on_hover_text(&entry.command);
            if confirming {
                if entry.source == rbu_core::StartupSource::StartupFolder {
                    let file = rbu_win32::startup::startup_file(entry);
                    ui.label(format!(
                        "Permanently delete this Startup file or shortcut?\n{}",
                        file.display()
                    ));
                } else {
                    ui.label("Permanently remove this startup registration?");
                }
                ui.label(
                    "RBU saves a copy in %LOCALAPPDATA%\\rbu\\startup-backups first. A new scan clears file selections.",
                );
                ui.horizontal(|ui| {
                    if secondary_button(ui, "Cancel").clicked() {
                        wizard.confirm_startup = None;
                    }
                    if danger_button(ui, "Remove and scan").clicked() {
                        let command = GuiCommand::RemoveLinkedStartup {
                            entry: Box::new(entry.clone()),
                        };
                        if commands.send(command).is_ok() {
                            wizard.cleanup_pending = true;
                        } else {
                            wizard.error = Some("The startup manager is unavailable.".into());
                            wizard.confirm_startup = None;
                        }
                    }
                });
            }
        }
    });
    ui.add_space(8.0);
}

pub(super) fn show(
    ui: &mut Ui,
    wizard: &mut WizardState,
    commands: &Sender<GuiCommand>,
    elevated: bool,
) {
    let tokens = *theme::tokens(ui);
    if wizard.finder_name.is_some() && finder(ui, wizard, commands) {
        return;
    }
    let force = wizard.is_force();
    // Force runs always back up registry leftovers, regardless of the native
    // per-run toggle (which is hidden in Force mode).
    let backup_registry = wizard.registry_cleanup_enabled();
    if force {
        notice(
            ui,
            Tone::Danger,
            "Force Uninstall run: the vendor uninstaller was skipped. Only detected leftover files, registry keys, and shortcuts are shown. Registry backups are mandatory.",
        );
        ui.add_space(8.0);
    }
    if let Some(message) = &wizard.startup_error {
        notice(ui, Tone::Warning, message);
        ui.add_space(6.0);
    }
    if wizard.leftover_scanning {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new(if wizard.startup_review.is_some() {
                        "Checking launchers, app data and registrations…"
                    } else {
                        "Checking files, folders, shortcuts and registry entries for removed apps…"
                    })
                    .size(12.0)
                    .color(tokens.text_muted),
                );
            });
        });
        return;
    }

    if wizard.startup_review.is_some() && !wizard.leftovers.is_empty() {
        ui.label("Review the selected items before cleanup.");
        ui.add_space(6.0);
    }
    if wizard.cleanup_pending && wizard.confirm_startup.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Removing startup entry…");
        });
        return;
    }
    ui.add_enabled_ui(!wizard.cleanup_pending, |ui| {
        startup_rows(ui, wizard, commands, elevated)
    });
    if wizard.cleanup_pending && wizard.confirm_startup.is_some() {
        return;
    }
    let failed_count = wizard.failed_results().count();
    if failed_count > 0 {
        notice(
            ui,
            Tone::Warning,
            &format!(
                "{failed_count} uninstall(s) failed; leftovers only cover apps that uninstalled successfully."
            ),
        );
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
                .size(11.0)
                .color(tokens.danger),
            );
        }
        ui.add_space(8.0);
    }

    if wizard.leftovers.is_empty() {
        let succeeded = wizard.succeeded_count();
        if succeeded == 0 && wizard.startup_review.is_none() {
            notice(
                ui,
                Tone::Warning,
                "No apps uninstalled successfully, so leftovers were not scanned.",
            );
        } else if !wizard.leftover_failures.is_empty() {
            notice(
                ui,
                Tone::Warning,
                "No matches in the locations checked. The scan was incomplete.",
            );
            ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                for failure in &wizard.leftover_failures {
                    ui.label(format!("{}: {}", failure.label, failure.message));
                }
            });
        } else if wizard.startup_review.is_some() {
            ui.label("No matching leftovers found in the locations checked.");
        } else if !wizard.linked_startup.is_empty() {
            ui.label("No other leftovers found.");
        } else if wizard.has_failures() {
            notice(
                ui,
                Tone::Warning,
                "No leftover candidates found for the apps that uninstalled successfully, but some uninstalls failed.",
            );
        } else {
            notice(
                ui,
                Tone::Success,
                "No matching files, folders or registry entries found in the locations checked.",
            );
        }
        ui.add_space(8.0);
        action_row(ui, |ui| {
            if succeeded > 0 || wizard.startup_review.is_some() {
                rescan_button(ui, wizard, commands);
            }
            if primary_button(ui, "Close").clicked() {
                wizard.close();
            }
        });
        return;
    }

    let registry_count = wizard
        .leftovers
        .iter()
        .filter(|c| c.kind.is_registry())
        .count();
    let folders = wizard
        .leftovers
        .iter()
        .filter(|c| {
            matches!(
                c.kind,
                rbu_core::JunkKind::InstallDirectory
                    | rbu_core::JunkKind::PublisherDirectory
                    | rbu_core::JunkKind::AppDataDirectory
            )
        })
        .count();
    let other = wizard.leftovers.len() - folders - registry_count;
    if wizard.finder_name.is_none() {
        ui.label(
        RichText::new(format!(
            "Top-level folders  {folders}     Registry entries  {registry_count}     Other items  {other}"
        ))
        .strong(),
    );
    }
    if folders > 0 {
        if let Some(summary) = folder_summary(&wizard.leftovers) {
            ui.label(theme::semibold(summary, 12.5));
        }
        let guidance = if wizard.finder_name.is_some() {
            "Name matches can belong to other apps. Select items to clean. Uncheck anything you want to keep."
        } else {
            "Selecting a folder includes everything inside it. Uncheck anything you want to keep."
        };
        ui.label(RichText::new(guidance).size(12.0).color(tokens.text_muted));
    }
    ui.add_space(6.0);
    if backup_registry && registry_count > 0 {
        ui.label("RBU saves a .reg backup before removing selected registry entries.");
    }
    if !backup_registry && registry_count > 0 {
        notice(
            ui,
            Tone::Warning,
            "Registry cleanup is off. RBU will keep all leftover registry entries.",
        );
        ui.add_space(8.0);
    }
    let groups = wizard.groups();
    let can_schedule = can_schedule_reboot(wizard, elevated);
    let reboot_response = ui
        .add_enabled_ui(can_schedule, |ui| {
            ui.horizontal(|ui| {
                let checkbox = fluent_checkbox(
                    ui,
                    can_schedule && wizard.leftover_delete_on_reboot,
                    false,
                    "Schedule locked items for deletion on reboot",
                );
                ui.label(
                    RichText::new("Schedule locked items for deletion on reboot")
                        .size(11.0)
                        .color(if can_schedule {
                            tokens.text
                        } else {
                            tokens.text_faint
                        }),
                );
                checkbox
            })
            .inner
        })
        .inner;
    let reboot_response = if can_schedule {
        reboot_response.on_hover_text(
            "If a selected leftover is locked by a running process, register it for deletion at the next reboot.",
        )
    } else if elevated {
        reboot_response
            .on_disabled_hover_text("Only available for complete selections after uninstall.")
    } else {
        reboot_response.on_disabled_hover_text("Requires Administrator privileges")
    };
    if reboot_response.clicked() {
        wizard.leftover_delete_on_reboot = !wizard.leftover_delete_on_reboot;
    }
    ui.add_space(6.0);

    let mut toggled = None;
    let mut entry_toggle = None;
    let mut pending: Vec<(String, ManualRequest)> = Vec::new();
    for (group, indices) in groups {
        card(ui, |ui| {
            let (label, tone) = match group {
                LeftoverGroup::Likely => ("Likely leftovers", Tone::Accent),
                LeftoverGroup::Registrations => ("Windows registrations", Tone::Accent),
                LeftoverGroup::AppData => ("Review app data", Tone::Accent),
                LeftoverGroup::Backups => ("Backups · select separately", Tone::Neutral),
                LeftoverGroup::Public => ("Public launchers · select separately", Tone::Neutral),
                LeftoverGroup::Uncertain => ("Check first", Tone::Warning),
                LeftoverGroup::Risky if wizard.leftover_risky_unlocked => {
                    ("Extra review · unlocked", Tone::Danger)
                }
                LeftoverGroup::Risky => ("Extra review · locked", Tone::Danger),
                LeftoverGroup::Manual => ("Manual review", Tone::Warning),
                LeftoverGroup::RegistryOff => ("Registry cleanup off", Tone::Neutral),
                LeftoverGroup::Blocked => ("Blocked", Tone::Danger),
            };
            ui.horizontal(|ui| {
                badge(ui, label, tone, label);
                ui.label(theme::semibold(item_count(indices.len()), 12.0));
            });
            ui.add_space(4.0);
            for (row, index) in indices.into_iter().enumerate() {
                if row > 0 {
                    ui.separator();
                }
                let candidate = &wizard.leftovers[index];
                let selectable =
                    wizard.leftover_is_selectable(candidate) && !wizard.cleanup_pending;
                let selected = wizard.leftover_selected.contains(&candidate.id);
                let location = location_text(candidate);
                let reasons = candidate
                    .reasons
                    .iter()
                    .map(|r| r.trim_end_matches('.'))
                    .collect::<Vec<_>>()
                    .join(". ");
                let reasons = if reasons.is_empty() {
                    reasons
                } else {
                    format!("{reasons}.")
                };
                ui.horizontal(|ui| {
                        let response = ui
                            .add_enabled_ui(selectable, |ui| {
                                fluent_checkbox(ui, selected, wizard.partial.contains_key(&candidate.id), &location)
                            })
                            .inner;
                        let response = if selectable {
                            response
                        } else if candidate.hard_blocked {
                            response.on_disabled_hover_text(&reasons)
                        } else if !backup_registry && candidate.kind.is_registry() {
                            response.on_disabled_hover_text("Registry cleanup was turned off in Options.")
                        } else if is_risky(candidate) {
                            response.on_disabled_hover_text(
                                "Risky item locked. Use \"Unlock risky items\" in the toolbar to select it.",
                            )
                        } else {
                            response.on_disabled_hover_text(
                                "This candidate is handled by its manual-review action.",
                            )
                        };
                        if response.clicked() {
                            toggled = Some(candidate.id.clone());
                        }
                        ui.add(egui::Label::new(theme::semibold(&location,12.5)).wrap())
                            .on_hover_text(format!("{location}\n{reasons}"));
                    });
                ui.horizontal_top(|ui| {
                    ui.add_space(16.0 + ui.spacing().item_spacing.x);
                    ui.vertical(|ui| {
                        if candidate.hard_blocked
                            && candidate.contents.is_none()
                            && candidate.file_count.is_none()
                            && matches!(
                                candidate.kind,
                                rbu_core::JunkKind::InstallDirectory
                                    | rbu_core::JunkKind::AppDataDirectory
                                    | rbu_core::JunkKind::PublisherDirectory
                            )
                        {
                            if let Some(path) = &candidate.path {
                                if ghost_button(ui, "Open folder").clicked() {
                                    let _ = commands
                                        .send(GuiCommand::OpenFolder { path: path.clone() });
                                }
                            }
                        }
                        if let Some(i) = show_details(ui, candidate, &reasons, wizard) {
                            entry_toggle = Some((candidate.id.clone(), i));
                        }
                    });
                });
                // Services and scheduled tasks are never deleted
                // automatically: the row carries the repair action instead.
                if candidate.manual_only {
                    manual_action_row(ui, wizard, candidate, elevated, &tokens, &mut pending);
                }
            }
        });
        ui.add_space(6.0);
    }
    if !wizard.leftover_failures.is_empty() {
        ui.add_space(2.0);
        notice(
            ui,
            Tone::Warning,
            "Some leftover locations could not be scanned.",
        );
        for failure in &wizard.leftover_failures {
            ui.label(
                RichText::new(format!("{}: {}", failure.label, failure.message))
                    .size(11.0)
                    .color(tokens.warning),
            );
        }
    }
    if let Some((id, index)) = entry_toggle {
        wizard.toggle_entry(&id, index);
    }
    if let Some(id) = toggled {
        wizard.toggle_leftover(&id);
    }
    for (candidate_id, request) in pending {
        apply_manual_request(wizard, commands, &candidate_id, request);
    }

    let has_cleanable = wizard
        .leftovers
        .iter()
        .any(|candidate| !candidate.hard_blocked && !candidate.manual_only);
    if !has_cleanable {
        let all_hard_blocked = wizard
            .leftovers
            .iter()
            .all(|candidate| candidate.hard_blocked);
        notice(
            ui,
            Tone::Neutral,
            if all_hard_blocked {
                "All remaining candidates are blocked. RBU cannot remove these items."
            } else {
                "Only blocked or manual-review candidates remain, so Clean is disabled; use the row actions above."
            },
        );
    }
}

pub(super) fn rescan_button(ui: &mut Ui, wizard: &mut WizardState, commands: &Sender<GuiCommand>) {
    if !wizard.cleanup_pending
        && !wizard.leftover_scanning
        && ghost_button(ui, "Scan again")
            .on_hover_text(
                "Refresh leftovers and clear selections. The uninstaller will not run again.",
            )
            .clicked()
    {
        let command = wizard
            .finder_name
            .clone()
            .map_or(GuiCommand::RescanLeftovers, GuiCommand::FindLeftovers);
        if commands.send(command).is_ok() {
            wizard.request_leftover_rescan();
        } else {
            wizard.error = Some("The scanner is unavailable.".into());
        }
    }
}

fn can_schedule_reboot(wizard: &WizardState, elevated: bool) -> bool {
    elevated
        && wizard.partial.is_empty()
        && wizard.finder_name.is_none()
        && wizard.startup_review.is_none()
}

pub(super) fn actions(
    ui: &mut Ui,
    wizard: &mut WizardState,
    commands: &Sender<GuiCommand>,
    elevated: bool,
) {
    let tokens = *theme::tokens(ui);
    let backup_registry = wizard.registry_cleanup_enabled();
    ui.add_space(8.0);
    action_row(ui, |ui| {
        let candidate_ids: Vec<String> = wizard
            .cleanup_candidates(backup_registry)
            .into_iter()
            .map(|candidate| candidate.id.clone())
            .collect();
        let (count, total, bytes) = wizard.selection_totals();
        let clean = ui
            .add_enabled_ui(!candidate_ids.is_empty() && !wizard.cleanup_pending, |ui| {
                primary_button(ui, format!("Clean {}", item_count(count)))
            })
            .inner;
        if deliberate_click(ui, &clean)
            && wizard.begin_cleanup()
            && commands
                .send(GuiCommand::Cleanup {
                    choices: candidate_ids
                        .into_iter()
                        .map(|id| {
                            let choice = wizard.partial.get(&id).cloned().map_or(
                                rbu_core::junk::CleanupChoice::Whole,
                                rbu_core::junk::CleanupChoice::Only,
                            );
                            (id, choice)
                        })
                        .collect(),
                    backup_registry,
                    allow_risky: wizard.leftover_risky_unlocked,
                    delete_on_reboot: can_schedule_reboot(wizard, elevated)
                        && wizard.leftover_delete_on_reboot,
                })
                .is_err()
        {
            wizard.on_cleanup_failure("The engine worker is not running".into());
        }
        if wizard.cleanup_pending {
            ui.spinner();
            ui.label(
                RichText::new("Cleaning selected leftovers…")
                    .size(11.0)
                    .color(tokens.text_muted),
            );
        }
        rescan_button(ui, wizard, commands);
        if ui
            .add_enabled_ui(!wizard.cleanup_pending, |ui| ghost_button(ui, "Close"))
            .inner
            .clicked()
        {
            wizard.close();
        }
        if !wizard.partial.is_empty() {
            let mut summary = format!("{} kept", total - count);
            if bytes.is_some() {
                summary.push_str(&format!(" · {} selected", format_size(bytes)));
            }
            ui.add(
                egui::Label::new(RichText::new(&summary).size(11.5).color(tokens.text_muted))
                    .truncate(),
            )
            .on_hover_text(summary);
        }
    });
}

fn location_text(candidate: &rbu_core::JunkCandidate) -> String {
    if let Some(path) = &candidate.path {
        return path.display().to_string();
    }
    if let Some(key) = &candidate.registry_key {
        let hive = match key.hive {
            rbu_core::RegistryHive::Hklm => "HKLM",
            rbu_core::RegistryHive::Hkcu => "HKCU",
        };
        let view = match key.view {
            rbu_core::RegistryView::Native32 => "32-bit",
            rbu_core::RegistryView::Native64 => "64-bit",
        };
        return format!(r"{hive}\{}  ({view})", key.path);
    }
    candidate.display.clone()
}

fn counted(n: u64, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

fn folder_summary(items: &[rbu_core::JunkCandidate]) -> Option<String> {
    use rbu_core::util::normalize_path_key;
    let mut roots = BTreeSet::new();
    let (mut files, mut folders, mut bytes) = (0u64, 0u64, 0u64);
    for c in items {
        if c.contents.is_some() {
            roots.insert(normalize_path_key(c.path.as_ref()?));
        }
    }
    for c in items {
        let Some(tree) = &c.contents else { continue };
        let path = c.path.as_ref()?;
        if path
            .ancestors()
            .skip(1)
            .any(|p| roots.contains(&normalize_path_key(p)))
        {
            continue;
        }
        folders += 1 + tree.subfolders;
        files += c.file_count?;
        bytes = bytes.saturating_add(c.size_bytes?);
    }
    (folders > 0).then(|| {
        format!(
            "{} in scanned folders   ·   {} · {} · {}",
            counted(files + folders, "item"),
            counted(folders, "folder"),
            counted(files, "file"),
            format_size(Some(bytes))
        )
    })
}

fn show_details(
    ui: &mut Ui,
    candidate: &rbu_core::JunkCandidate,
    reasons: &str,
    wizard: &WizardState,
) -> Option<usize> {
    let tokens = *theme::tokens(ui);
    if candidate.registration.is_some() {
        ui.add(egui::Label::new(RichText::new(reasons).size(12.0).color(tokens.text_muted)).wrap());
        return None;
    }
    let mut details = candidate.kind.label().to_owned();
    if let Some(tree) = &candidate.contents {
        if !tree.entries.is_empty() {
            if !reasons.is_empty() {
                ui.label(RichText::new(reasons).color(tokens.text_muted).size(11.5));
            }
            return contents::show(ui, candidate, tree, wizard);
        }
        details.push_str(&format!(" · {}", counted(1 + tree.subfolders, "folder")));
    }
    if let Some(n) = candidate.file_count {
        details.push_str(&format!(" · {}", counted(n, "file")));
    }
    if candidate.size_bytes.is_some() {
        details.push_str(&format!(" · {}", format_size(candidate.size_bytes)));
    } else if candidate.path.is_some() && !candidate.manual_only {
        details.push_str(" · Size not measured");
    }
    ui.label(RichText::new(details).size(11.5).color(tokens.text_muted));
    if !reasons.is_empty() {
        ui.add(egui::Label::new(RichText::new(reasons).size(12.0).color(tokens.text)).wrap());
    }
    None
}

fn item_count(n: usize) -> String {
    format!("{n} item{}", if n == 1 { "" } else { "s" })
}

/// Whether disabling a task must wait for elevation.
///
/// Only a proven user-scoped task can be disabled unelevated; a machine-wide
/// task and an unknown-scope task (`None`) are both blocked conservatively.
fn disable_task_blocked(scope: Option<rbu_core::StartupScope>, elevated: bool) -> bool {
    scope != Some(rbu_core::StartupScope::User) && !elevated
}

/// Second line of a manual-review row: the status of the last action and the
/// repair actions themselves.
///
/// The actions sit under the row rather than inside it: a service's two
/// buttons plus a 34px row would squeeze the path to nothing, and DESIGN.md
/// wants the leftover text readable before the buttons are.
fn manual_action_row(
    ui: &mut Ui,
    wizard: &WizardState,
    candidate: &rbu_core::JunkCandidate,
    elevated: bool,
    tokens: &theme::Tokens,
    pending: &mut Vec<(String, ManualRequest)>,
) {
    let action = wizard.manual_action(&candidate.id);
    ui.horizontal(|ui| {
        ui.add_space(24.0);
        status_text(ui, &action, tokens);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match candidate.kind {
                rbu_core::JunkKind::ScheduledTask => {
                    // Only a proven user task needs no administrator rights;
                    // machine-wide and unknown-scope tasks stay gated until
                    // elevated. The worker repeats the machine-wide guard.
                    let scope = wizard.task_scope(&candidate.id);
                    let blocked = disable_task_blocked(scope, elevated);
                    let busy = action.is_busy();
                    let enabled = !busy && !blocked;
                    // The label stays constant; the status line names the
                    // progress, so the row never reads as two different actions.
                    let response = ui
                        .add_enabled_ui(enabled, |ui| secondary_button(ui, "Disable task"))
                        .inner;
                    let response = if scope.is_none() {
                        if enabled {
                            response.on_hover_text("The task's scope could not be determined")
                        } else {
                            response
                                .on_disabled_hover_text("The task's scope could not be determined")
                        }
                    } else if blocked {
                        response.on_disabled_hover_text(
                            "Restart RBU as administrator to disable a machine-wide task",
                        )
                    } else {
                        response.on_hover_text("Disable this task without deleting it")
                    };
                    if response.clicked() {
                        pending.push((candidate.id.clone(), ManualRequest::DisableTask));
                    }
                }
                rbu_core::JunkKind::Service => {
                    if ghost_button(ui, "Open Services")
                        .on_hover_text("Open the Windows Services console")
                        .clicked()
                    {
                        pending.push((candidate.id.clone(), ManualRequest::OpenServices));
                    }
                    let has_key = candidate.registry_key.is_some();
                    let response = ui
                        .add_enabled_ui(has_key, |ui| secondary_button(ui, "Open in Regedit"))
                        .inner;
                    let response = if has_key {
                        response.on_hover_text("Jump to this service's registry key")
                    } else {
                        response.on_disabled_hover_text("This candidate has no registry key")
                    };
                    if response.clicked() {
                        pending.push((candidate.id.clone(), ManualRequest::OpenRegedit));
                    }
                }
                _ => {}
            }
        });
    });
    ui.add_space(4.0);
}

/// One-line result of the row's last action; the full text stays in a tooltip.
fn status_text(ui: &mut Ui, action: &crate::state::wizard::ManualAction, tokens: &theme::Tokens) {
    use crate::state::wizard::ManualAction;
    let (text, color) = match action {
        ManualAction::Idle => return,
        ManualAction::Busy => ("Disabling…", tokens.text_muted),
        ManualAction::Done(message) => (message.as_str(), tokens.success),
        ManualAction::Failed(message) => (message.as_str(), tokens.danger),
    };
    ui.add(egui::Label::new(RichText::new(text).size(11.0).color(color)).truncate())
        .on_hover_text(text);
}

/// Sends the collected manual-review request.
///
/// Only the scheduled-task disable tracks a pending state: opening Regedit or
/// Services is a navigation with no result to wait for.
fn apply_manual_request(
    wizard: &mut WizardState,
    commands: &Sender<GuiCommand>,
    candidate_id: &str,
    request: ManualRequest,
) {
    match request {
        ManualRequest::DisableTask => {
            if !wizard.begin_manual_action(candidate_id) {
                return;
            }
            let task_file = wizard
                .leftovers
                .iter()
                .find(|candidate| candidate.id == candidate_id)
                .and_then(|candidate| candidate.path.clone());
            let Some(task_file) = task_file else {
                wizard.finish_manual_action(
                    candidate_id,
                    Err("The task definition file is unavailable.".to_owned()),
                );
                return;
            };
            if commands
                .send(GuiCommand::DisableScheduledTask {
                    candidate_id: candidate_id.to_owned(),
                    task_file,
                })
                .is_err()
            {
                wizard.finish_manual_action(
                    candidate_id,
                    Err("The engine worker is not running".to_owned()),
                );
            }
        }
        ManualRequest::OpenRegedit => {
            let key = wizard
                .leftovers
                .iter()
                .find(|candidate| candidate.id == candidate_id)
                .and_then(|candidate| candidate.registry_key.clone());
            match key {
                Some(key) => {
                    let _ = commands.send(GuiCommand::OpenRegeditKey { key });
                }
                None => {
                    wizard.error = Some("This candidate has no registry key".to_owned());
                }
            }
        }
        ManualRequest::OpenServices => {
            if commands.send(GuiCommand::OpenServices).is_err() {
                wizard.error = Some("The engine worker is not running".to_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{disable_task_blocked, show};
    use crate::state::settings::ThemeSetting;
    use crate::state::wizard::{sample_candidate, WizardState};
    use crate::test_support::texts;
    use crate::worker::GuiCommand;
    use egui::{Context, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
    use rbu_core::{ConfidenceLevel, JunkKind, StartupScope};
    use std::sync::mpsc;

    const VIEW: Vec2 = Vec2::new(1100.0, 900.0);

    fn context() -> Context {
        let ctx = Context::default();
        crate::theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        let _ = crate::theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        let active = ctx.theme();
        let mut style = (*ctx.style_of(active)).clone();
        style.animation_time = 0.0;
        ctx.set_style_of(active, style);
        ctx
    }

    fn frame(
        ctx: &Context,
        wizard: &mut WizardState,
        commands: &mpsc::Sender<GuiCommand>,
        events: Vec<Event>,
    ) -> FullOutput {
        frame_with_elevation(ctx, wizard, commands, events, false)
    }

    fn frame_with_elevation(
        ctx: &Context,
        wizard: &mut WizardState,
        commands: &mpsc::Sender<GuiCommand>,
        events: Vec<Event>,
        elevated: bool,
    ) -> FullOutput {
        ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, VIEW)),
                events,
                ..Default::default()
            },
            |ui| {
                if !wizard.leftover_scanning && !wizard.leftovers.is_empty() {
                    super::toolbar(ui, wizard);
                }
                show(ui, wizard, commands, elevated);
                super::actions(ui, wizard, commands, elevated);
            },
        )
    }

    fn render(
        ctx: &Context,
        wizard: &mut WizardState,
        commands: &mpsc::Sender<GuiCommand>,
    ) -> FullOutput {
        let _ = frame(ctx, wizard, commands, Vec::new());
        frame(ctx, wizard, commands, Vec::new())
    }

    fn render_with_elevation(
        ctx: &Context,
        wizard: &mut WizardState,
        commands: &mpsc::Sender<GuiCommand>,
        elevated: bool,
    ) -> FullOutput {
        let _ = frame_with_elevation(ctx, wizard, commands, Vec::new(), elevated);
        frame_with_elevation(ctx, wizard, commands, Vec::new(), elevated)
    }

    fn pointer_button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn click(
        ctx: &Context,
        wizard: &mut WizardState,
        commands: &mpsc::Sender<GuiCommand>,
        pos: Pos2,
    ) -> FullOutput {
        click_with_elevation(ctx, wizard, commands, pos, false)
    }

    fn click_with_elevation(
        ctx: &Context,
        wizard: &mut WizardState,
        commands: &mpsc::Sender<GuiCommand>,
        pos: Pos2,
        elevated: bool,
    ) -> FullOutput {
        let _ = frame_with_elevation(
            ctx,
            wizard,
            commands,
            vec![Event::PointerMoved(pos)],
            elevated,
        );
        let _ = frame_with_elevation(
            ctx,
            wizard,
            commands,
            vec![pointer_button(pos, true)],
            elevated,
        );
        frame_with_elevation(
            ctx,
            wizard,
            commands,
            vec![pointer_button(pos, false)],
            elevated,
        )
    }

    fn text_center(shapes: &[egui::epaint::ClippedShape], label: &str) -> Pos2 {
        texts(shapes)
            .into_iter()
            .find(|(text, _)| text == label)
            .map(|(_, rect)| rect.center())
            .unwrap_or_else(|| panic!("missing painted text {label:?}"))
    }

    fn checkbox_center(shapes: &[egui::epaint::ClippedShape], display: &str) -> Pos2 {
        let label_rect = texts(shapes)
            .into_iter()
            .find(|(text, _)| text == display)
            .map(|(_, rect)| rect)
            .unwrap_or_else(|| panic!("missing candidate row {display:?}"));
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect)
                    if (rect.rect.width() - 16.0).abs() < 0.01
                        && (rect.rect.height() - 16.0).abs() < 0.01 =>
                {
                    Some(rect.rect.center())
                }
                _ => None,
            })
            .min_by(|a, b| {
                (a.y - label_rect.center().y)
                    .abs()
                    .total_cmp(&(b.y - label_rect.center().y).abs())
            })
            .expect("candidate checkbox")
    }

    fn path_candidate(
        id: &str,
        display: &str,
        confidence: ConfidenceLevel,
        hard_blocked: bool,
    ) -> rbu_core::JunkCandidate {
        let mut candidate = sample_candidate(id, JunkKind::InstallDirectory, confidence, false);
        candidate.display = display.into();
        candidate.hard_blocked = hard_blocked;
        candidate.selected_by_default = confidence != ConfidenceLevel::Bad;
        candidate.reasons = vec![if hard_blocked {
            "registry key is inside protected subtree software\\microsoft".into()
        } else {
            "Found 1 DLL. Another copy may still need these files.".into()
        }];
        candidate
    }

    fn leftover_wizard(candidates: Vec<rbu_core::JunkCandidate>) -> WizardState {
        let mut wizard = WizardState::default();
        wizard.on_leftovers(candidates, Vec::new());
        wizard
    }

    #[test]
    fn disable_task_gate_blocks_non_user_scopes_when_unelevated() {
        assert!(disable_task_blocked(None, false));
        assert!(disable_task_blocked(Some(StartupScope::Machine), false));
        assert!(!disable_task_blocked(Some(StartupScope::User), false));
        assert!(!disable_task_blocked(None, true));
        assert!(!disable_task_blocked(Some(StartupScope::Machine), true));
        assert!(!disable_task_blocked(Some(StartupScope::User), true));
    }

    #[test]
    fn finder_only_requests_a_search_and_direct_review_needs_no_unlock() {
        let ctx = context();
        let (commands, received) = mpsc::channel();
        let mut wizard = WizardState::default();
        wizard.open_finder();
        wizard.finder_name = Some("Editor".into());
        let output = render(&ctx, &mut wizard, &commands);
        let button = text_center(&output.shapes, "Find leftovers");
        let _ = click(&ctx, &mut wizard, &commands, button);
        assert!(
            matches!(received.try_recv(),Ok(GuiCommand::FindLeftovers(name)) if name=="Editor")
        );
        let mut c = sample_candidate(
            "local",
            JunkKind::AppDataDirectory,
            ConfidenceLevel::Questionable,
            false,
        );
        c.path = Some(r"C:\Local\Editor".into());
        c.requires_review = true;
        c.reasons = vec!["Includes 18 DLLs.".into()];
        wizard.on_leftovers(vec![c], vec![]);
        wizard.select_safe_leftovers();
        assert!(wizard.leftover_selected.is_empty());
        let output = render(&ctx, &mut wizard, &commands);
        assert!(!texts(&output.shapes)
            .iter()
            .any(|(s, _)| s.contains("Unlock risky")));
        let checkbox = checkbox_center(&output.shapes, r"C:\Local\Editor");
        let _ = click(&ctx, &mut wizard, &commands, checkbox);
        assert_eq!(wizard.cleanup_candidates(true).len(), 1);
        assert!(!wizard.leftover_risky_unlocked);
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn same_named_data_folders_show_separate_paths_and_totals_without_selecting() {
        use rbu_core::safety::{FolderPreview, PreviewEntry};
        let ctx = context();
        let (commands, received) = mpsc::channel();
        let local = r"C:\Users\Example\AppData\Local\editor";
        let roaming = r"C:\Users\Example\AppData\Roaming\Editor";
        let mut items = Vec::new();
        for (path, level, files, subfolders, bytes) in [
            (roaming, ConfidenceLevel::Good, 8, 10, 39739),
            (local, ConfidenceLevel::Bad, 106, 18, 84058988),
        ] {
            let mut c = sample_candidate(path, JunkKind::AppDataDirectory, level, false);
            c.requires_review = true;
            c.display = "Editor".into();
            c.path = Some(path.into());
            c.size_bytes = Some(bytes);
            c.file_count = Some(files);
            c.reasons = vec!["Folder name matches the app.".into()];
            if path == local {
                c.reasons
                    .push("Found 18 DLLs outside the install folder.".into());
            }
            c.contents = Some(
                FolderPreview {
                    subfolders,
                    entries: vec![PreviewEntry {
                        modified: None,
                        depth: 0,
                        name: "example.txt".into(),
                        bytes: Some(16),
                    }],
                }
                .into(),
            );
            items.push(c);
        }
        let mut nested = items[0].clone();
        nested.path = Some(std::path::Path::new(roaming).join("nested"));
        items.push(nested);
        assert!(super::folder_summary(&items).unwrap().contains("144 items"));
        items.pop();
        let mut wizard = leftover_wizard(items);
        wizard.select_safe_leftovers();
        assert!(wizard.leftover_selected.is_empty());
        let output = render(&ctx, &mut wizard, &commands);
        let painted = texts(&output.shapes);
        for label in [
            local,
            roaming,
            "144 items",
            "30 folders",
            "114 files",
            "80.2 MB",
            "18 DLLs",
            "38.8 KB",
            "Extra review",
            "Review app data",
        ] {
            assert!(
                painted.iter().any(|(s, _)| s.contains(label)),
                "missing {label}"
            );
        }
        assert!(texts(&output.shapes)
            .iter()
            .any(|(s, _)| s.contains("example.txt")));
        assert!(wizard.leftover_selected.is_empty());
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn browsing_folder_rows_keeps_sizes_aligned_and_selection_unchanged() {
        use rbu_core::safety::{FolderPreview, PreviewEntry};
        let ctx = context();
        let (commands, received) = mpsc::channel();
        let mut c = path_candidate("app", "App", ConfidenceLevel::Good, false);
        c.file_count = Some(2);
        c.size_bytes = Some(1041);
        c.contents = Some(
            FolderPreview {
                subfolders: 1,
                entries: vec![
                    PreviewEntry {
                        modified: None,
                        depth: 0,
                        name: "plugins".into(),
                        bytes: None,
                    },
                    PreviewEntry {
                        modified: None,
                        depth: 1,
                        name: "example.dll".into(),
                        bytes: Some(1024),
                    },
                    PreviewEntry {
                        modified: None,
                        depth: 0,
                        name: "long_name".repeat(40),
                        bytes: Some(17),
                    },
                ],
            }
            .into(),
        );
        let mut wizard = leftover_wizard(vec![c]);
        wizard.leftover_selected.clear();
        let output = render(&ctx, &mut wizard, &commands);
        let painted = texts(&output.shapes);
        assert!(painted.iter().any(|(s, _)| s == "example.dll"));
        let folder = text_center(&output.shapes, "plugins");
        let right = |name: &str| painted.iter().find(|(s, _)| s == name).unwrap().1.right();
        assert!((right("1.0 KB") - right("17 B")).abs() < 1.);
        click(
            &ctx,
            &mut wizard,
            &commands,
            egui::pos2(right("1.0 KB") - 8., folder.y),
        );
        for (key, expected) in [
            (None, false),
            (Some(egui::Key::ArrowLeft), false),
            (Some(egui::Key::ArrowRight), true),
            (Some(egui::Key::ArrowLeft), false),
            (Some(egui::Key::Space), true),
        ] {
            let events = key
                .map(|key| Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
                .into_iter()
                .collect();
            frame(&ctx, &mut wizard, &commands, events);
            let output = render(&ctx, &mut wizard, &commands);
            assert_eq!(
                texts(&output.shapes)
                    .iter()
                    .any(|(s, _)| s == "example.dll"),
                expected,
                "after {key:?}"
            );
            assert!(wizard.leftover_selected.is_empty());
            assert!(received.try_recv().is_err());
        }
    }

    #[test]
    fn nested_checkboxes_control_the_clean_command_independently_of_expansion() {
        use rbu_core::{
            junk::Mark,
            safety::{FolderPreview, PreviewEntry},
        };
        let ctx = context();
        let (commands, received) = mpsc::channel();
        let mut c = path_candidate("app", "App", ConfidenceLevel::Good, false);
        c.path = Some(r"C:\Example\App".into());
        c.file_count = Some(3);
        c.size_bytes = Some(60);
        c.contents = Some(
            FolderPreview {
                subfolders: 1,
                entries: [
                    (0, "profile", None),
                    (1, "keep.txt", Some(10)),
                    (1, "cache.db", Some(20)),
                    (0, "old.txt", Some(30)),
                ]
                .into_iter()
                .map(|(depth, name, bytes)| PreviewEntry {
                    depth,
                    name: name.into(),
                    bytes,
                    modified: None,
                })
                .collect(),
            }
            .into(),
        );
        let mut w = leftover_wizard(vec![c.clone()]);
        w.clear_leftovers();
        let press = |w: &mut WizardState, name: &str, check: bool| {
            let output = render(&ctx, w, &commands);
            let pos = if check {
                checkbox_center(&output.shapes, name)
            } else {
                text_center(&output.shapes, name)
            };
            click(&ctx, w, &commands, pos);
        };
        press(&mut w, "profile", true);
        assert_eq!(w.selection_totals(), (3, 5, Some(30)));
        press(&mut w, "Select all", false);
        assert_eq!(w.selection_totals(), (5, 5, Some(60)));
        press(&mut w, "keep.txt", true);
        assert_eq!(w.selection_totals(), (2, 5, Some(50)));
        assert_eq!(w.partial["app"].mark(0), Mark::Mixed);
        press(&mut w, "Collapse all", false);
        assert!(!texts(&render(&ctx, &mut w, &commands).shapes)
            .iter()
            .any(|(s, _)| s == "keep.txt"));
        press(&mut w, "Expand all", false);
        press(&mut w, "profile", false);
        press(&mut w, "old.txt", true);
        assert_eq!(w.selection_totals(), (1, 5, Some(20)));
        // Even a previously enabled reboot fallback must respect exclusions.
        w.leftover_delete_on_reboot = true;
        let output = render_with_elevation(&ctx, &mut w, &commands, true);
        let clean = text_center(&output.shapes, "Clean 1 item");
        let _ = click_with_elevation(&ctx, &mut w, &commands, clean, true);
        let GuiCommand::Cleanup {
            choices,
            delete_on_reboot: false,
            ..
        } = received.try_recv().unwrap()
        else {
            panic!("expected cleanup")
        };
        assert_eq!(choices.len(), 1);
        let rbu_core::junk::CleanupChoice::Only(partial) = &choices["app"] else {
            panic!("must not clean the entire folder")
        };
        assert_eq!(partial.mark(1), Mark::None);
        assert_eq!(partial.mark(2), Mark::All);
        assert_eq!(partial.mark(3), Mark::None);
        press(&mut w, "Clear", false);
        assert_eq!(w.selection_totals(), (1, 5, Some(20)));
        w.open_finder();
        w.finder_searched = true;
        w.on_leftovers(vec![c], vec![]);
        let _ = text_center(&render(&ctx, &mut w, &commands).shapes, "keep.txt");
        assert!(w.partial.is_empty());
    }

    #[test]
    fn rescan_reuses_the_uninstall_and_resets_previous_selections() {
        let ctx = context();
        let (commands, received) = mpsc::channel();
        let c = path_candidate("app", "App", ConfidenceLevel::Good, false);
        let mut w = leftover_wizard(vec![c.clone()]);
        w.select_all_leftovers();
        w.set_trees_open(false);
        let out = render(&ctx, &mut w, &commands);
        click(
            &ctx,
            &mut w,
            &commands,
            text_center(&out.shapes, "Scan again"),
        );
        assert!(matches!(
            received.try_recv(),
            Ok(GuiCommand::RescanLeftovers)
        ));
        assert!(w.leftover_scanning && w.leftover_selected.is_empty());
        w.on_leftovers(vec![c], vec![]);
        assert!(w.trees_open && w.leftover_selected.is_empty());
        assert!(!w.leftover_scanning);
    }

    #[test]
    fn scrolling_either_review_keeps_the_toolbar_and_cleanup_actions_in_view() {
        use rbu_core::safety::{FolderPreview, PreviewEntry};
        for finder in [false, true] {
            let ctx = context();
            let (commands, rx) = mpsc::channel();
            let mut candidate = path_candidate("app", "Example", ConfidenceLevel::Good, false);
            candidate.file_count = Some(150);
            candidate.contents = Some(
                FolderPreview {
                    subfolders: 0,
                    entries: (0..150)
                        .map(|i| PreviewEntry {
                            depth: 0,
                            name: format!("session-{i}.log"),
                            bytes: Some(12),
                            modified: None,
                        })
                        .collect(),
                }
                .into(),
            );
            let mut w = WizardState::default();
            if finder {
                w.open_finder();
                w.finder_name = Some("Example".into());
                w.finder_searched = true;
            }
            w.on_leftovers(vec![candidate], vec![]);
            w.select_all_leftovers();
            let mut draw = |events| {
                ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(700., 620.))),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        super::super::show(ui, &mut w, &commands, true, &Default::default());
                    },
                )
            };
            draw(vec![]);
            let before = draw(vec![]);
            let first = text_center(&before.shapes, "session-0.log");
            let mut after = draw(vec![]);
            for _ in 0..8 {
                after = draw(vec![
                    Event::PointerMoved(first),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0., -150.),
                        phase: egui::TouchPhase::Move,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
            let labels = texts(&after.shapes);
            assert!(!labels.iter().any(|(s, _)| s == "session-0.log"));
            assert!(labels.iter().any(|(s, _)| s.starts_with("session-")));
            for button in ["Select all", "Clear", "Collapse all", "Clean 151 items"] {
                let top = text_center(&before.shapes, button);
                let scrolled = text_center(&after.shapes, button);
                assert!(
                    (top.y - scrolled.y).abs() < 1. && (0.0..620.0).contains(&scrolled.y),
                    "{button}: {top:?} -> {scrolled:?}"
                );
            }
            let clear = text_center(&after.shapes, "Clear");
            draw(vec![
                Event::PointerMoved(clear),
                pointer_button(clear, true),
            ]);
            draw(vec![pointer_button(clear, false)]);
            assert!(w.leftover_selected.is_empty());
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn large_previews_paint_only_visible_files() {
        use rbu_core::safety::{FolderPreview, PreviewEntry};
        let ctx = context();
        let (commands, received) = mpsc::channel();
        let mut c = path_candidate("app", "App", ConfidenceLevel::Good, false);
        c.file_count = Some(10_000);
        c.contents = Some(
            FolderPreview {
                subfolders: 0,
                entries: (0..10_000)
                    .map(|i| PreviewEntry {
                        modified: None,
                        depth: 0,
                        name: format!("file-{i}.dll"),
                        bytes: Some(3),
                    })
                    .collect(),
            }
            .into(),
        );
        let mut wizard = leftover_wizard(vec![c]);
        let output = render(&ctx, &mut wizard, &commands);
        let painted = texts(&output.shapes);
        let files = painted
            .iter()
            .filter(|(s, _)| s.starts_with("file-"))
            .count();
        assert!((1..40).contains(&files), "painted {files} file rows");
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn select_all_and_clear_work_in_the_finder_without_starting_cleanup() {
        let ctx = context();
        let (commands, received) = mpsc::channel();
        let mut wizard = WizardState::default();
        wizard.open_finder();
        wizard.finder_name = Some("Editor".into());
        wizard.finder_searched = true;
        let mut local = sample_candidate(
            "local",
            JunkKind::AppDataDirectory,
            ConfidenceLevel::Questionable,
            false,
        );
        local.requires_review = true;
        local.path = Some(r"C:\Local\Editor".into());
        let mut roaming = local.clone();
        roaming.id = "roaming".into();
        roaming.confidence = ConfidenceLevel::Good;
        roaming.path = Some(r"C:\Roaming\Editor".into());
        wizard.on_leftovers(vec![local, roaming], vec![]);
        assert!(wizard.leftover_selected.is_empty());
        for (button, count) in [("Select all", 2), ("Clear", 0), ("Select all", 2)] {
            let output = render(&ctx, &mut wizard, &commands);
            let pos = text_center(&output.shapes, button);
            let _ = click(&ctx, &mut wizard, &commands, pos);
            assert_eq!(wizard.cleanup_candidates(true).len(), count);
            assert!(!wizard.cleanup_pending);
            assert!(received.try_recv().is_err());
        }
        let output = render(&ctx, &mut wizard, &commands);
        let _ = text_center(&output.shapes, "Clean 2 items");
        let checkbox = checkbox_center(&output.shapes, r"C:\Local\Editor");
        let _ = click(&ctx, &mut wizard, &commands, checkbox);
        assert_eq!(wizard.cleanup_candidates(true).len(), 1);
        assert!(wizard.leftover_selected.contains("roaming"));
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn select_all_respects_locks_blocks_manual_items_and_registry_options() {
        let mut wizard = leftover_wizard(vec![
            path_candidate("ok", "Example", ConfidenceLevel::Good, false),
            path_candidate("risky", "Driver", ConfidenceLevel::Bad, false),
            path_candidate("blocked", "System", ConfidenceLevel::Bad, true),
            sample_candidate("manual", JunkKind::Service, ConfidenceLevel::Good, true),
            sample_candidate(
                "reg",
                JunkKind::AppRegistryKey,
                ConfidenceLevel::Good,
                false,
            ),
        ]);
        wizard.options.backup_registry = false;
        wizard.select_all_leftovers();
        assert_eq!(wizard.leftover_selected, ["ok".to_owned()].into());
        assert!(!wizard.leftover_risky_unlocked);
        let ctx = context();
        let (commands, _received) = mpsc::channel();
        let output = render(&ctx, &mut wizard, &commands);
        let _ = text_center(&output.shapes, "1 of 1 selected · 4 unavailable");
        wizard.set_leftover_risky_unlocked(true);
        wizard.select_all_leftovers();
        let output = render(&ctx, &mut wizard, &commands);
        let _ = text_center(&output.shapes, "2 of 2 selected · 3 unavailable");
        assert_eq!(
            wizard.leftover_selected,
            ["ok".to_owned(), "risky".to_owned()].into()
        );
        wizard.set_leftover_risky_unlocked(false);
        assert_eq!(wizard.leftover_selected, ["ok".to_owned()].into());
        wizard.options.backup_registry = true;
        wizard.select_all_leftovers();
        assert_eq!(
            wizard.leftover_selected,
            ["ok".to_owned(), "reg".to_owned()].into()
        );
    }

    #[test]
    fn select_likely_excludes_uncertain_matches_even_when_unlocked() {
        let mut wizard = leftover_wizard(vec![
            path_candidate("uncertain", "Check", ConfidenceLevel::Questionable, false),
            path_candidate("likely", "Likely", ConfidenceLevel::Good, false),
        ]);
        assert!(!wizard.leftover_selected.contains("uncertain"));
        wizard.set_leftover_risky_unlocked(true);
        wizard.select_safe_leftovers();
        assert!(wizard.leftover_selected.contains("likely"));
        assert!(!wizard.leftover_selected.contains("uncertain"));
    }

    #[test]
    fn clicking_a_candidate_checkbox_selects_it_and_enables_clean() {
        let ctx = context();
        let (commands, received) = mpsc::channel();
        let display = r"C:\Program Files\Good";
        let mut wizard = leftover_wizard(vec![path_candidate(
            "junk:good",
            display,
            ConfidenceLevel::Good,
            false,
        )]);
        wizard.clear_leftovers();

        let output = render(&ctx, &mut wizard, &commands);
        assert!(wizard.leftover_selected.is_empty());
        let checkbox = checkbox_center(&output.shapes, display);
        let _ = click(&ctx, &mut wizard, &commands, checkbox);

        assert!(wizard.leftover_selected.contains("junk:good"));
        let output = render(&ctx, &mut wizard, &commands);
        let clean_label = "Clean 1 item";
        let _ = text_center(&output.shapes, clean_label);

        let _ = click(&ctx, &mut wizard, &commands, checkbox);
        assert!(wizard.leftover_selected.is_empty());
        let output = render(&ctx, &mut wizard, &commands);
        assert!(texts(&output.shapes)
            .iter()
            .any(|(text, _)| text == "Clean 0 items"));
        let checkbox = checkbox_center(&output.shapes, display);
        let _ = click(&ctx, &mut wizard, &commands, checkbox);
        assert!(wizard.leftover_selected.contains("junk:good"));
        let output = render(&ctx, &mut wizard, &commands);
        let clean = text_center(&output.shapes, clean_label);
        let _ = click(&ctx, &mut wizard, &commands, clean);

        match received
            .try_recv()
            .expect("Clean must send a cleanup command")
        {
            GuiCommand::Cleanup {
                choices,
                allow_risky,
                ..
            } => {
                assert_eq!(choices.into_keys().collect::<Vec<_>>(), vec!["junk:good"]);
                assert!(!allow_risky);
            }
            _ => panic!("unexpected command"),
        }
    }

    #[test]
    fn risky_backup_has_a_working_unlock_but_stays_out_of_bulk_selection() {
        let ctx = context();
        let (commands, _rx) = mpsc::channel();
        let display = r"C:\Local\.Example.backups";
        let mut item = path_candidate("backup", display, ConfidenceLevel::Bad, false);
        item.kind = rbu_core::JunkKind::AppDataDirectory;
        item.path = Some(display.into());
        item.requires_review = true;
        let mut wizard = leftover_wizard(vec![item]);
        let output = render(&ctx, &mut wizard, &commands);
        let unlock = text_center(&output.shapes, "Unlock risky items");
        let _ = click(&ctx, &mut wizard, &commands, unlock);
        assert!(wizard.leftover_risky_unlocked);
        wizard.select_all_leftovers();
        assert!(wizard.leftover_selected.is_empty());
        let output = render(&ctx, &mut wizard, &commands);
        let checkbox = checkbox_center(&output.shapes, display);
        let _ = click(&ctx, &mut wizard, &commands, checkbox);
        assert!(wizard.leftover_selected.contains("backup"));
    }

    #[test]
    fn bad_non_system_candidates_unlock_and_select_after_confirmation() {
        let ctx = context();
        let (commands, received) = mpsc::channel();
        let display = r"C:\Program Files\Risky";
        let mut wizard = leftover_wizard(vec![path_candidate(
            "junk:risky",
            display,
            ConfidenceLevel::Bad,
            false,
        )]);

        let output = render(&ctx, &mut wizard, &commands);
        let checkbox = checkbox_center(&output.shapes, display);
        let _ = click(&ctx, &mut wizard, &commands, checkbox);
        assert!(
            wizard.leftover_selected.is_empty(),
            "a locked risky item must not be selectable"
        );

        let output = render(&ctx, &mut wizard, &commands);
        let unlock = text_center(&output.shapes, "Unlock risky items");
        let _ = click(&ctx, &mut wizard, &commands, unlock);
        assert!(wizard.leftover_risky_unlocked);
        let output = render(&ctx, &mut wizard, &commands);
        assert!(
            texts(&output.shapes)
                .iter()
                .any(|(text, _)| text.contains("Risky items are unlocked")),
            "unlocking must paint the danger confirmation note"
        );
        assert!(texts(&output.shapes)
            .iter()
            .any(|(text, _)| text == "Lock risky items"));

        let checkbox = checkbox_center(&output.shapes, display);
        let _ = click(&ctx, &mut wizard, &commands, checkbox);
        assert!(wizard.leftover_selected.contains("junk:risky"));
        let output = render(&ctx, &mut wizard, &commands);
        let clean_label = "Clean 1 item";
        let clean = text_center(&output.shapes, clean_label);
        let _ = click(&ctx, &mut wizard, &commands, clean);

        match received
            .try_recv()
            .expect("unlocked risky item must be cleanable")
        {
            GuiCommand::Cleanup {
                choices,
                allow_risky,
                ..
            } => {
                assert_eq!(choices.into_keys().collect::<Vec<_>>(), vec!["junk:risky"]);
                assert!(allow_risky);
            }
            _ => panic!("unexpected command"),
        }
    }

    #[test]
    fn hard_blocked_system_candidate_stays_unselectable_with_visible_reason() {
        let ctx = context();
        let (commands, received) = mpsc::channel();
        let display = r"C:\Windows\System32";
        let mut wizard = leftover_wizard(vec![path_candidate(
            "junk:blocked",
            display,
            ConfidenceLevel::Bad,
            true,
        )]);

        let output = render(&ctx, &mut wizard, &commands);
        assert!(
            texts(&output.shapes)
                .iter()
                .any(|(text, _)| text.contains("inside protected subtree")),
            "hard-blocked row must paint its inline reason"
        );
        assert!(
            texts(&output.shapes)
                .iter()
                .any(|(text, _)| text.contains("All remaining candidates are blocked")),
            "the footer must explain why Clean is disabled"
        );
        let checkbox = checkbox_center(&output.shapes, display);
        let _ = click(&ctx, &mut wizard, &commands, checkbox);
        assert!(wizard.leftover_selected.is_empty());
        assert!(wizard.cleanup_candidates(true).is_empty());
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn unlocking_risky_items_never_enables_hard_blocked_candidates() {
        let ctx = context();
        let (commands, _received) = mpsc::channel();
        let risky_display = r"C:\Program Files\Risky";
        let blocked_display = r"C:\Windows\System32";
        let mut wizard = leftover_wizard(vec![
            path_candidate("junk:risky", risky_display, ConfidenceLevel::Bad, false),
            path_candidate("junk:blocked", blocked_display, ConfidenceLevel::Bad, true),
        ]);

        let output = render(&ctx, &mut wizard, &commands);
        let unlock = text_center(&output.shapes, "Unlock risky items");
        let _ = click(&ctx, &mut wizard, &commands, unlock);
        assert!(wizard.leftover_risky_unlocked);

        let output = render(&ctx, &mut wizard, &commands);
        let blocked = checkbox_center(&output.shapes, blocked_display);
        let _ = click(&ctx, &mut wizard, &commands, blocked);
        assert!(
            !wizard.leftover_selected.contains("junk:blocked"),
            "a hard-blocked item must stay unselectable after unlocking risky items"
        );
        let risky = checkbox_center(&output.shapes, risky_display);
        let _ = click(&ctx, &mut wizard, &commands, risky);
        assert!(wizard.leftover_selected.contains("junk:risky"));
    }

    #[test]
    fn elevated_delete_on_reboot_checkbox_toggles_and_requests_fallback() {
        let ctx = context();
        let (commands, received) = mpsc::channel();
        let display = r"C:\Program Files\Good";
        let mut wizard = leftover_wizard(vec![path_candidate(
            "junk:good",
            display,
            ConfidenceLevel::Good,
            false,
        )]);
        let label = "Schedule locked items for deletion on reboot";

        let output = render_with_elevation(&ctx, &mut wizard, &commands, true);
        let reboot_checkbox = checkbox_center(&output.shapes, label);
        assert!(!wizard.leftover_delete_on_reboot);
        let _ = click_with_elevation(&ctx, &mut wizard, &commands, reboot_checkbox, true);
        assert!(wizard.leftover_delete_on_reboot);

        let output = render_with_elevation(&ctx, &mut wizard, &commands, true);
        let clean = text_center(&output.shapes, "Clean 1 item");
        let _ = click_with_elevation(&ctx, &mut wizard, &commands, clean, true);

        match received
            .try_recv()
            .expect("Clean must send a cleanup command")
        {
            GuiCommand::Cleanup {
                delete_on_reboot, ..
            } => assert!(delete_on_reboot),
            _ => panic!("unexpected command"),
        }
    }

    #[test]
    fn unelevated_delete_on_reboot_checkbox_is_disabled_and_stays_off() {
        let ctx = context();
        let (commands, received) = mpsc::channel();
        let display = r"C:\Program Files\Good";
        let mut wizard = leftover_wizard(vec![path_candidate(
            "junk:good",
            display,
            ConfidenceLevel::Good,
            false,
        )]);
        let label = "Schedule locked items for deletion on reboot";

        let output = render_with_elevation(&ctx, &mut wizard, &commands, false);
        let reboot_checkbox = checkbox_center(&output.shapes, label);
        let _ = click_with_elevation(&ctx, &mut wizard, &commands, reboot_checkbox, false);
        assert!(
            !wizard.leftover_delete_on_reboot,
            "a non-elevated run must never enable the reboot fallback"
        );

        let output = render_with_elevation(&ctx, &mut wizard, &commands, false);
        let clean = text_center(&output.shapes, "Clean 1 item");
        let _ = click_with_elevation(&ctx, &mut wizard, &commands, clean, false);

        match received
            .try_recv()
            .expect("Clean must send a cleanup command")
        {
            GuiCommand::Cleanup {
                delete_on_reboot, ..
            } => assert!(!delete_on_reboot),
            _ => panic!("unexpected command"),
        }
    }
}

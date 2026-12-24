//! Review stage: the selected apps, their warnings, and the remove action.

use super::*;

pub(super) fn show(
    ui: &mut Ui,
    wizard: &mut WizardState,
    elevated: bool,
    dead: &BTreeSet<String>,
    remove_dead: &mut Vec<String>,
    mut icons: Option<IconResources<'_>>,
) -> bool {
    let tokens = *theme::tokens(ui);
    let restart = elevation_notice(ui, wizard, elevated);
    if wizard.is_force() {
        notice(
            ui,
            Tone::Danger,
            "Force Uninstall skips the vendor uninstaller. Only detected files, registry keys and shortcuts are removed.\nRBU backs up registry keys first. This action cannot be undone.",
        );
        ui.add_space(4.0);
        force_confirmation_checkbox(ui, &mut wizard.force_confirmed);
        ui.add_space(6.0);
    }
    let dead_ids = wizard.dead_registry_queued_ids(dead);
    if !dead_ids.is_empty() {
        ui.add_space(6.0);
        notice(
            ui,
            Tone::Warning,
            "Some selected apps have no uninstaller executable and cannot run normally.",
        );
        if secondary_button(ui, "Remove dead entries instead…").clicked() {
            remove_dead.extend(dead_ids);
            wizard.close();
        }
    }
    if !wizard.protected_skipped.is_empty() {
        ui.add_space(6.0);
        let names = wizard
            .protected_skipped
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let more = wizard.protected_skipped.len().saturating_sub(3);
        let suffix = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        notice(
            ui,
            Tone::Neutral,
            &format!(
                "Skipped {} protected app(s): {names}{suffix}. Unprotect an app to include it.",
                wizard.protected_skipped.len()
            ),
        );
    }
    if !wizard.force_skipped.is_empty() {
        ui.add_space(6.0);
        let names = wizard
            .force_skipped
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let more = wizard.force_skipped.len().saturating_sub(3);
        let suffix = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        notice(
            ui,
            Tone::Warning,
            &format!(
                "Skipped {} app(s) that Force Uninstall cannot safely remove: {names}{suffix}.",
                wizard.force_skipped.len()
            ),
        );
    }
    let mut remove = None;
    card(ui, |ui| {
        section_title(
            ui,
            if wizard.apps.len() == 1 {
                "Selected app"
            } else {
                "Selected apps"
            },
        );
        ui.add_space(4.0);
        if wizard.apps.is_empty() {
            ui.label("No apps left in this list. Cancel to return to Applications.");
        }
        for (index, app) in wizard.apps.iter().enumerate() {
            ui.push_id(&app.id, |ui| {
                ui.horizontal_top(|ui| {
                    let spacing = ui.spacing().item_spacing.x;
                    let detail_width =
                        (ui.available_width() - 32.0 - 135.0 - 2.0 * spacing).max(96.0);
                    if let Some((cache, requests)) = icons.as_mut() {
                        crate::ui::app_icon(ui, app, 32.0, cache, requests);
                    } else {
                        crate::ui::initial_tile(ui, &app.display_name, 32.0, false);
                    }
                    ui.allocate_ui_with_layout(
                        egui::vec2(detail_width, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(detail_width);
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.add(
                                egui::Label::new(theme::semibold(&app.display_name, 14.0)).wrap(),
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(details(app))
                                        .size(11.5)
                                        .color(tokens.text_muted),
                                )
                                .wrap(),
                            );
                            if !wizard.is_force() {
                                for warning in app_warnings(app) {
                                    ui.label(
                                        RichText::new(warning).size(11.0).color(tokens.warning),
                                    );
                                }
                            }
                            if wizard.is_force() {
                                if let Some(location) = &app.install_location {
                                    ui.label(
                                        RichText::new(format!(
                                            "Leftover scan root: {}",
                                            location.display()
                                        ))
                                        .size(11.0)
                                        .color(tokens.text_muted),
                                    );
                                }
                            }
                            if !wizard.is_force()
                                && wizard.options.quiet_overrides.contains_key(&app.id)
                            {
                                ui.label(
                                    RichText::new("Custom quiet flags")
                                        .size(11.0)
                                        .color(tokens.accent_text),
                                );
                            }
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                        if ghost_button(ui, "Remove from list")
                            .on_hover_text("Exclude this app from this run. It stays installed.")
                            .clicked()
                        {
                            remove = Some(index);
                        }
                    });
                });
            });
            if index + 1 < wizard.apps.len() {
                crate::ui::hairline(ui, tokens.divider);
            }
        }
    });
    if !wizard.is_force() {
        ui.add_space(4.0);
        let message = if wizard.options.backup_registry {
            "After uninstall, review leftover files, folders and registry keys before cleanup."
        } else {
            "After uninstall, review leftover files and folders. Registry cleanup is off in Options."
        };
        ui.label(RichText::new(message).size(12.0).color(tokens.text_muted));
    }
    if let Some(index) = remove {
        wizard.remove_app(index);
    }
    restart
}

fn details(app: &AppEntry) -> String {
    let mut parts = Vec::new();
    for field in [app.publisher.as_deref(), app.version.as_deref()]
        .into_iter()
        .flatten()
    {
        let text = field.trim();
        if !text.is_empty()
            && !text.eq_ignore_ascii_case("unknown")
            && !app.display_name.eq_ignore_ascii_case(text)
        {
            parts.push(text);
        }
    }
    parts.push(app.source_label());
    for label in [
        installer_label(app.installer_type),
        quiet_label(app.quiet_support),
    ] {
        if label != "Unknown" && !parts.contains(&label) {
            parts.push(label);
        }
    }
    parts.join(" · ")
}

pub(super) fn actions(ui: &mut Ui, wizard: &mut WizardState) {
    let next = ui
        .add_enabled_ui(wizard.can_start(), |ui| primary_button(ui, "Next"))
        .inner;
    let next = if wizard.is_force() && !wizard.force_confirmed {
        next.on_disabled_hover_text(
            "Confirm that you understand Force Uninstall skips the native uninstaller",
        )
    } else {
        next
    };
    if next.clicked() {
        record_advance(ui, &next);
        wizard.begin_options();
    }
    if ghost_button(ui, "Cancel").clicked() {
        wizard.close();
    }
}

fn force_confirmation_checkbox(ui: &mut Ui, confirmed: &mut bool) -> egui::Response {
    let before = *confirmed;
    let response = fluent_checkbox_row(
        ui,
        *confirmed,
        "I understand Force Uninstall skips the native uninstaller",
        true,
    );
    if response.clicked() {
        *confirmed = !*confirmed;
    }
    // egui treats Enter as a primary click for focused widgets. Force Review
    // reserves its checkbox for an explicit pointer click or Space, so undo
    // any Enter-driven toggle before it can satisfy `can_start`.
    if response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
        *confirmed = before;
    }
    response.on_hover_text(
        "Required before a Force Uninstall run can start. Click or press Space with the checkbox focused; Enter never confirms it.",
    )
}

fn app_warnings(app: &AppEntry) -> Vec<String> {
    let mut warnings = Vec::new();
    if app.source == AppSource::Steam {
        warnings.push("Steam apps must be uninstalled through Steam.".into());
    }
    if app.source != AppSource::AppX
        && app
            .uninstall_string
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
        && app
            .quiet_uninstall_string
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
    {
        warnings.push("No uninstall command; this app will fail.".into());
    }
    if app.is_system_component {
        warnings.push("System component selected.".into());
    }
    if app.quiet_support == rbu_core::QuietSupport::Unsupported {
        warnings.push("Installer is known to be interactive.".into());
    }
    if app
        .uninstaller_command()
        .is_some_and(rbu_core::util::is_launcher_protocol)
    {
        warnings.push(
            "Uninstall hands off to an external launcher and cannot run unattended; RBU will skip it."
                .into(),
        );
    }
    warnings
}

trait AppSourceLabel {
    fn source_label(&self) -> &'static str;
}

impl AppSourceLabel for AppEntry {
    fn source_label(&self) -> &'static str {
        crate::state::sort::source_label(self.source)
    }
}

#[cfg(test)]
mod tests {
    use super::force_confirmation_checkbox;
    use egui::{Context, Event, Key, Modifiers, RawInput};

    fn key_event(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn enter_never_confirms_force_checkbox_while_space_does() {
        let ctx = Context::default();
        let mut confirmed = false;
        let _ = ctx.run_ui(RawInput::default(), |ui| {
            let response = force_confirmation_checkbox(ui, &mut confirmed);
            response.request_focus();
        });
        let _ = ctx.run_ui(
            RawInput {
                events: vec![key_event(Key::Enter)],
                ..Default::default()
            },
            |ui| {
                let _ = force_confirmation_checkbox(ui, &mut confirmed);
            },
        );
        assert!(
            !confirmed,
            "Enter must not confirm the Force Review checkbox"
        );
        let _ = ctx.run_ui(
            RawInput {
                events: vec![key_event(Key::Space)],
                ..Default::default()
            },
            |ui| {
                let _ = force_confirmation_checkbox(ui, &mut confirmed);
            },
        );
        assert!(confirmed, "Space toggles the focused Force Review checkbox");
    }
}

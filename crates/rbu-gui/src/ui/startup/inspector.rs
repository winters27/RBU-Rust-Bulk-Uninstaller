//! Docked right Startup Inspector: the entry's metadata, command, location and
//! actions, in the same card the Applications Inspector uses.

use rbu_core::ports::{RegistryHive, RegistryKey, RegistryView};

use super::*;
use crate::ui::inspector::{close_button, danger_cta, field, mono_block, row_button, section};
use crate::ui::{focus_ring, row_action_button, secondary_visuals};

/// `Remove startup entry` plus the divider above it, kept out of the scroll region.
const FOOTER_HEIGHT: f32 = 55.0;

pub(crate) fn show(
    ui: &mut Ui,
    entry: &StartupEntry,
    owner: Option<(&str, &str)>,
    state: &mut StartupUiState,
    context: &mut StartupContext<'_>,
    actions: &mut Vec<StartupAction>,
) {
    let tokens = *theme::tokens(ui);
    let card = egui::Frame::new()
        .fill(tokens.surface)
        .stroke(egui::Stroke::new(1.0, tokens.border))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(Margin::same(14));
    card.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        // A vertical `ScrollArea` hands its content an unbounded width, so a
        // `horizontal_wrapped` row would never wrap. Pin the content width.
        let content_width = ui.available_width();
        let scroll_height = (ui.available_height() - FOOTER_HEIGHT).max(120.0);

        let mut close = false;
        let mut toggle = None;
        let mut go_to_app = None;
        let mut open_location = false;
        let mut open_key = None;
        let mut copy = false;

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(scroll_height)
            .show(ui, |ui| {
                ui.set_min_width(content_width);
                ui.set_max_width(content_width);
                ui.horizontal(|ui| {
                    startup_icon(
                        ui,
                        entry,
                        owner.and_then(|(app_id, _)| context.model.app(app_id)),
                        36.0,
                        context.icons,
                        context.requests,
                        !entry.enabled,
                    );
                    ui.add_space(2.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if close_button(ui) {
                            close = true;
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.vertical(|ui| {
                                ui.set_max_width(ui.available_width());
                                ui.add(
                                    egui::Label::new(
                                        theme::semibold(&entry.name, 14.0).color(tokens.text),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&entry.name);
                                let subtitle = format!(
                                    "{} · {}",
                                    entry.source.label(),
                                    scope_label(entry.scope)
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(subtitle).size(11.5).color(tokens.text_muted),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                    });
                });
                ui.add_space(10.0);

                section(ui, "Entry");
                field(
                    ui,
                    "Status",
                    if entry.enabled { "Enabled" } else { "Disabled" },
                    false,
                );

                field(
                    ui,
                    "Scope",
                    if entry.scope == StartupScope::Machine {
                        "Machine — every user"
                    } else {
                        "User — this user"
                    },
                    false,
                );
                if let Some(app_id) = owner_field(ui, owner) {
                    go_to_app = Some(app_id);
                }

                if let Some(path) = &entry.missing_target {
                    ui.label(RichText::new("Target missing").color(tokens.warning));
                    mono_block(ui, &path.display().to_string(), true);
                    if entry.launch_path.is_some() {
                        ui.label("After removal, review the launcher files for cleanup.");
                    }
                }
                section(ui, "Command");
                mono_block(ui, &entry.command, true);
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Location / Registry key")
                        .size(11.0)
                        .color(tokens.text_faint),
                );
                mono_block(ui, &entry.location, true);

                ui.add_space(10.0);
                let block = edit_block_reason(entry, context.elevated);
                let busy = state.busy;
                ui.horizontal_wrapped(|ui| {
                    // The row must wrap at the panel minimum, so it applies the
                    // visuals in place and uses plain buttons that report their
                    // true size.
                    secondary_visuals(ui);
                    let enabled = block.is_none() && !busy;
                    let label = if entry.enabled { "Disable" } else { "Enable" };
                    let toggle_button =
                        row_button(ui, enabled, row_action_button(ui, label, enabled));
                    let toggle_button = match block {
                        Some(reason) => toggle_button.on_disabled_hover_text(reason),
                        None if busy => {
                            toggle_button.on_disabled_hover_text("An entry operation is running")
                        }
                        None => toggle_button,
                    };
                    if toggle_button.clicked() {
                        toggle = Some(!entry.enabled);
                    }

                    if row_button(ui, true, row_action_button(ui, "Open folder", true))
                        .on_hover_text("Open the folder that holds this command's executable")
                        .clicked()
                    {
                        open_location = true;
                    }
                    if let Some(key) = registry_key(entry) {
                        if row_button(ui, true, row_action_button(ui, "Open in Regedit", true))
                            .on_hover_text(format!("Open Regedit at {}", key.path))
                            .clicked()
                        {
                            open_key = Some(key);
                        }
                    }
                    if row_button(ui, true, row_action_button(ui, "Copy cmd", true))
                        .on_hover_text("Copy the startup command")
                        .clicked()
                    {
                        copy = true;
                    }
                    if let Some(app) = uninstall_owner(entry, context.model) {
                        if row_button(
                            ui,
                            !busy,
                            row_action_button(ui, uninstall_label(&app.display_name), !busy),
                        )
                        .on_hover_text(format!("Review uninstalling {}", app.display_name))
                        .clicked()
                        {
                            actions.push(StartupAction::UninstallApp {
                                app_id: app.id.clone(),
                            });
                        }
                    }
                    if owner.is_some()
                        && row_button(ui, true, row_action_button(ui, "Go to app", true)).clicked()
                    {
                        go_to_app = owner.map(|(app_id, _)| app_id.to_owned());
                    }
                });
            });

        // The CTA is pinned below the scroll region, not scrolled with it.
        ui.add_space(8.0);
        let width = ui.available_width();
        let (rule, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
        ui.painter().rect_filled(rule, 0.0, tokens.divider);
        ui.add_space(8.0);
        let blocked = entry.scope == StartupScope::Machine && !context.elevated;
        let delete = ui
            .add_enabled_ui(!state.busy && !blocked, |ui| {
                danger_cta(ui, "Remove startup entry")
            })
            .inner;
        let delete = if blocked {
            delete.on_disabled_hover_text(
                "Restart RBU as administrator to remove machine-wide entries",
            )
        } else if state.busy {
            delete.on_disabled_hover_text("An entry operation is running")
        } else {
            delete.on_hover_text("Review removing this entry without running an app uninstaller.")
        };
        if delete.clicked() {
            state.delete_targets = vec![entry.id.clone()];
        }

        if close {
            state.clear_focus();
        }
        if let Some(enabled) = toggle {
            super::send_startup_toggle(state, context.commands, entry.id.clone(), enabled);
        }
        if open_location {
            actions.push(StartupAction::OpenLocation {
                command: entry.location_command(),
            });
        }
        if let Some(key) = open_key {
            let _ = context.commands.send(GuiCommand::OpenRegeditKey { key });
        }
        if copy {
            actions.push(StartupAction::Copy {
                label: "startup command".to_owned(),
                text: entry.command.clone(),
            });
        }
        if let Some(app_id) = go_to_app {
            actions.push(StartupAction::GoToApp { app_id });
        }
    });
}

fn edit_block_reason(entry: &StartupEntry, elevated: bool) -> Option<&'static str> {
    (entry.scope == StartupScope::Machine && !elevated).then_some(MACHINE_ELEVATION_REASON)
}

/// The owning app as a quiet accent link, or a faint em dash.
fn owner_field(ui: &mut Ui, owner: Option<(&str, &str)>) -> Option<String> {
    let tokens = *theme::tokens(ui);
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.add_sized(
            [92.0, 18.0],
            egui::Label::new(
                RichText::new("Owning app")
                    .size(11.0)
                    .color(tokens.text_faint),
            ),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match owner {
            Some((app_id, name)) => {
                let response = ui.add(
                    egui::Button::new(RichText::new(name).size(12.0).color(tokens.accent_text))
                        .frame(false),
                );
                focus_ring(ui, &response, 4);
                if response
                    .on_hover_text(format!("Go to {name} in Applications"))
                    .clicked()
                {
                    picked = Some(app_id.to_owned());
                }
            }
            None => {
                ui.label(RichText::new("—").size(12.0).color(tokens.text_faint))
                    .on_hover_text("No installed app could be matched");
            }
        });
    });
    let (rule, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rule, 0.0, tokens.divider);
    picked
}

/// The registry key behind a `Run`/`RunOnce` entry.
///
/// Locations are labeled `HKLM64\…`, `HKLM32\…`, or `HKCU64\…` by the startup
/// store; folder and task entries have no key to open.
fn registry_key(entry: &StartupEntry) -> Option<RegistryKey> {
    if !matches!(entry.source, StartupSource::Run | StartupSource::RunOnce) {
        return None;
    }
    let (prefix, path) = entry.location.split_once('\\')?;
    let (hive, view) = match prefix {
        "HKLM64" => (RegistryHive::Hklm, RegistryView::Native64),
        "HKLM32" => (RegistryHive::Hklm, RegistryView::Native32),
        "HKCU64" => (RegistryHive::Hkcu, RegistryView::Native64),
        _ => return None,
    };
    Some(RegistryKey::new(hive, view, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::settings::ThemeSetting;
    use crate::state::view_model::AppListModel;
    use crate::test_support::{
        hairline_rects, is_opaque, rects_with_radius, text_color, text_past, texts, THEMES,
    };
    use crate::theme;
    use crate::worker::icons::{IconCache, IconRequest};
    use egui::Vec2;
    use rbu_core::{
        AppEntry, AppSource, StartupEntry, StartupListing, StartupScope, StartupSource,
    };
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Receiver, Sender};

    const WIDTH: f32 = 340.0;
    const HEIGHT: f32 = 620.0;

    fn user_entry() -> StartupEntry {
        StartupEntry::new(
            "Spotify",
            r#""C:\Users\azizm\AppData\Roaming\Spotify\Spotify.exe" --autostart"#,
            StartupSource::Run,
            StartupScope::User,
            true,
            r"HKCU64\Software\Microsoft\Windows\CurrentVersion\Run",
        )
    }

    fn machine_entry() -> StartupEntry {
        StartupEntry::new(
            "Acme Service",
            r"C:\Program Files\Acme\agent.exe",
            StartupSource::ScheduledTask,
            StartupScope::Machine,
            false,
            r"\Acme\Agent",
        )
    }

    fn model() -> AppListModel {
        let mut spotify = AppEntry::new("Spotify", "app:spotify", AppSource::Registry);
        spotify.install_location = Some(PathBuf::from(r"C:\Users\azizm\AppData\Roaming\Spotify"));
        let mut model = AppListModel::default();
        model.set_apps(vec![spotify]);
        model
    }

    /// Paints the docked card headlessly, exactly as `startup_inspector_panel`
    /// does, and lets a test feed key events for the focus-ring audit.
    struct Panel {
        ctx: egui::Context,
        entry: StartupEntry,
        model: AppListModel,
        state: StartupUiState,
        icons: IconCache,
        requests: Sender<IconRequest>,
        _request_rx: Receiver<IconRequest>,
        commands: Sender<GuiCommand>,
        _sent: Receiver<GuiCommand>,
        actions: Vec<StartupAction>,
        elevated: bool,
    }

    impl Panel {
        fn new(theme_setting: ThemeSetting, entry: StartupEntry, elevated: bool) -> Self {
            let ctx = egui::Context::default();
            theme::install_fonts(&ctx);
            let mut applied_theme = None;
            let mut applied_dark = None;
            theme::apply(&ctx, theme_setting, &mut applied_theme, &mut applied_dark);
            let mut state = StartupUiState::default();
            state.set_listing(StartupListing {
                entries: vec![entry.clone()],
                failures: Vec::new(),
            });
            state.focused = Some(entry.id.clone());
            let mut model = model();
            model.set_startup_links(crate::state::startup::StartupLinkIndex::build(
                std::slice::from_ref(&entry),
                model.install_owners(),
            ));
            let (requests, _request_rx) = mpsc::channel();
            let (commands, _sent) = mpsc::channel();
            Self {
                ctx,
                entry,
                model,
                state,
                icons: IconCache::default(),
                requests,
                _request_rx,
                commands,
                _sent,
                actions: Vec::new(),
                elevated,
            }
        }

        fn run(&mut self, events: Vec<egui::Event>) -> Vec<egui::epaint::ClippedShape> {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(WIDTH, HEIGHT),
                )),
                events,
                ..Default::default()
            };
            let Self {
                ctx,
                entry,
                model,
                state,
                icons,
                requests,
                commands,
                actions,
                elevated,
                ..
            } = self;
            let owner = model.startup_links().owner_for_entry(&entry.id);
            ctx.run_ui(input, |ui| {
                let mut context = StartupContext {
                    elevated: *elevated,
                    model,
                    icons,
                    requests,
                    commands,
                    sidebar_collapsed: false,
                };
                show(ui, entry, owner, state, &mut context, actions);
            })
            .shapes
        }

        /// Two passes: layout, then the audited paint.
        fn paint(&mut self) -> Vec<egui::epaint::ClippedShape> {
            let _ = self.run(Vec::new());
            self.run(Vec::new())
        }
    }

    #[test]
    fn the_startup_inspector_matches_the_design_tokens_in_both_themes() {
        for theme_setting in THEMES {
            let mut panel = Panel::new(theme_setting, user_entry(), false);
            let shapes = panel.paint();
            assert!(
                panel.actions.is_empty(),
                "a static paint requests no action"
            );

            // The same elevated radius-8 card and radius-6 mono wells as the
            // Applications Inspector.
            assert!(
                !rects_with_radius(&shapes, 8).is_empty(),
                "{theme_setting:?}: no radius-8 inspector card"
            );
            assert!(
                rects_with_radius(&shapes, 6).len() >= 2,
                "{theme_setting:?}: expected the Command and Location mono wells"
            );
            for (rect, color) in hairline_rects(&shapes) {
                assert!(
                    is_opaque(color),
                    "{theme_setting:?}: translucent hairline {color:?} at {rect:?}"
                );
            }
            assert!(
                text_past(&shapes, WIDTH).is_empty(),
                "{theme_setting:?}: text escaped the panel"
            );

            let labels: Vec<String> = texts(&shapes).into_iter().map(|(label, _)| label).collect();
            for expected in [
                "Entry",
                "Command",
                "Location / Registry key",
                "Status",
                "Enabled",
                "Run · User",
                "User — this user",
                "Owning app",
                "Spotify",
                "Open folder",
                "Open in Regedit",
                "Copy cmd",
                "Go to app",
                "Disable",
                "Remove startup entry",
            ] {
                assert!(
                    labels.iter().any(|label| label == expected),
                    "{theme_setting:?}: the inspector does not paint {expected:?}: {labels:?}"
                );
            }
        }
    }

    #[test]
    fn the_delete_cta_is_pinned_below_the_divider() {
        let mut panel = Panel::new(ThemeSetting::Light, user_entry(), true);
        let shapes = panel.paint();
        let cta = texts(&shapes)
            .into_iter()
            .find(|(label, _)| label == "Remove startup entry")
            .map(|(_, rect)| rect)
            .expect("the pinned CTA paints");
        assert!(
            cta.top() > HEIGHT * 0.8,
            "Remove startup entry is not pinned to the footer: {cta:?}"
        );
        assert!(
            hairline_rects(&shapes)
                .iter()
                .any(|(rect, _)| rect.bottom() <= cta.top()),
            "the CTA is not separated by a divider"
        );
    }

    #[test]
    fn machine_controls_are_disabled_while_unelevated() {
        let tokens = theme::tokens_for(false);

        let mut unelevated = Panel::new(ThemeSetting::Light, machine_entry(), false);
        let shapes = unelevated.paint();
        let delete =
            text_color(&shapes, "Remove startup entry").expect("Remove startup entry paints");
        assert!(
            delete.a() < 255,
            "the machine-wide CTA must read as disabled, got {delete:?}"
        );
        let enable = text_color(&shapes, "Enable").expect("Enable paints");
        assert!(
            enable.a() < 255,
            "the machine-wide toggle must read as disabled, got {enable:?}"
        );

        let mut elevated = Panel::new(ThemeSetting::Light, machine_entry(), true);
        let shapes = elevated.paint();
        assert_eq!(
            text_color(&shapes, "Remove startup entry"),
            Some(tokens.text),
            "elevation enables the CTA"
        );
        assert_eq!(
            text_color(&shapes, "Enable"),
            Some(tokens.text),
            "elevation enables the toggle"
        );
    }

    #[test]
    fn keyboard_focus_paints_the_shared_ring_in_both_themes() {
        for theme_setting in THEMES {
            let dark = theme_setting == ThemeSetting::Dark;
            let focus = theme::tokens_for(dark).focus;
            let mut panel = Panel::new(theme_setting, user_entry(), true);
            let tab = || {
                vec![egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: Some(egui::Key::Tab),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }]
            };
            let widths = |shapes: &[egui::epaint::ClippedShape]| -> Vec<f32> {
                shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        egui::Shape::Rect(rect) if rect.stroke.color == focus => {
                            Some(rect.stroke.width)
                        }
                        _ => None,
                    })
                    .collect()
            };
            let mut focused = false;
            for _ in 0..12 {
                let shapes = panel.run(tab());
                if widths(&shapes).iter().any(|width| *width >= 1.5) {
                    focused = true;
                    break;
                }
            }
            assert!(
                focused,
                "{theme_setting:?}: Tab focus paints no 1.5px ring in the Inspector"
            );
        }
    }

    #[test]
    fn the_close_button_clears_the_inspector_target() {
        let mut panel = Panel::new(ThemeSetting::Light, user_entry(), true);
        panel.paint();
        // The header's close button is the 26x26 control at the card's top-right.
        let position = egui::pos2(WIDTH - 14.0 - 13.0, 14.0 + 18.0);
        panel.run(vec![egui::Event::PointerMoved(position)]);
        for pressed in [true, false] {
            panel.run(vec![egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        assert!(
            panel.state.focused_entry().is_none(),
            "the × closes the Inspector"
        );
    }
}

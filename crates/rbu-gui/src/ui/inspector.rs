use std::ops::RangeInclusive;
use std::sync::mpsc::Sender;

use egui::{
    pos2, Align, Color32, CornerRadius, FontId, Layout, Margin, Rect, Response, RichText, Sense,
    Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType,
};
use rbu_core::{AppEntry, QuietSupport};

use crate::state::sort::source_label;
use crate::state::view_model::{
    architecture_label, certificate_label, format_date, format_size, installer_label, quiet_label,
    registry_path, AppListModel,
};
use crate::theme;
use crate::ui::table::RowAction;
use crate::ui::{
    app_icon, badge, certificate_tone, danger_ghost_button, focus_ring, ghost_button, quiet_tone,
    row_action_button, row_ghost_button, section_title, Tone,
};
use crate::worker::icons::{IconCache, IconRequest};

pub const MIN_WIDTH: f32 = 300.0;
pub const DEFAULT_WIDTH: f32 = 340.0;
pub const MAX_WIDTH: f32 = 420.0;
const TABLE_FLOOR: f32 = 480.0;
const PAGE_GUTTER: f32 = 24.0;
const CTA_HEIGHT: f32 = 30.0;
const FOOTER_HEIGHT: f32 = CTA_HEIGHT + 25.0;
pub const REVEAL_ANIM_ID: &str = "rbu.inspector.reveal";
pub const REVEAL_DURATION: f32 = 0.16;

/// Slide/reveal progress in 0..=1 for the docked Inspector.
pub fn reveal_progress(ctx: &egui::Context, open: bool) -> f32 {
    let animation_time = ctx.global_style().animation_time.min(REVEAL_DURATION);
    if animation_time <= 0.0 {
        return if open { 1.0 } else { 0.0 };
    }
    ctx.animate_value_with_time(
        egui::Id::new(REVEAL_ANIM_ID),
        if open { 1.0 } else { 0.0 },
        animation_time,
    )
    .clamp(0.0, 1.0)
}

/// Text buffer behind the Inspector's custom quiet-flags editor.
///
/// Owned by the app, not the model: a half-typed flag string is UI state and
/// must never be persisted or queued.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuietEdit {
    pub app_id: String,
    pub text: String,
}

impl QuietEdit {
    /// Points the buffer at `app_id`, seeding it from the saved override.
    pub fn seed(&mut self, app: &AppEntry, model: &AppListModel) {
        if self.app_id == app.id {
            return;
        }
        self.app_id = app.id.clone();
        self.text = model
            .quiet_override_for(&app.id)
            .unwrap_or_default()
            .to_owned();
    }
}

/// The non-app inputs the panel needs, bundled so the signature stays readable:
/// icon painting, the quiet-flags draft, and the removal gate.
pub struct InspectorContext<'a> {
    pub quiet_edit: &'a mut QuietEdit,
    pub icons: &'a mut IconCache,
    pub requests: &'a Sender<IconRequest>,
    pub can_remove: bool,
}

/// Panel range for the current viewport; clamps the cap so the table keeps a
/// usable width on a 960px window.
pub fn width_range(viewport_width: f32) -> RangeInclusive<f32> {
    let max = (viewport_width - TABLE_FLOOR - PAGE_GUTTER).clamp(MIN_WIDTH, MAX_WIDTH);
    MIN_WIDTH..=max
}

pub fn show(
    ui: &mut Ui,
    app: &AppEntry,
    model: &AppListModel,
    context: &mut InspectorContext<'_>,
    actions: &mut Vec<RowAction>,
) {
    let tokens = *theme::tokens(ui);
    let card = egui::Frame::new()
        .fill(tokens.surface)
        .stroke(Stroke::new(1.0, tokens.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(14));
    card.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        // A vertical `ScrollArea` hands its content an unbounded width, so a
        // `horizontal_wrapped` row would never wrap and the last action buttons
        // would be culled past the panel edge. Pin the content width to the card.
        let content_width = ui.available_width();
        let scroll_height = (ui.available_height() - FOOTER_HEIGHT).max(120.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(scroll_height)
            .show(ui, |ui| {
                ui.set_min_width(content_width);
                ui.set_max_width(content_width);
                body(ui, app, model, context, actions);
            });

        // The split primary CTA is pinned below the scroll region, not scrolled
        // with it. Uninstall stays the sole accent-primary action; Quietly is
        // one click away in the attached dropdown and never changes persisted
        // preferences.
        ui.add_space(8.0);
        let width = ui.available_width();
        let (rule, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
        ui.painter().rect_filled(rule, 0.0, tokens.divider);
        ui.add_space(8.0);
        let protected = model.is_protected(&app.id);
        let enabled = !model.show_hidden && !protected;
        let tip = if model.show_hidden {
            "Unhide the app to uninstall it"
        } else {
            "Unprotect the app to uninstall it"
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // The primary CTA and the 26px dropdown share this row. Reserving
            // the dropdown before sizing the CTA keeps the footer inside the
            // card instead of widening the whole right panel past its bounds.
            let cta_width = (ui.available_width() - 28.0).max(0.0);
            let uninstall = ui
                .add_enabled_ui(enabled, |ui| primary_cta(ui, "Uninstall", cta_width))
                .inner;
            if uninstall.on_disabled_hover_text(tip).clicked() {
                actions.push(RowAction::Uninstall(app.id.clone()));
            }
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(26.0, CTA_HEIGHT), Sense::click());
            let hovered = response.hovered();
            let pressed = response.is_pointer_button_down_on();
            let (fill, color) = if !enabled {
                (tokens.sunken, tokens.text_faint)
            } else if pressed {
                (tokens.accent_pressed, Color32::WHITE)
            } else if hovered {
                (tokens.accent_hover, Color32::WHITE)
            } else {
                (tokens.accent, Color32::WHITE)
            };
            ui.painter().rect(
                rect,
                CornerRadius::same(6),
                fill,
                Stroke::NONE,
                StrokeKind::Inside,
            );
            let center = rect.center();
            ui.painter().line_segment(
                [
                    pos2(center.x - 4.0, center.y - 2.0),
                    pos2(center.x, center.y + 2.0),
                ],
                Stroke::new(1.5, color),
            );
            ui.painter().line_segment(
                [
                    pos2(center.x, center.y + 2.0),
                    pos2(center.x + 4.0, center.y - 2.0),
                ],
                Stroke::new(1.5, color),
            );
            focus_ring(ui, &response, 6);
            response.widget_info(|| {
                WidgetInfo::labeled(WidgetType::Button, enabled, "More uninstall options")
            });
            let response = response.on_hover_text(if enabled {
                "More uninstall options"
            } else {
                tip
            });
            if enabled {
                egui::Popup::menu(&response).show(|ui| {
                    ui.set_min_width(176.0);
                    let quietly = ui.add(
                        egui::Button::new(RichText::new("Uninstall Quietly").size(12.5))
                            .min_size(Vec2::new(168.0, 28.0))
                            .corner_radius(6),
                    );
                    if quietly.clicked() {
                        actions.push(RowAction::UninstallQuietly(app.id.clone()));
                        ui.close();
                    }
                    let force_block = crate::state::view_model::force_block_reason(app, protected);
                    let force = ui.add_enabled(
                        force_block.is_none(),
                        egui::Button::new(RichText::new("Force Uninstall").size(12.5))
                            .min_size(Vec2::new(168.0, 28.0))
                            .corner_radius(6),
                    );
                    let force = if let Some(reason) = force_block.as_deref() {
                        force.on_disabled_hover_text(reason)
                    } else {
                        force.on_hover_text(
                            "Skip the vendor uninstaller and remove only detected leftovers",
                        )
                    };
                    if force.clicked() {
                        actions.push(RowAction::ForceUninstall(app.id.clone()));
                        ui.close();
                    }
                });
            }
        });
    });
}

#[derive(Clone, Copy)]
enum ActionIcon {
    Folder,
    Registry,
    Verify,
    Web,
    Protect,
    Hide,
}

/// Compact 26×26 painted icon action used by the pinned Inspector action bar.
/// Disabled buttons keep their tooltip/disabled tooltip and AccessKit label.
fn icon_action_button(
    ui: &mut Ui,
    icon: ActionIcon,
    enabled: bool,
    active: bool,
    label: &str,
    tooltip: &str,
) -> Response {
    let tokens = *theme::tokens(ui);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(26.0), sense);
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    let (fill, stroke) = if !enabled {
        (Color32::TRANSPARENT, Stroke::NONE)
    } else if pressed {
        (tokens.pressed, Stroke::new(1.0, tokens.border_strong))
    } else if hovered || active {
        (tokens.hover, Stroke::new(1.0, tokens.border_strong))
    } else {
        (tokens.surface, Stroke::new(1.0, tokens.border))
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(5),
        fill,
        stroke,
        StrokeKind::Inside,
    );
    let color = if !enabled {
        tokens.text_faint
    } else if active {
        tokens.accent_text
    } else {
        tokens.text_muted
    };
    let c = rect.center();
    let stroke = Stroke::new(1.3, color);
    match icon {
        ActionIcon::Folder => {
            let folder = Rect::from_center_size(c, Vec2::new(14.0, 10.0));
            ui.painter()
                .rect_stroke(folder, CornerRadius::same(2), stroke, StrokeKind::Inside);
            ui.painter().line_segment(
                [
                    pos2(folder.left() + 1.0, folder.top()),
                    pos2(folder.left() + 6.0, folder.top()),
                ],
                stroke,
            );
        }
        ActionIcon::Registry => {
            for (dx, dy) in [(-4.0, -4.0), (1.0, -4.0), (-4.0, 1.0), (1.0, 1.0)] {
                let cell = Rect::from_min_size(pos2(c.x + dx, c.y + dy), Vec2::new(4.0, 4.0));
                ui.painter()
                    .rect_stroke(cell, CornerRadius::same(1), stroke, StrokeKind::Inside);
            }
        }
        ActionIcon::Verify => {
            ui.painter().circle_stroke(c, 6.0, stroke);
            ui.painter()
                .line_segment([pos2(c.x - 2.8, c.y), pos2(c.x - 0.6, c.y + 2.4)], stroke);
            ui.painter().line_segment(
                [pos2(c.x - 0.6, c.y + 2.4), pos2(c.x + 3.4, c.y - 2.4)],
                stroke,
            );
        }
        ActionIcon::Web => {
            ui.painter().circle_stroke(c, 6.0, stroke);
            ui.painter()
                .line_segment([pos2(c.x - 6.0, c.y), pos2(c.x + 6.0, c.y)], stroke);
            ui.painter()
                .line_segment([pos2(c.x, c.y - 6.0), pos2(c.x - 3.0, c.y)], stroke);
            ui.painter()
                .line_segment([pos2(c.x - 3.0, c.y), pos2(c.x, c.y + 6.0)], stroke);
            ui.painter()
                .line_segment([pos2(c.x, c.y + 6.0), pos2(c.x + 3.0, c.y)], stroke);
            ui.painter()
                .line_segment([pos2(c.x + 3.0, c.y), pos2(c.x, c.y - 6.0)], stroke);
        }
        ActionIcon::Protect => {
            let points = vec![
                pos2(c.x - 5.5, c.y - 5.0),
                pos2(c.x + 5.5, c.y - 5.0),
                pos2(c.x + 5.5, c.y + 1.0),
                pos2(c.x, c.y + 6.0),
                pos2(c.x - 5.5, c.y + 1.0),
                pos2(c.x - 5.5, c.y - 5.0),
            ];
            ui.painter().add(egui::Shape::line(points, stroke));
            ui.painter()
                .line_segment([pos2(c.x - 2.2, c.y), pos2(c.x - 0.4, c.y + 1.8)], stroke);
            ui.painter().line_segment(
                [pos2(c.x - 0.4, c.y + 1.8), pos2(c.x + 2.8, c.y - 1.6)],
                stroke,
            );
        }
        ActionIcon::Hide => {
            ui.painter().circle_stroke(c, 4.6, stroke);
            ui.painter().line_segment(
                [pos2(c.x - 6.0, c.y + 6.0), pos2(c.x + 6.0, c.y - 6.0)],
                stroke,
            );
        }
    }
    focus_ring(ui, &response, 5);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    if enabled {
        response.on_hover_text(tooltip)
    } else {
        response.on_disabled_hover_text(tooltip)
    }
}

fn body(
    ui: &mut Ui,
    app: &AppEntry,
    model: &AppListModel,
    context: &mut InspectorContext<'_>,
    actions: &mut Vec<RowAction>,
) {
    let tokens = *theme::tokens(ui);
    let command = app.uninstaller_command();
    let verifying = model.is_verifying(&app.id);
    let has_uninstaller = model.has_uninstaller(&app.id);
    ui.horizontal(|ui| {
        app_icon(ui, app, 36.0, context.icons, context.requests);
        ui.add_space(2.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if close_button(ui) {
                actions.push(RowAction::ClearFocus);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.set_max_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            theme::semibold(&app.display_name, 14.0).color(tokens.text),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&app.display_name);
                    ui.add(
                        egui::Label::new(
                            RichText::new(app.publisher.as_deref().unwrap_or("Unknown publisher"))
                                .size(11.5)
                                .color(tokens.text_muted),
                        )
                        .truncate(),
                    )
                    .on_hover_text(app.publisher.as_deref().unwrap_or("Unknown publisher"));
                });
            });
        });
    });
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
        let open = app.install_location.is_some();
        if icon_action_button(
            ui,
            ActionIcon::Folder,
            open,
            false,
            "Open folder",
            if open {
                "Open install folder"
            } else {
                "No registered install location"
            },
        )
        .clicked()
        {
            actions.push(RowAction::OpenInstallDir(app.id.clone()));
        }
        let regedit = app.registry_key.is_some();
        if icon_action_button(
            ui,
            ActionIcon::Registry,
            regedit,
            false,
            "Regedit",
            if regedit {
                "Open the uninstall registry key"
            } else {
                "No registry key recorded for this app"
            },
        )
        .clicked()
        {
            actions.push(RowAction::OpenRegedit(app.id.clone()));
        }
        let can_verify = has_uninstaller && !verifying;
        let verify_tip = if verifying {
            "Checking the uninstaller signature…"
        } else if has_uninstaller {
            "Check the Authenticode signature of the uninstaller"
        } else {
            "No local uninstaller executable was found"
        };
        if icon_action_button(
            ui,
            ActionIcon::Verify,
            can_verify,
            verifying,
            "Verify signature",
            verify_tip,
        )
        .clicked()
        {
            actions.push(RowAction::VerifySignature(app.id.clone()));
        }
        if icon_action_button(
            ui,
            ActionIcon::Web,
            true,
            false,
            "Search web",
            "Search the web for this app",
        )
        .clicked()
        {
            actions.push(RowAction::SearchWeb(app.id.clone()));
        }
        let protected = model.is_protected(&app.id);
        let protect_label = if protected {
            "Unprotect app"
        } else {
            "Protect app"
        };
        let protect_tip = if protected {
            "Include this app in bulk uninstalls again"
        } else {
            "Exclude this app from bulk uninstalls and queues"
        };
        if icon_action_button(
            ui,
            ActionIcon::Protect,
            true,
            protected,
            protect_label,
            protect_tip,
        )
        .clicked()
        {
            actions.push(RowAction::ToggleProtect(app.id.clone()));
        }
        let hide_label = if model.show_hidden {
            "Unhide app"
        } else {
            "Hide app"
        };
        let hide_tip = if model.show_hidden {
            "Return this app to the Applications list"
        } else {
            "Keep this app out of the Applications list"
        };
        if icon_action_button(
            ui,
            ActionIcon::Hide,
            true,
            model.show_hidden,
            hide_label,
            hide_tip,
        )
        .clicked()
        {
            actions.push(if model.show_hidden {
                RowAction::UnhideApps(vec![app.id.clone()])
            } else {
                RowAction::HideApps(vec![app.id.clone()])
            });
        }
    });
    ui.add_space(10.0);
    ui.horizontal_wrapped(|ui| {
        badge(
            ui,
            certificate_label(app.certificate_status),
            certificate_tone(app.certificate_status),
            "Authenticode status of the uninstaller",
        );
        badge(
            ui,
            quiet_label(app.quiet_support),
            quiet_tone(app.quiet_support),
            "Whether a silent uninstall command is known",
        );
        if let Some(quirk) = rbu_core::resolve_quirk(app) {
            badge(
                ui,
                &format!("Quirk: {}", quirk.label),
                Tone::Neutral,
                quirk
                    .user_note
                    .unwrap_or("Matched installer behavior profile"),
            );
        }
        if app.is_orphaned {
            badge(
                ui,
                "Orphaned",
                Tone::Orphan,
                "No registered install location",
            );
        }
        if app.is_system_component {
            badge(ui, "System", Tone::Neutral, "Flagged as a system component");
        }
        if model.is_protected(&app.id) {
            badge(
                ui,
                "Protected",
                Tone::Accent,
                "Excluded from bulk uninstalls and uninstall queues",
            );
        }
    });

    if let Some(usage) = app.disk_usage {
        storage_section(ui, usage, app.estimated_size_bytes);
    }
    section(ui, "Package");
    field(ui, "Version", app.version.as_deref().unwrap_or("—"), true);
    if app.disk_usage.is_none() {
        field(
            ui,
            "Size estimate",
            &format_size(app.estimated_size_bytes),
            true,
        );
    }
    field(ui, "Installed", &format_date(app.install_date), true);
    if app.install_date_estimated {
        ui.weak("Installation date estimated from Windows metadata.");
    }
    field(ui, "Source", source_label(app.source), false);
    field(ui, "Installer", installer_label(app.installer_type), false);
    field(
        ui,
        "Architecture",
        architecture_label(app.architecture),
        false,
    );

    if let Some(links) = model.startup_links().app_links(&app.id) {
        section(ui, "Startup entries");
        for entry in &links.entries {
            if startup_entry_link(ui, entry) {
                actions.push(RowAction::OpenStartupEntry(entry.entry_id.clone()));
            }
        }
    }

    section(ui, "Location");
    let location = app
        .install_location
        .as_ref()
        .map(|path| path.display().to_string());
    mono_block(ui, location.as_deref().unwrap_or("Not recorded"), false);

    section(ui, "Uninstall");
    ui.label(
        RichText::new(if app.quiet_uninstall_string.is_some() {
            "Silent command"
        } else {
            "Command"
        })
        .size(11.0)
        .color(tokens.text_faint),
    );
    mono_block(
        ui,
        command.unwrap_or("No uninstall command recorded"),
        false,
    );
    let registry = registry_path(app);
    ui.add_space(6.0);
    ui.label(
        RichText::new("Registry key")
            .size(11.0)
            .color(tokens.text_faint),
    );
    mono_block(ui, registry.as_deref().unwrap_or("Not recorded"), false);

    ui.add_space(8.0);
    if verifying {
        // Inline indicator while WinVerifyTrust runs on the worker thread.
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                RichText::new("Checking the uninstaller signature…")
                    .size(11.5)
                    .color(tokens.text_muted),
            );
        });
        ui.add_space(4.0);
    }
    ui.horizontal_wrapped(|ui| {
        // The row must wrap at MIN_WIDTH, so it uses in-place visuals plus plain
        // buttons: a scoped helper would claim the rest of the row and never wrap.
        super::secondary_visuals(ui);
        let has_command = command.is_some();
        let copy = row_button(
            ui,
            has_command,
            row_action_button(ui, "Copy cmd", has_command),
        )
        .on_hover_text("Copy uninstall command");
        if copy.clicked() {
            if let Some(command) = command {
                actions.push(RowAction::Copy {
                    label: "uninstall command".to_owned(),
                    text: command.to_owned(),
                });
            }
        }
        let digest = row_button(
            ui,
            has_uninstaller,
            row_action_button(ui, "SHA-256", has_uninstaller),
        )
        .on_hover_text("Copy the SHA-256 of the uninstaller executable")
        .on_disabled_hover_text("No local uninstaller executable was found");
        if digest.clicked() {
            actions.push(RowAction::CopyUninstallerDigest(app.id.clone()));
        }
    });

    if has_uninstaller {
        section(ui, "Custom quiet flags");
        quiet_flags_editor(ui, app, model, context.quiet_edit, actions);
    }

    if model.is_dead_registry(&app.id) {
        ui.add_space(6.0);
        let remove = ui
            .add_enabled_ui(context.can_remove, |ui| {
                danger_ghost_button(ui, "Remove dead entry…")
            })
            .inner;
        if remove
            .on_hover_text("Delete the orphaned uninstall registry key")
            .clicked()
        {
            actions.push(RowAction::RemoveDeadRegistry(app.id.clone()));
        }
    }

    section(ui, "Note & tags");
    match model.note_for(app) {
        Some(note) => {
            ui.label(RichText::new(note).size(12.0).color(tokens.text));
        }
        None => {
            ui.label(RichText::new("No note").size(12.0).color(tokens.text_faint));
        }
    }
    if ghost_button(
        ui,
        if model.note_for(app).is_some() {
            "Edit tags & note"
        } else {
            "Add tags & note"
        },
    )
    .clicked()
    {
        actions.push(RowAction::EditNote(app.id.clone()));
    }
}

/// Edits the per-app silent flags and previews the command they produce.
///
/// The field is only offered when the scan resolved an executable, because the
/// override is appended to that executable's argument list; it never replaces
/// the program. Validation lives in `rbu_core` so the queue applies exactly
/// what the preview shows.
fn quiet_flags_editor(
    ui: &mut Ui,
    app: &AppEntry,
    model: &AppListModel,
    quiet_edit: &mut QuietEdit,
    actions: &mut Vec<RowAction>,
) {
    let tokens = *theme::tokens(ui);
    let Some(program) = model.uninstaller_paths.get(&app.id) else {
        ui.label(
            RichText::new("No local uninstaller executable was found")
                .size(11.0)
                .color(tokens.text_faint),
        );
        return;
    };
    let hint = match app.quiet_support {
        QuietSupport::Unknown | QuietSupport::Uncertain => "/S or /VERYSILENT",
        _ => "Extra silent flags",
    };
    ui.add_sized(
        [ui.available_width(), 26.0],
        egui::TextEdit::singleline(&mut quiet_edit.text).hint_text(hint),
    )
    .on_hover_text("Appended to the resolved uninstaller; never passed through a shell");
    let parsed = rbu_core::quiet_override_tokens(&quiet_edit.text);
    match &parsed {
        Ok(overrides) => {
            let base = rbu_core::quiet_command_base(app, &rbu_core::RealFileSystem, overrides);
            let preview = rbu_core::preview_with_override(
                program,
                base.or_else(|| app.uninstaller_command()),
                overrides,
            );
            mono_block(ui, &preview, false);
        }
        Err(error) => {
            ui.label(
                RichText::new(error.as_str())
                    .size(11.0)
                    .color(tokens.danger),
            );
        }
    }
    ui.horizontal_wrapped(|ui| {
        super::ghost_visuals(ui);
        let can_apply = parsed.is_ok();
        if row_button(
            ui,
            can_apply,
            row_ghost_button(ui, "Apply flags", can_apply),
        )
        .on_hover_text("Save these flags for future uninstall runs")
        .on_disabled_hover_text("Fix the flags before saving")
        .clicked()
        {
            actions.push(RowAction::ApplyQuietOverride {
                app_id: app.id.clone(),
                text: quiet_edit.text.clone(),
            });
        }
        let active = model.quiet_override_for(&app.id).is_some();
        if row_button(ui, active, row_ghost_button(ui, "Clear", active))
            .on_hover_text("Remove the saved silent flags")
            .clicked()
        {
            actions.push(RowAction::ClearQuietOverride(app.id.clone()));
        }
    });
}

/// Compact 26x26 painted × ghost icon button for Close.
pub(crate) fn close_button(ui: &mut Ui) -> bool {
    let tokens = *theme::tokens(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    let hovered = response.hovered();
    if hovered || response.is_pointer_button_down_on() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(6),
            if response.is_pointer_button_down_on() {
                tokens.overlay_pressed
            } else {
                tokens.overlay_hover
            },
        );
    }
    let color = if hovered {
        tokens.text
    } else {
        tokens.text_muted
    };
    let center = rect.center();
    let stroke = Stroke::new(1.4, color);
    ui.painter().line_segment(
        [
            pos2(center.x - 4.0, center.y - 4.0),
            pos2(center.x + 4.0, center.y + 4.0),
        ],
        stroke,
    );
    ui.painter().line_segment(
        [
            pos2(center.x + 4.0, center.y - 4.0),
            pos2(center.x - 4.0, center.y + 4.0),
        ],
        stroke,
    );
    if response.has_focus() {
        super::focus_ring(ui, &response, 6);
    }
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close details"));
    response.on_hover_text("Close details").clicked()
}

/// Full-width 30px primary CTA used for the inspector footer.
fn primary_cta(ui: &mut Ui, text: &str, width: f32) -> Response {
    cta(ui, text, false, width)
}

/// Full-width 30px danger CTA used by the Startup Inspector footer.
pub(crate) fn danger_cta(ui: &mut Ui, text: &str) -> Response {
    let width = ui.available_width();
    cta(ui, text, true, width)
}

fn cta(ui: &mut Ui, text: &str, danger: bool, width: f32) -> Response {
    let tokens = *theme::tokens(ui);
    let enabled = ui.is_enabled();
    // The danger CTA keeps the readable 28/36/44 alpha range the danger buttons
    // use, so its label stays above 4.5:1 over the tinted fill.
    let (idle, hovered, pressed, color) = if danger {
        (
            super::tint(tokens.danger, 28),
            super::tint(tokens.danger, 36),
            super::tint(tokens.danger, 44),
            if enabled {
                tokens.text
            } else {
                tokens.text_faint
            },
        )
    } else {
        (
            tokens.accent,
            tokens.accent_hover,
            tokens.accent_pressed,
            if enabled {
                Color32::WHITE
            } else {
                tokens.text_faint
            },
        )
    };
    let response = ui
        .scope(|ui| {
            let widgets = &mut ui.style_mut().visuals.widgets;
            for state in [
                &mut widgets.noninteractive,
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
            ] {
                state.bg_stroke = Stroke::NONE;
                state.corner_radius = CornerRadius::same(6);
            }
            widgets.noninteractive.weak_bg_fill = tokens.sunken;
            widgets.inactive.weak_bg_fill = if enabled { idle } else { tokens.sunken };
            widgets.hovered.weak_bg_fill = if enabled { hovered } else { tokens.sunken };
            widgets.active.weak_bg_fill = if enabled { pressed } else { tokens.sunken };
            ui.add_sized(
                [width, CTA_HEIGHT],
                egui::Button::new(RichText::new(text).size(13.0).color(color))
                    .frame(true)
                    .corner_radius(CornerRadius::same(6)),
            )
        })
        .inner;
    super::focus_ring(ui, &response, 6);
    response
}

/// Adds a wrapping-row button and paints its focus ring.
pub(crate) fn row_button(ui: &mut Ui, enabled: bool, button: egui::Button<'static>) -> Response {
    let response = ui.add_enabled(enabled, button);
    super::focus_ring(ui, &response, 6);
    response
}

fn storage_section(ui: &mut Ui, usage: rbu_core::model::DiskUsage, estimate: Option<u64>) {
    let tokens = *theme::tokens(ui);
    section(ui, "Disk usage");
    ui.horizontal(|ui| {
        ui.label(RichText::new("Private space").strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format_size(Some(usage.private())))
                    .strong()
                    .color(tokens.accent_text),
            );
        });
    });
    if usage.partial {
        ui.label(
            RichText::new(
                "Partial measurement. Some files were unavailable or the scan limit was reached.",
            )
            .size(11.5)
            .color(tokens.warning),
        );
    }
    for (label, bytes) in [
        ("Program / other", usage.program),
        ("Likely cache", usage.cache),
        ("Likely app data", usage.data),
    ] {
        if bytes == 0 && label == "Likely app data" {
            field(ui, label, "None identified", false);
        } else {
            field(ui, label, &format_size(Some(bytes)), true);
        }
    }
    ui.separator();
    field(ui, "Shared", &format_size(Some(usage.shared)), true);
    field(
        ui,
        "Total on disk",
        &format_size(Some(usage.private().saturating_add(usage.shared))),
        true,
    );
    field(ui, "File sizes", &format_size(Some(usage.logical)), true);
    if let Some(bytes) = estimate {
        field(ui, "Reported size", &format_size(Some(bytes)), true);
    }
    ui.label(
        RichText::new(format!(
            "{} unique files. Private space excludes known shared files. Cache and data labels use folder names. Uninstalling may leave files behind.",
            usage.files
        ))
        .size(11.5)
        .color(tokens.text_muted),
    );
    ui.add_space(6.0);
}

pub(crate) fn section(ui: &mut Ui, title: &str) {
    ui.add_space(14.0);
    section_title(ui, title);
    ui.add_space(6.0);
}

pub(crate) fn field(ui: &mut Ui, label: &str, value: &str, mono: bool) {
    let tokens = *theme::tokens(ui);
    ui.horizontal(|ui| {
        ui.add_sized(
            [92.0, 18.0],
            egui::Label::new(RichText::new(label).size(11.0).color(tokens.text_faint)),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let width = ui.available_width();
            let text = if mono {
                // DESIGN.md: mono is 11.5 everywhere except inside a mono block.
                RichText::new(value)
                    .font(FontId::monospace(11.5))
                    .color(tokens.text)
            } else {
                RichText::new(value).size(12.0).color(tokens.text)
            };
            ui.add_sized(
                [width, 18.0],
                egui::Label::new(text).truncate().halign(Align::Max),
            )
            .on_hover_text(value);
        });
    });
    let (rule, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rule, 0.0, tokens.divider);
}

/// One linked Startup row in the Applications Inspector: compact status dot,
/// clickable name, and preformatted `Source · Scope`.
fn startup_entry_link(ui: &mut Ui, entry: &crate::state::startup::StartupLinkSummary) -> bool {
    let tokens = *theme::tokens(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
    if ui
        .ctx()
        .pointer_hover_pos()
        .is_some_and(|pointer| rect.contains(pointer))
    {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), tokens.overlay_hover);
    }
    let inner = rect.shrink2(Vec2::new(6.0, 0.0));
    let mut row_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    row_ui.spacing_mut().item_spacing.x = 6.0;
    let (dot, _) = row_ui.allocate_exact_size(Vec2::new(8.0, 18.0), Sense::hover());
    row_ui.painter().circle_filled(
        dot.center(),
        3.0,
        if entry.enabled {
            tokens.rail_success
        } else {
            tokens.text_faint
        },
    );
    let meta_width = (inner.width() * 0.42).clamp(48.0, 88.0);
    let name_width = (inner.width() - 8.0 - 6.0 - meta_width - 6.0).max(24.0);
    row_ui.allocate_ui_with_layout(
        Vec2::new(name_width, 20.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_width(name_width);
            ui.add(
                egui::Label::new(theme::semibold(&entry.name, 12.0).color(tokens.accent_text))
                    .truncate(),
            );
        },
    );
    row_ui.allocate_ui_with_layout(
        Vec2::new(meta_width, 20.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.set_min_width(meta_width);
            ui.add(
                egui::Label::new(
                    RichText::new(&entry.meta)
                        .size(10.5)
                        .color(tokens.text_muted),
                )
                .truncate(),
            );
        },
    );
    // Registered after the child labels so it stays the top click target.
    let response = ui.interact(
        rect,
        ui.id()
            .with(("startup-entry-link", entry.entry_id.as_str())),
        Sense::click(),
    );
    focus_ring(ui, &response, 4);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &entry.name));
    response.on_hover_text(&entry.tooltip).clicked()
}

/// `tokens.well` mono block. `selectable` lets the user copy the value; the
/// Applications card keeps its rows non-selectable, while the Startup card's
/// command and registry key are meant to be copied.
pub(crate) fn mono_block(ui: &mut Ui, text: &str, selectable: bool) {
    let tokens = *theme::tokens(ui);
    egui::Frame::new()
        .fill(tokens.well)
        .stroke(Stroke::new(1.0, tokens.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_min_width(width);
            ui.set_max_width(width);
            ui.add_sized(
                [width, 18.0],
                egui::Label::new(
                    RichText::new(text)
                        .font(FontId::monospace(10.5))
                        .color(tokens.text_muted),
                )
                .truncate()
                .selectable(selectable),
            )
            .on_hover_text(text);
        });
}

#[cfg(test)]
mod tests {
    use super::{width_range, DEFAULT_WIDTH, MAX_WIDTH, MIN_WIDTH};
    use crate::state::settings::ThemeSetting;
    use crate::state::view_model::AppListModel;
    use crate::test_support::{
        hairline_rects, is_opaque, paint, rects_with_radius, text_color, text_past, text_runs,
        texts, THEMES,
    };
    use crate::theme;
    use crate::ui::table::RowAction;
    use crate::worker::icons::{IconCache, IconRequest};
    use rbu_core::{AppEntry, AppSource, CertificateStatus, QuietSupport};
    use std::path::PathBuf;
    use std::sync::mpsc;

    fn sample_app() -> AppEntry {
        let mut app = AppEntry::new("alpha", "Alpha Suite", AppSource::Registry);
        app.publisher = Some("Alpha Corp".into());
        app.version = Some("1.2.3".into());
        app.install_location = Some(PathBuf::from(r"C:\Program Files\Alpha"));
        app.uninstall_string = Some(r#""C:\Program Files\Alpha\unins000.exe" /S"#.into());
        app.certificate_status = CertificateStatus::Unchecked;
        app.quiet_support = QuietSupport::Supported;
        app.estimated_size_bytes = Some(12_000_000);
        app
    }

    fn show_inspector(
        ui: &mut egui::Ui,
        app: &AppEntry,
        model: &AppListModel,
        edit: &mut super::QuietEdit,
        icons: &mut IconCache,
        requests: &mpsc::Sender<IconRequest>,
        actions: &mut Vec<RowAction>,
    ) {
        let mut context = super::InspectorContext {
            quiet_edit: edit,
            icons,
            requests,
            can_remove: true,
        };
        super::show(ui, app, model, &mut context, actions);
    }

    #[test]
    fn inspector_content_stays_inside_the_right_panel() {
        let app = sample_app();
        let mut model = AppListModel::default();
        model.set_apps(vec![app.clone()]);
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();

        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let frame = egui::Frame::new()
                .fill(tokens.canvas)
                .inner_margin(egui::Margin {
                    left: 0,
                    right: 12,
                    top: 8,
                    bottom: 8,
                });
            let mut panel_rect = None;
            let shapes = paint(1280.0, 720.0, theme_setting, |ui| {
                let response = egui::Panel::right("inspector-panel")
                    .resizable(false)
                    .min_size(0.0)
                    .exact_size(DEFAULT_WIDTH)
                    .frame(frame)
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        show_inspector(
                            ui,
                            &app,
                            &model,
                            &mut super::QuietEdit::default(),
                            &mut icons,
                            &requests,
                            &mut Vec::new(),
                        );
                    });
                panel_rect = Some(response.response.rect);
            });
            let panel = panel_rect.expect("right panel painted");
            assert!(
                (panel.left() - (1280.0 - DEFAULT_WIDTH)).abs() <= 0.6
                    && (panel.right() - 1280.0).abs() <= 0.6,
                "{theme_setting:?}: inspector panel escaped its dock: {panel:?}"
            );

            let mut labels = Vec::new();
            for clipped in &shapes {
                match &clipped.shape {
                    egui::Shape::Text(text) => {
                        labels.push(text.galley.text().to_owned());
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
                            rect.left() >= panel.left() - 0.5
                                && rect.right() <= panel.right() + 0.5,
                            "{theme_setting:?}: inspector text {:?} at {rect:?} crosses panel {panel:?}",
                            text.galley.text()
                        );
                        assert!(
                            rect.left() >= clipped.clip_rect.left() - 0.5
                                && rect.right() <= clipped.clip_rect.right() + 0.5,
                            "{theme_setting:?}: inspector text {:?} is clipped at {rect:?} / {:?}",
                            text.galley.text(),
                            clipped.clip_rect
                        );
                    }
                    _ => {
                        let bounds = clipped.shape.visual_bounding_rect();
                        if bounds.is_finite() && !bounds.is_negative() {
                            assert!(
                                bounds.left() >= panel.left() - 0.6
                                    && bounds.right() <= panel.right() + 0.6,
                                "{theme_setting:?}: inspector chrome at {bounds:?} crosses panel {panel:?}"
                            );
                        }
                    }
                }
            }
            for required in ["Alpha Suite", "Package", "Location", "Uninstall"] {
                assert!(
                    labels.iter().any(|label| label == required),
                    "{theme_setting:?}: missing inspector label {required:?}"
                );
            }
        }
    }

    /// Paints the real inspector card and audits it against DESIGN.md: an
    /// elevated `surface` card, `well` mono blocks, opaque `divider` hairlines, and
    /// no text painted past the panel.
    #[test]
    fn inspector_card_matches_the_design_tokens_in_both_themes() {
        let app = sample_app();
        let mut model = AppListModel::default();
        model.set_apps(vec![app.clone()]);
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();

        for theme_setting in THEMES {
            let mut actions: Vec<RowAction> = Vec::new();
            let shapes = paint(DEFAULT_WIDTH, 1400.0, theme_setting, |ui| {
                show_inspector(
                    ui,
                    &app,
                    &model,
                    &mut super::QuietEdit::default(),
                    &mut icons,
                    &requests,
                    &mut actions,
                );
            });

            // Card: radius 8. Wells (Location, Uninstall command, Registry key):
            // radius 6.
            assert!(
                !rects_with_radius(&shapes, 8).is_empty(),
                "{theme_setting:?}: the inspector lost its radius-8 card"
            );
            assert!(
                rects_with_radius(&shapes, 6).len() >= 2,
                "{theme_setting:?}: expected the radius-6 mono wells"
            );

            // Every structural hairline is an opaque token, never a translucent
            // wash.
            let hairlines = hairline_rects(&shapes);
            assert!(
                !hairlines.is_empty(),
                "{theme_setting:?}: the inspector paints no divider hairlines"
            );
            for (rect, color) in hairlines {
                assert!(
                    is_opaque(color),
                    "{theme_setting:?}: translucent hairline {color:?} at {rect:?}"
                );
            }

            // Nothing paints past the panel.
            assert!(
                text_past(&shapes, DEFAULT_WIDTH).is_empty(),
                "{theme_setting:?}: text escaped the panel"
            );

            // The pinned CTA and the new row actions are all painted.
            for label in ["Uninstall", "Copy cmd", "SHA-256"] {
                assert!(
                    texts(&shapes).iter().any(|(text, _)| text == label),
                    "{theme_setting:?}: {label} is missing"
                );
            }
            // The pinned icon action bar paints compact 26x26 radius-5 buttons.
            assert!(
                rects_with_radius(&shapes, 5).len() >= 6,
                "{theme_setting:?}: the icon action bar is missing"
            );
            assert!(actions.is_empty(), "a static paint requests no action");
        }
    }

    /// `Verify signature` and `SHA-256` are disabled until a local uninstaller
    /// resolves, so the buttons are painted faint rather than accent.
    #[test]
    fn uninstaller_actions_are_disabled_without_a_resolved_path() {
        let app = sample_app();
        let mut model = AppListModel::default();
        model.set_apps(vec![app.clone()]);
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let tokens = theme::tokens_for(false);

        let shapes = paint(DEFAULT_WIDTH, 1400.0, ThemeSetting::Light, |ui| {
            show_inspector(
                ui,
                &app,
                &model,
                &mut super::QuietEdit::default(),
                &mut icons,
                &requests,
                &mut Vec::new(),
            );
        });
        let disabled = text_color(&shapes, "SHA-256").expect("the digest action is painted");
        assert!(
            disabled.a() < 255,
            "the digest action must read as disabled, got {disabled:?}"
        );

        let mut paths = std::collections::BTreeMap::new();
        paths.insert("alpha".to_string(), PathBuf::from(r"C:\Alpha\unins000.exe"));
        model.set_uninstaller_paths(paths);
        let shapes = paint(DEFAULT_WIDTH, 1400.0, ThemeSetting::Light, |ui| {
            show_inspector(
                ui,
                &app,
                &model,
                &mut super::QuietEdit::default(),
                &mut icons,
                &requests,
                &mut Vec::new(),
            );
        });
        assert_eq!(
            text_color(&shapes, "SHA-256"),
            Some(tokens.text),
            "a resolved uninstaller enables the digest action"
        );
    }

    fn model_with_uninstaller(app: &AppEntry) -> AppListModel {
        let mut model = AppListModel::default();
        model.set_apps(vec![app.clone()]);
        let mut paths = std::collections::BTreeMap::new();
        paths.insert(
            app.id.clone(),
            PathBuf::from(r"C:\Program Files\Alpha\unins000.exe"),
        );
        model.set_uninstaller_paths(paths);
        model
    }

    /// A protected app names the state, offers the unprotect action and blocks
    /// the uninstall CTA in both themes.
    #[test]
    fn protected_app_paints_its_badge_and_blocks_the_cta_in_both_themes() {
        let app = sample_app();
        let mut model = model_with_uninstaller(&app);
        model.set_protected(std::collections::BTreeSet::from(["alpha".to_owned()]));
        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let mut icons = IconCache::default();
            let (requests, _service) = mpsc::channel::<IconRequest>();
            let shapes = paint(DEFAULT_WIDTH, 1400.0, theme_setting, |ui| {
                show_inspector(
                    ui,
                    &app,
                    &model,
                    &mut super::QuietEdit::default(),
                    &mut icons,
                    &requests,
                    &mut Vec::new(),
                );
            });
            let painted = texts(&shapes);
            assert!(
                painted.iter().any(|(text, _)| text == "Protected"),
                "{theme_setting:?}: the protected badge is missing"
            );
            assert!(
                text_runs(&shapes, "Uninstall")
                    .iter()
                    .any(|run| run.color == tokens.text_faint),
                "{theme_setting:?}: the CTA must read as disabled for a protected app"
            );
            assert!(text_past(&shapes, DEFAULT_WIDTH).is_empty());
        }
    }

    /// The flags field previews the exact command the queue will run.
    #[test]
    fn quiet_override_editor_previews_the_resulting_command() {
        let app = sample_app();
        let model = model_with_uninstaller(&app);
        let mut edit = super::QuietEdit {
            app_id: "alpha".into(),
            text: "/VERYSILENT /NORESTART".into(),
        };
        for theme_setting in THEMES {
            let mut icons = IconCache::default();
            let (requests, _service) = mpsc::channel::<IconRequest>();
            let shapes = paint(DEFAULT_WIDTH, 1400.0, theme_setting, |ui| {
                show_inspector(
                    ui,
                    &app,
                    &model,
                    &mut edit,
                    &mut icons,
                    &requests,
                    &mut Vec::new(),
                );
            });
            let preview = texts(&shapes)
                .into_iter()
                .map(|(text, _)| text)
                .find(|text| text.contains("unins000.exe") && text.contains("/VERYSILENT"))
                .unwrap_or_else(|| panic!("{theme_setting:?}: the command preview is missing"));
            assert!(
                preview.starts_with(r#""C:\Program Files\Alpha\unins000.exe""#),
                "{theme_setting:?}: preview starts with the resolved executable: {preview}"
            );
            assert!(
                preview.contains("/S /VERYSILENT /NORESTART"),
                "{theme_setting:?}: the recorded flags precede the override: {preview}"
            );
            assert!(text_past(&shapes, DEFAULT_WIDTH).is_empty());
        }
    }

    #[test]
    fn an_invalid_quiet_override_paints_its_error() {
        let app = sample_app();
        let model = model_with_uninstaller(&app);
        let mut edit = super::QuietEdit {
            app_id: "alpha".into(),
            text: "/S\ncalc".into(),
        };
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let shapes = paint(DEFAULT_WIDTH, 1400.0, ThemeSetting::Light, |ui| {
            show_inspector(
                ui,
                &app,
                &model,
                &mut edit,
                &mut icons,
                &requests,
                &mut Vec::new(),
            );
        });
        assert!(
            texts(&shapes)
                .iter()
                .any(|(text, _)| text.contains("control characters")),
            "the validation error must be visible next to the field"
        );
    }

    #[test]
    fn quirk_badge_is_painted_only_for_matched_entries() {
        let matched = sample_app();
        let model = model_with_uninstaller(&matched);
        let mut icons = IconCache::default();
        let (requests, _service) = mpsc::channel::<IconRequest>();
        let shapes = paint(DEFAULT_WIDTH, 1400.0, ThemeSetting::Light, |ui| {
            show_inspector(
                ui,
                &matched,
                &model,
                &mut super::QuietEdit::default(),
                &mut icons,
                &requests,
                &mut Vec::new(),
            );
        });
        assert!(
            texts(&shapes)
                .iter()
                .any(|(text, _)| text == "Quirk: Inno Setup"),
            "matched installer must paint its quirk badge"
        );

        let mut plain = AppEntry::new("plain", "Plain", AppSource::Registry);
        plain.certificate_status = CertificateStatus::Valid;
        let mut plain_model = AppListModel::default();
        plain_model.set_apps(vec![plain.clone()]);
        let mut icons = IconCache::default();
        let shapes = paint(DEFAULT_WIDTH, 1400.0, ThemeSetting::Light, |ui| {
            show_inspector(
                ui,
                &plain,
                &plain_model,
                &mut super::QuietEdit::default(),
                &mut icons,
                &requests,
                &mut Vec::new(),
            );
        });
        assert!(
            !texts(&shapes)
                .iter()
                .any(|(text, _)| text.starts_with("Quirk:")),
            "plain entries must not paint a quirk badge"
        );
    }

    #[test]
    fn quirk_badge_hover_shows_the_matched_note() {
        let app = sample_app();
        let model = model_with_uninstaller(&app);
        let mut harness = HoverHarness::new(model);
        let settled = harness.run(Vec::new());
        let badge_rect = texts(&settled)
            .into_iter()
            .find(|(text, _)| text == "Quirk: Inno Setup")
            .map(|(_, rect)| rect)
            .expect("matched quirk badge should paint");
        harness.run(vec![egui::Event::PointerMoved(egui::pos2(
            badge_rect.max.x - 8.0,
            badge_rect.center().y,
        ))]);
        let mut shapes = Vec::new();
        for _ in 0..4 {
            shapes = harness.run(Vec::new());
        }
        let painted = texts(&shapes);
        assert!(
            painted
                .iter()
                .any(|(text, _)| text.contains("Inno Setup uninstaller")),
            "hovering the quirk badge must show its user note: {painted:?}"
        );
    }

    #[test]
    fn width_range_keeps_panel_and_table_usable() {
        for viewport in [720.0, 800.0, 960.0, 1200.0, 1920.0] {
            let range = width_range(viewport);
            assert_eq!(*range.start(), MIN_WIDTH);
            assert!(range.start() <= range.end(), "inverted range at {viewport}");
            assert!(*range.end() <= MAX_WIDTH);
            let default = DEFAULT_WIDTH.clamp(*range.start(), *range.end());
            assert!(
                range.contains(&default),
                "default {default} outside range at {viewport}"
            );
        }
        assert_eq!(*width_range(960.0).end(), MAX_WIDTH);
        assert_eq!(*width_range(800.0).end(), MIN_WIDTH);
        assert_eq!(*width_range(720.0).end(), MIN_WIDTH);
        assert_eq!(*width_range(1920.0).end(), MAX_WIDTH);
    }

    /// Persistent-context harness for tooltip tests: `paint` builds a fresh
    /// context per call, which can never settle a hover tooltip.
    struct HoverHarness {
        ctx: egui::Context,
        app: AppEntry,
        model: AppListModel,
        icons: IconCache,
        requests: mpsc::Sender<IconRequest>,
        _request_rx: mpsc::Receiver<IconRequest>,
        edit: super::QuietEdit,
        actions: Vec<RowAction>,
    }

    impl HoverHarness {
        fn new(model: AppListModel) -> Self {
            let ctx = egui::Context::default();
            theme::install_fonts(&ctx);
            let mut applied_theme = None;
            let mut applied_dark = None;
            theme::apply(
                &ctx,
                ThemeSetting::Light,
                &mut applied_theme,
                &mut applied_dark,
            );
            let active = ctx.theme();
            let mut style = (*ctx.style_of(active)).clone();
            style.animation_time = 0.0;
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
            ctx.set_style_of(active, style);
            let (requests, _request_rx) = mpsc::channel::<IconRequest>();
            Self {
                ctx,
                app: sample_app(),
                model,
                icons: IconCache::default(),
                requests,
                _request_rx,
                edit: super::QuietEdit {
                    app_id: "alpha".into(),
                    text: String::new(),
                },
                actions: Vec::new(),
            }
        }

        fn run(&mut self, events: Vec<egui::Event>) -> Vec<egui::epaint::ClippedShape> {
            let Self {
                ctx,
                app,
                model,
                icons,
                requests,
                edit,
                actions,
                ..
            } = self;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(DEFAULT_WIDTH, 1400.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                show_inspector(ui, app, model, edit, icons, requests, actions);
            })
            .shapes
        }

        /// Settles the card, hovers the Uninstall CTA, runs settled frames and
        /// returns the painted texts of the last frame.
        fn hover_uninstall_cta(&mut self) -> Vec<(String, egui::Rect)> {
            let settled = self.run(Vec::new());
            let cta = texts(&settled)
                .iter()
                .rev()
                .find(|(text, _)| text == "Uninstall")
                .map(|(_, rect)| rect.center())
                .expect("the Uninstall CTA label paints");
            self.run(vec![egui::Event::PointerMoved(cta)]);
            let mut shapes = Vec::new();
            for _ in 0..4 {
                shapes = self.run(Vec::new());
            }
            texts(&shapes)
        }
    }

    #[test]
    fn protected_app_uninstall_cta_shows_disabled_tip_on_hover() {
        let app = sample_app();
        let mut model = model_with_uninstaller(&app);
        model.set_protected(std::collections::BTreeSet::from(["alpha".to_owned()]));
        let painted = HoverHarness::new(model).hover_uninstall_cta();
        assert!(
            painted
                .iter()
                .any(|(text, _)| text == "Unprotect the app to uninstall it"),
            "disabled CTA must explain itself on hover: {painted:?}"
        );
    }

    #[test]
    fn hidden_app_uninstall_cta_shows_disabled_tip_on_hover() {
        let app = sample_app();
        let mut model = model_with_uninstaller(&app);
        // Protected too: the hidden explanation keeps precedence.
        model.set_protected(std::collections::BTreeSet::from(["alpha".to_owned()]));
        model.show_hidden = true;
        let painted = HoverHarness::new(model).hover_uninstall_cta();
        assert!(
            painted
                .iter()
                .any(|(text, _)| text == "Unhide the app to uninstall it"),
            "disabled CTA must explain itself on hover: {painted:?}"
        );
        assert!(
            !painted
                .iter()
                .any(|(text, _)| text == "Unprotect the app to uninstall it"),
            "hidden state must not show the protected explanation: {painted:?}"
        );
    }

    #[test]
    fn enabled_app_uninstall_cta_shows_no_disabled_tip_on_hover() {
        let app = sample_app();
        let model = model_with_uninstaller(&app);
        let painted = HoverHarness::new(model).hover_uninstall_cta();
        assert!(
            !painted
                .iter()
                .any(|(text, _)| text == "Unprotect the app to uninstall it"
                    || text == "Unhide the app to uninstall it"),
            "enabled CTA must never show a disabled-state tip: {painted:?}"
        );
    }

    #[test]
    fn linked_startup_entries_paint_and_click_opens_the_exact_entry() {
        use crate::state::startup::StartupLinkIndex;
        use rbu_core::{StartupEntry, StartupScope, StartupSource};

        let app = sample_app();
        let mut model = model_with_uninstaller(&app);
        let enabled = StartupEntry::new(
            "Alpha Tray",
            r"C:\Program Files\Alpha\AlphaTray.exe",
            StartupSource::Run,
            StartupScope::User,
            true,
            "run:alpha-tray",
        );
        let disabled = StartupEntry::new(
            "Alpha Update",
            r"C:\Program Files\Alpha\AlphaUpdate.exe",
            StartupSource::RunOnce,
            StartupScope::Machine,
            false,
            "runonce:alpha-update",
        );
        model.set_startup_links(StartupLinkIndex::build(
            &[enabled.clone(), disabled],
            model.install_owners(),
        ));
        let mut harness = HoverHarness::new(model);
        let shapes = harness.run(Vec::new());
        let painted = texts(&shapes);
        assert!(
            painted.iter().any(|(text, _)| text == "Startup entries"),
            "linked apps paint the Startup section: {painted:?}"
        );
        assert!(
            painted.iter().any(|(text, _)| text == "Alpha Tray"),
            "Startup entry name is painted: {painted:?}"
        );
        assert!(
            painted.iter().any(|(text, _)| text == "Run · User"),
            "preformatted source/scope is painted: {painted:?}"
        );
        let center = painted
            .iter()
            .find(|(text, _)| text == "Alpha Tray")
            .map(|(_, rect)| rect.center())
            .expect("linked Alpha Tray row");
        harness.run(vec![egui::Event::PointerMoved(center)]);
        harness.run(vec![egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        harness.run(vec![egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(
            harness.actions.iter().any(
                |action| matches!(action, RowAction::OpenStartupEntry(id) if id == &enabled.id)
            ),
            "clicking the Inspector entry must request that exact Startup row"
        );
    }

    #[test]
    fn reveal_progress_uses_the_stable_id_and_snaps_without_animation_time() {
        assert_eq!(super::REVEAL_ANIM_ID, "rbu.inspector.reveal");
        assert_eq!(super::REVEAL_DURATION, 0.16);
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        assert_eq!(super::reveal_progress(&ctx, true), 1.0);
        assert_eq!(super::reveal_progress(&ctx, false), 0.0);
    }
}

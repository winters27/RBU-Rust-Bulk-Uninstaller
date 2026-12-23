use egui::{
    pos2, vec2, Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, Response, Sense,
    Shape, Stroke, StrokeKind, TextEdit, TextStyle, Ui, Vec2, WidgetInfo, WidgetType,
};

use crate::state::view_model::format_size;
use crate::theme;
use crate::ui::{danger_button, focus_ring, primary_button, secondary_button};

/// Available width at or above which the Startup command bar stays on one row.
///
/// Kept for `ui::startup::chrome`; the Applications/Hidden view now uses the
/// action bar below (search and filters live in the collapsible sidebar).
pub const SINGLE_ROW_WIDTH: f32 = 1416.0;

/// Action bar state passed from the Main Orchestrator to the toolbar.
#[derive(Clone, Copy, Default)]
pub struct CommandBar {
    /// True while a scan is running; disables actions that need a stable list.
    pub scanning: bool,
    /// Number of selected apps (0 disables the uninstall actions).
    pub selected: usize,
    /// Total estimated size of the selected apps, shown in the desktop pill.
    pub selected_size_bytes: u64,
    /// Applications shows the full action cluster; Hidden shows only the
    /// sidebar toggle (Hidden never offers uninstall).
    pub actions: bool,
    /// Whether the sidebar is currently collapsed, used for the toggle tooltip
    /// and AccessKit label.
    pub sidebar_collapsed: bool,
    /// Selected apps that pass the Force eligibility guard.
    pub force_eligible: usize,
    /// True while the Target Window crosshair is armed/awaiting capture.
    pub target_armed: bool,
    /// True while the Selected Apps popover is open; flips the pill chevron.
    pub selected_popover_open: bool,
}

/// What the action bar asked the app to do this frame.
#[derive(Clone, Copy, Default)]
pub struct ToolbarOutput {
    pub uninstall: bool,
    pub uninstall_quietly: bool,
    pub force_uninstall: bool,
    pub target_window: bool,
    pub target_drag_started: bool,
    pub target_release: bool,
    pub rescan: bool,
    pub export: bool,
    pub toggle_sidebar: bool,
    pub toggle_selected_popover: bool,
    /// Rect of the Selected Apps pill when it was clicked this frame.
    pub selected_popover_rect: Option<Rect>,
}

/// Sunken search field with a painted magnifier and the `Ctrl+F` keycap hint.
///
/// Shared by the sidebar search, Startup chrome and filter modals so the field
/// reads the same everywhere. Callers react to `changed()` and to "Clear"
/// themselves.
pub fn search_field(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    focus: &mut bool,
) -> Response {
    let width = field_width(ui.available_width());
    field(ui, id, text, hint, width, Some(focus), true, true)
}

/// Full-width search field for the sidebar.
///
/// The panel can shrink to 200px, so the field uses compact 12px text, adapts
/// its hint to the row width, and only paints the Ctrl+F keycap when it cannot
/// encroach on the hint.
pub fn sidebar_search_field(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    focus: &mut bool,
) -> Response {
    sidebar_search_field_with(
        ui,
        id,
        text,
        hint,
        "Search apps, publishers…",
        "Search apps…",
        focus,
    )
}

/// [`sidebar_search_field`] with caller-provided narrow-width fallbacks so a
/// tab-specific placeholder never reverts to the Applications wording.
pub fn sidebar_search_field_with(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut String,
    full_hint: &str,
    medium_hint: &str,
    short_hint: &str,
    focus: &mut bool,
) -> Response {
    let width = ui.available_width().max(24.0);
    let hint = if width >= 202.0 {
        full_hint
    } else if width >= 165.0 {
        medium_hint
    } else {
        short_hint
    };
    let show_keycap = width >= 246.0;
    ui.scope(|ui| {
        ui.style_mut().text_styles.insert(
            TextStyle::Body,
            FontId::new(12.0, egui::FontFamily::Proportional),
        );
        field(ui, id, text, hint, width, Some(focus), show_keycap, true)
    })
    .inner
}

/// The same field inside a modal, where no global shortcut focuses it.
pub fn filter_field(ui: &mut Ui, id: egui::Id, text: &mut String, hint: &str) -> Response {
    let width = field_width(ui.available_width());
    field(ui, id, text, hint, width, None, false, true)
}

/// The same outline without the magnifier, filling the available width.
pub fn path_field(ui: &mut Ui, id: egui::Id, text: &mut String, hint: &str) -> Response {
    let width = ui.available_width().max(160.0);
    field(ui, id, text, hint, width, None, false, false)
}

/// 300px when the bar has room, 240px when stacked or narrow.
fn field_width(available: f32) -> f32 {
    let desired: f32 = if available >= 760.0 { 300.0 } else { 240.0 };
    desired.min(available.max(120.0))
}

#[allow(clippy::too_many_arguments)]
fn field(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    width: f32,
    focus: Option<&mut bool>,
    keycap: bool,
    glyph: bool,
) -> Response {
    let tokens = *theme::tokens(ui);
    let left_inset = if glyph { 24 } else { 10 };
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
            ui.add(
                TextEdit::singleline(text)
                    .id(id)
                    .hint_text(hint)
                    .background_color(tokens.input_bg)
                    .margin(Margin {
                        left: left_inset,
                        right: 8,
                        top: 6,
                        bottom: 6,
                    })
                    .desired_width(width),
            )
        })
        .inner;

    if let Some(focus) = focus {
        if *focus {
            response.request_focus();
            *focus = false;
        }
    }

    let rect = response.rect;
    let (stroke_width, color) = if response.has_focus() {
        (1.5, tokens.focus)
    } else if response.hovered() {
        (1.0, tokens.control_border_hover)
    } else {
        (1.0, tokens.border_strong)
    };
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(stroke_width, color),
        StrokeKind::Inside,
    );

    let glyph_color = if response.has_focus() {
        tokens.accent
    } else {
        tokens.text_faint
    };
    if glyph {
        let center = pos2(rect.left() + 13.0, rect.center().y);
        let stroke = Stroke::new(1.4, glyph_color);
        ui.painter().circle_stroke(center, 3.4, stroke);
        ui.painter().line_segment(
            [
                pos2(center.x + 2.6, center.y + 2.6),
                pos2(center.x + 5.6, center.y + 5.6),
            ],
            stroke,
        );
    }

    if keycap && text.is_empty() && !response.has_focus() {
        let galley = ui.painter().layout_no_wrap(
            "Ctrl+F".to_owned(),
            FontId::proportional(10.0),
            tokens.text_faint,
        );
        let size = Vec2::new(galley.size().x + 10.0, 16.0);
        let key_rect = egui::Rect::from_center_size(
            pos2(rect.right() - 8.0 - size.x / 2.0, rect.center().y),
            size,
        );
        ui.painter().rect(
            key_rect,
            3.0,
            tokens.sunken,
            Stroke::new(1.0, tokens.border),
            StrokeKind::Inside,
        );
        ui.painter().galley(
            key_rect.center() - galley.size() / 2.0,
            galley,
            tokens.text_faint,
        );
    }

    response
}

/// Whether the Startup command bar wraps to two rows at `available` width.
///
/// Wrapping depends only on the viewport width, never on live filter/search or
/// selection state.
pub fn stacks(available: f32) -> bool {
    available < SINGLE_ROW_WIDTH
}

/// Secondary button with a painted circular refresh glyph.
///
/// Shared with the Startup command bar so both tables carry the same Rescan
/// affordance, glyph included.
pub(crate) fn rescan_button(ui: &mut Ui, scanning: bool) -> Response {
    let tokens = *theme::tokens(ui);
    let enabled = ui.is_enabled();
    let text = if scanning { "Scanning…" } else { "Rescan" };
    let color = if enabled {
        tokens.text
    } else {
        tokens.text_faint
    };
    let font = FontId::proportional(13.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let glyph = 12.0;
    let gap = 6.0;
    let width = (10.0 + glyph + gap + galley.size().x + 10.0).ceil();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let (fill, stroke) = if !enabled {
        (tokens.sunken, Stroke::NONE)
    } else if pressed {
        (tokens.pressed, Stroke::new(1.0, tokens.border_strong))
    } else if hovered {
        (tokens.hover, Stroke::new(1.0, tokens.border_strong))
    } else {
        (tokens.surface, Stroke::new(1.0, tokens.border_strong))
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(6),
        fill,
        stroke,
        StrokeKind::Inside,
    );
    let center = pos2(rect.left() + 10.0 + glyph / 2.0, rect.center().y);
    paint_refresh(ui, center, color);
    ui.painter().galley(
        pos2(
            rect.left() + 10.0 + glyph + gap,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
    focus_ring(ui, &response, 6);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, text));
    response
}

/// A 270-degree arc with a small arrowhead, drawn as vector points.
fn paint_refresh(ui: &Ui, center: Pos2, color: Color32) {
    let radius = 4.4;
    let start = -0.42 * std::f32::consts::PI;
    let end = 1.35 * std::f32::consts::PI;
    let steps = 22;
    let mut points = Vec::with_capacity(steps + 1);
    for index in 0..=steps {
        let t = index as f32 / steps as f32;
        let angle = start + (end - start) * t;
        points.push(center + vec2(angle.cos() * radius, angle.sin() * radius));
    }
    let stroke = Stroke::new(1.4, color);
    ui.painter().add(Shape::line(points, stroke));
    let tangent = vec2(-end.sin(), end.cos());
    let normal = vec2(end.cos(), end.sin());
    let tip = center + vec2(end.cos() * radius, end.sin() * radius) + tangent * 2.2;
    let base = center + vec2(end.cos() * radius, end.sin() * radius) - tangent * 1.2;
    ui.painter().add(Shape::convex_polygon(
        vec![tip, base + normal * 2.2, base - normal * 2.2],
        color,
        Stroke::NONE,
    ));
}

/// Painted crosshair button used for Target Window. Supports both a drag
/// gesture (drag onto a window, release) and click-to-arm (then Space captures
/// the window under the OS cursor; Esc cancels).
fn target_window_button(ui: &mut Ui, armed: bool, compact: bool) -> Response {
    let tokens = *theme::tokens(ui);
    let text = if armed {
        if compact {
            "Target · armed"
        } else {
            "Target Window · armed"
        }
    } else if compact {
        "Target"
    } else {
        "Target Window"
    };
    let color = if armed {
        tokens.accent_text
    } else {
        tokens.text
    };
    let font = FontId::proportional(13.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let glyph = 14.0;
    let gap = 6.0;
    let width = (10.0 + glyph + gap + galley.size().x + 10.0).ceil();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click_and_drag());
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let (fill, stroke) = if armed {
        (tokens.pressed, Stroke::new(1.0, tokens.accent))
    } else if pressed {
        (tokens.pressed, Stroke::new(1.0, tokens.border_strong))
    } else if hovered {
        (tokens.hover, Stroke::new(1.0, tokens.border_strong))
    } else {
        (tokens.surface, Stroke::new(1.0, tokens.border_strong))
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(6),
        fill,
        stroke,
        StrokeKind::Inside,
    );
    let center = pos2(rect.left() + 10.0 + glyph / 2.0, rect.center().y);
    let ring = Stroke::new(1.4, color);
    ui.painter().circle_stroke(center, 4.6, ring);
    for delta in [(-7.0, 0.0), (7.0, 0.0), (0.0, -7.0), (0.0, 7.0)] {
        ui.painter().line_segment(
            [
                center + vec2(delta.0 * 0.55, delta.1 * 0.55),
                center + vec2(delta.0, delta.1),
            ],
            ring,
        );
    }
    ui.painter().galley(
        pos2(
            rect.left() + 10.0 + glyph + gap,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
    focus_ring(ui, &response, 6);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Target Window"));
    response
}

pub(crate) fn sidebar_toggle_button(ui: &mut Ui, collapsed: bool) -> Response {
    let tokens = *theme::tokens(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
    let label = if collapsed {
        "Show sidebar"
    } else {
        "Hide sidebar"
    };
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let (fill, stroke) = if pressed {
        (tokens.pressed, Stroke::new(1.0, tokens.border_strong))
    } else if hovered {
        (tokens.hover, Stroke::new(1.0, tokens.border_strong))
    } else {
        (Color32::TRANSPARENT, Stroke::NONE)
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(6),
        fill,
        stroke,
        StrokeKind::Inside,
    );
    let color = tokens.text_muted;
    let glyph = egui::Rect::from_min_size(
        pos2(rect.center().x - 7.0, rect.center().y - 6.0),
        vec2(14.0, 12.0),
    );
    ui.painter().rect_stroke(
        glyph,
        CornerRadius::same(2),
        Stroke::new(1.3, color),
        StrokeKind::Inside,
    );
    let divider_x = glyph.left() + 4.5;
    ui.painter().line_segment(
        [
            pos2(divider_x, glyph.top() + 1.0),
            pos2(divider_x, glyph.bottom() - 1.0),
        ],
        Stroke::new(1.3, color),
    );
    for offset in [3.0_f32, 5.5, 8.0] {
        let y = glyph.top() + offset;
        ui.painter().line_segment(
            [pos2(glyph.left() + 7.0, y), pos2(glyph.right() - 2.0, y)],
            Stroke::new(1.0, color),
        );
    }
    focus_ring(ui, &response, 6);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    response.on_hover_text(label)
}

/// Single-row action bar for Applications and non-empty Hidden.
///
/// Search, visibility, quick filters, sources and legend live in the collapsible
/// left sidebar. Hidden renders only the sidebar toggle so it never exposes a
/// dead or uninstall-capable control.
fn selected_apps_pill(
    ui: &mut Ui,
    selected: usize,
    selected_bytes: u64,
    compact: bool,
    open: bool,
) -> Response {
    let tokens = *theme::tokens(ui);
    let label = if compact {
        format!("{selected} selected")
    } else {
        format!(
            "{selected} selected · {}",
            format_size(Some(selected_bytes))
        )
    };
    let font = FontId::new(12.0, theme::semibold_family());
    let galley = ui.painter().layout_no_wrap(label, font, tokens.accent_text);
    let text_width = galley.size().x;
    let width = (text_width + 30.0).ceil();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let radius = CornerRadius::same(13);
    ui.painter().rect_filled(rect, radius, tokens.accent_soft);
    if response.hovered() {
        ui.painter().rect_filled(rect, radius, tokens.overlay_hover);
    }
    ui.painter().rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, tokens.accent_border),
        StrokeKind::Inside,
    );
    let text_x = rect.left() + ((rect.width() - (text_width + 6.0 + 8.0)) / 2.0);
    ui.painter().galley(
        pos2(text_x, rect.center().y - galley.size().y / 2.0),
        galley,
        tokens.accent_text,
    );
    // Painter-drawn 8x4 chevron in the same 1.5px vector style as the
    // Inspector split CTA and Tools trigger; it flips upward when open and
    // never depends on a font glyph.
    let center = pos2(text_x + text_width + 6.0 + 4.0, rect.center().y);
    let stroke = Stroke::new(1.5, tokens.accent_text);
    let dy = if open { 2.0 } else { -2.0 };
    ui.painter().line_segment(
        [
            pos2(center.x - 4.0, center.y + dy),
            pos2(center.x, center.y - dy),
        ],
        stroke,
    );
    ui.painter().line_segment(
        [
            pos2(center.x, center.y - dy),
            pos2(center.x + 4.0, center.y + dy),
        ],
        stroke,
    );
    focus_ring(ui, &response, 13);
    response.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            true,
            format!(
                "Selected apps ({selected}), {} on disk. Show selected apps.",
                format_size(Some(selected_bytes))
            ),
        )
    });
    response.on_hover_text("View selected apps")
}

pub fn show(ui: &mut Ui, bar: CommandBar) -> ToolbarOutput {
    let mut output = ToolbarOutput::default();
    // Below this width (for example 1280px with both 240px sidebar and 340px
    // inspector open), full action labels no longer fit in the right-aligned
    // strip. Short labels preserve every control and its tooltip.
    let compact = ui.available_width() < 800.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if sidebar_toggle_button(ui, bar.sidebar_collapsed).clicked() {
            output.toggle_sidebar = true;
        }
        if bar.selected > 0 {
            let pill = selected_apps_pill(
                ui,
                bar.selected,
                bar.selected_size_bytes,
                compact,
                bar.selected_popover_open,
            );
            if pill.clicked() {
                output.toggle_selected_popover = true;
                output.selected_popover_rect = Some(pill.rect);
            }
        }
        if !bar.actions {
            return;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let can_uninstall = bar.selected > 0 && !bar.scanning;
            let uninstall_label = if bar.selected > 0 {
                format!("Uninstall ({})", bar.selected)
            } else {
                "Uninstall".to_owned()
            };
            let uninstall = ui
                .add_enabled_ui(can_uninstall, |ui| primary_button(ui, uninstall_label))
                .inner;
            let uninstall = if bar.scanning {
                uninstall.on_disabled_hover_text("Wait for the scan to finish")
            } else if bar.selected == 0 {
                uninstall.on_disabled_hover_text("Select one or more apps first")
            } else {
                uninstall.on_hover_text("Review and uninstall the selected apps")
            };
            if uninstall.clicked() {
                output.uninstall = true;
            }

            let can_force = bar.force_eligible > 0 && !bar.scanning;
            let force_label = if compact { "Force" } else { "Force Uninstall" };
            let force = ui
                .add_enabled_ui(can_force, |ui| danger_button(ui, force_label))
                .inner;
            let force = if bar.scanning {
                force.on_disabled_hover_text("Wait for the scan to finish")
            } else if bar.selected == 0 {
                force.on_disabled_hover_text("Select one or more apps first")
            } else if bar.force_eligible == 0 {
                force.on_disabled_hover_text(
                    "Force Uninstall is unavailable for Store, game launcher, MSI, protected, or system apps, or apps with no install location",
                )
            } else {
                force.on_hover_text(
                    "Skip the vendor uninstaller and remove only detected leftovers (confirmation required)",
                )
            };
            if force.clicked() {
                output.force_uninstall = true;
            }

            let quiet_label = if compact { "Quiet" } else { "Uninstall Quietly" };
            let quietly = ui
                .add_enabled_ui(can_uninstall, |ui| {
                    secondary_button(ui, quiet_label)
                })
                .inner;
            let quietly = if bar.scanning {
                quietly.on_disabled_hover_text("Wait for the scan to finish")
            } else if bar.selected == 0 {
                quietly.on_disabled_hover_text("Select one or more apps first")
            } else {
                quietly.on_hover_text(
                    "Open the uninstall wizard with Quiet mode enabled for this run only",
                )
            };
            if quietly.clicked() {
                output.uninstall_quietly = true;
            }

            let rescan = ui
                .add_enabled_ui(!bar.scanning, |ui| rescan_button(ui, bar.scanning))
                .inner;
            if rescan
                .on_hover_text(if bar.scanning {
                    "Scanning installed apps…"
                } else {
                    "Rescan installed apps (F5)"
                })
                .clicked()
            {
                output.rescan = true;
            }

            let target = target_window_button(ui, bar.target_armed, compact);
            let target = if bar.target_armed {
                target.on_hover_text(
                    "Move over a window and press Space to capture it · Esc to cancel",
                )
            } else {
                target.on_hover_text(
                    "Drag onto any open window to find its installed app. Or click to arm, move over the window, and press Space · Esc cancels.",
                )
            };
            if target.clicked() {
                output.target_window = true;
            }
            if target.drag_started() {
                output.target_drag_started = true;
            }
            if target.drag_stopped() {
                output.target_release = true;
            }

            if bar.selected > 0 {
                let export = ui
                    .add_enabled_ui(!bar.scanning, |ui| {
                        secondary_button(ui, format!("Export ({})", bar.selected))
                    })
                    .inner;
                if export
                    .on_hover_text("Export the selected apps as app IDs, CSV, or JSON")
                    .clicked()
                {
                    output.export = true;
                }
            }
        });
    });
    output
}

#[cfg(test)]
mod tests {
    use super::{rescan_button, show, stacks, CommandBar, ToolbarOutput, SINGLE_ROW_WIDTH};
    use egui::{Context, Pos2, RawInput, Rect, Vec2};

    fn painted_text_rect(text: &egui::epaint::TextShape) -> Rect {
        let size = text.galley.size();
        match text.galley.job.halign {
            egui::Align::Min => Rect::from_min_size(text.pos, size),
            egui::Align::Center => Rect::from_center_size(text.pos, size),
            egui::Align::Max => {
                Rect::from_min_size(egui::pos2(text.pos.x - size.x, text.pos.y), size)
            }
        }
    }

    fn bounds_of(shapes: &[egui::epaint::ClippedShape]) -> Rect {
        shapes
            .iter()
            .map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) => painted_text_rect(text),
                _ => clipped.shape.visual_bounding_rect(),
            })
            .filter(|rect| rect.is_finite() && !rect.is_negative())
            .fold(Rect::NOTHING, |acc, rect| acc.union(rect))
    }

    fn painted_labels(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    fn run_action_bar(
        width: f32,
        bar: CommandBar,
    ) -> (ToolbarOutput, Vec<egui::epaint::ClippedShape>) {
        let ctx = Context::default();
        crate::theme::install_fonts(&ctx);
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 600.0))),
            ..Default::default()
        };
        let mut output = ToolbarOutput::default();
        let full = ctx.run_ui(input, |ui| {
            ui.set_max_width(width);
            output = show(ui, bar);
        });
        (output, full.shapes)
    }

    #[test]
    fn startup_wrap_threshold_is_unchanged() {
        assert!(stacks(640.0));
        assert!(stacks(720.0));
        assert!(stacks(SINGLE_ROW_WIDTH - 0.1));
        assert!(!stacks(SINGLE_ROW_WIDTH));
    }

    #[test]
    fn default_action_bar_emits_nothing_and_fits_640_logical_px() {
        let (output, shapes) = run_action_bar(
            640.0,
            CommandBar {
                scanning: false,
                selected: 0,
                selected_size_bytes: 0,
                actions: true,
                sidebar_collapsed: false,
                force_eligible: 0,
                target_armed: false,
                selected_popover_open: false,
            },
        );
        assert!(!output.uninstall);
        assert!(!output.uninstall_quietly);
        assert!(!output.rescan);
        assert!(!output.export);
        assert!(!output.toggle_sidebar);
        // All painted shapes stay inside the 640px logical viewport.
        let bounds = shapes
            .iter()
            .map(|shape| shape.shape.visual_bounding_rect())
            .fold(Rect::NOTHING, |acc, rect| acc.union(rect));
        assert!(bounds.max.x <= 640.5, "action bar overflowed: {bounds:?}");
    }

    #[test]
    fn hidden_without_actions_never_renders_uninstall_controls() {
        let (_output, shapes) = run_action_bar(
            640.0,
            CommandBar {
                scanning: false,
                selected: 3,
                selected_size_bytes: 0,
                actions: false,
                sidebar_collapsed: true,
                force_eligible: 0,
                target_armed: false,
                selected_popover_open: false,
            },
        );
        let text: Vec<String> = shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        assert!(!text.iter().any(|label| label.contains("Uninstall")));
        assert!(!text.iter().any(|label| label.contains("Rescan")));
    }

    #[test]
    fn rescan_button_reports_scanning_label() {
        let ctx = Context::default();
        let full = ctx.run_ui(RawInput::default(), |ui| {
            let _ = rescan_button(ui, true);
        });
        let has_label = full.shapes.iter().any(|clipped| match &clipped.shape {
            egui::epaint::Shape::Text(text) => text.galley.text().contains("Scanning"),
            _ => false,
        });
        assert!(has_label);
    }

    fn click_label(width: f32, bar: CommandBar, label: &str) -> ToolbarOutput {
        let ctx = Context::default();
        crate::theme::install_fonts(&ctx);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 600.0));
        let mut output = ToolbarOutput::default();
        let full = ctx.run_ui(
            RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                ui.set_max_width(width);
                output = show(ui, bar);
            },
        );
        let pos = full
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == label => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()).center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("button label {label:?} was not painted"));
        let click = |pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for events in [
            vec![egui::Event::PointerMoved(pos)],
            vec![click(true)],
            vec![click(false)],
        ] {
            let _ = ctx.run_ui(
                RawInput {
                    screen_rect: Some(rect),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_max_width(width);
                    output = show(ui, bar);
                },
            );
        }
        output
    }

    #[test]
    fn action_bar_clicks_emit_the_expected_outputs() {
        let bar = CommandBar {
            scanning: false,
            selected: 2,
            selected_size_bytes: 4_096,
            actions: true,
            sidebar_collapsed: false,
            force_eligible: 1,
            target_armed: false,
            selected_popover_open: false,
        };
        assert!(click_label(960.0, bar, "Uninstall (2)").uninstall);
        assert!(click_label(960.0, bar, "Force Uninstall").force_uninstall);
        assert!(click_label(960.0, bar, "Uninstall Quietly").uninstall_quietly);
        assert!(click_label(960.0, bar, "Rescan").rescan);
        assert!(click_label(960.0, bar, "Target Window").target_window);
        assert!(click_label(960.0, bar, "Export (2)").export);
        let pill = click_label(960.0, bar, "2 selected · 4.0 KB");
        assert!(pill.toggle_selected_popover);
        assert!(pill.selected_popover_rect.is_some());
    }

    #[test]
    fn compact_action_bar_fits_640_and_keeps_every_control() {
        let bar = CommandBar {
            scanning: false,
            selected: 2,
            selected_size_bytes: 4_096,
            actions: true,
            sidebar_collapsed: false,
            force_eligible: 2,
            target_armed: false,
            selected_popover_open: false,
        };
        let (_output, shapes) = run_action_bar(640.0, bar);
        let labels = painted_labels(&shapes);
        for required in [
            "Uninstall (2)",
            "Force",
            "Quiet",
            "Rescan",
            "Target",
            "Export (2)",
        ] {
            assert!(
                labels.iter().any(|label| label == required),
                "compact toolbar is missing {required:?}: {labels:?}"
            );
        }
        let bounds = bounds_of(&shapes);
        assert!(
            bounds.left() >= -0.5 && bounds.right() <= 640.5,
            "compact toolbar overflowed 640px: {bounds:?}"
        );
        for clipped in &shapes {
            if let egui::epaint::Shape::Text(text) = &clipped.shape {
                let rect = painted_text_rect(text);
                assert!(
                    rect.left() >= clipped.clip_rect.left() - 0.5
                        && rect.right() <= clipped.clip_rect.right() + 0.5,
                    "compact toolbar clipped {:?}: {rect:?} / {:?}",
                    text.galley.text(),
                    clipped.clip_rect
                );
            }
        }
    }

    #[test]
    fn compact_action_bar_clicks_emit_the_expected_outputs() {
        let bar = CommandBar {
            scanning: false,
            selected: 2,
            selected_size_bytes: 4_096,
            actions: true,
            sidebar_collapsed: false,
            force_eligible: 1,
            target_armed: false,
            selected_popover_open: false,
        };
        assert!(click_label(640.0, bar, "Uninstall (2)").uninstall);
        assert!(click_label(640.0, bar, "Force").force_uninstall);
        assert!(click_label(640.0, bar, "Quiet").uninstall_quietly);
        assert!(click_label(640.0, bar, "Rescan").rescan);
        assert!(click_label(640.0, bar, "Target").target_window);
        assert!(click_label(640.0, bar, "Export (2)").export);
    }

    #[test]
    fn action_bar_fits_between_open_sidebar_and_inspector_at_1280() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::paint;

        let mut central_rect = None;
        let mut output = ToolbarOutput::default();
        let shapes = paint(1280.0, 720.0, ThemeSetting::Light, |ui| {
            egui::Panel::left("test-sidebar")
                .resizable(false)
                .exact_size(240.0)
                .frame(egui::Frame::new())
                .show_separator_line(false)
                .show(ui, |_| {});
            egui::Panel::right("test-inspector")
                .resizable(false)
                .exact_size(340.0)
                .frame(egui::Frame::new())
                .show_separator_line(false)
                .show(ui, |_| {});
            egui::CentralPanel::default()
                .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 10)))
                .show(ui, |ui| {
                    central_rect = Some(ui.max_rect());
                    output = show(
                        ui,
                        CommandBar {
                            scanning: false,
                            selected: 2,
                            selected_size_bytes: 4_096,
                            actions: true,
                            sidebar_collapsed: false,
                            force_eligible: 2,
                            target_armed: false,
                            selected_popover_open: false,
                        },
                    );
                });
        });
        let central = central_rect.expect("central panel painted");
        assert!(
            (central.width() - 676.0).abs() <= 1.0,
            "expected 676px central toolbar width: {central:?}"
        );
        let _ = output;
        let labels = painted_labels(&shapes);
        for required in [
            "Uninstall (2)",
            "Force",
            "Quiet",
            "Rescan",
            "Target",
            "Export (2)",
        ] {
            assert!(
                labels.iter().any(|label| label == required),
                "1280px dual-panel toolbar is missing {required:?}: {labels:?}"
            );
        }
        let bounds = bounds_of(&shapes);
        assert!(
            bounds.left() >= central.left() - 0.5 && bounds.right() <= central.right() + 0.5,
            "toolbar escaped the central area {central:?}: {bounds:?}"
        );
        for clipped in &shapes {
            if let egui::epaint::Shape::Text(text) = &clipped.shape {
                let rect = painted_text_rect(text);
                assert!(
                    rect.left() >= clipped.clip_rect.left() - 0.5
                        && rect.right() <= clipped.clip_rect.right() + 0.5,
                    "dual-panel toolbar clipped {:?}: {rect:?} / {:?}",
                    text.galley.text(),
                    clipped.clip_rect
                );
            }
        }
    }

    fn selected_bar(selected: usize) -> CommandBar {
        CommandBar {
            scanning: false,
            selected,
            selected_size_bytes: 4_096,
            actions: true,
            sidebar_collapsed: false,
            force_eligible: selected,
            target_armed: false,
            selected_popover_open: false,
        }
    }

    #[test]
    fn selected_pill_fits_640_and_1280_dual_panel_in_both_themes() {
        use crate::test_support::{paint, THEMES};

        for theme in THEMES {
            let shapes = paint(640.0, 600.0, theme, |ui| {
                ui.set_max_width(640.0);
                let _ = show(ui, selected_bar(2));
            });
            let labels = painted_labels(&shapes);
            assert!(
                labels.iter().any(|label| label == "2 selected"),
                "{theme:?}: compact Selected Apps pill missing: {labels:?}"
            );
            for clipped in &shapes {
                if let egui::epaint::Shape::Text(text) = &clipped.shape {
                    let rect = painted_text_rect(text);
                    assert!(
                        rect.left() >= clipped.clip_rect.left() - 0.5
                            && rect.right() <= clipped.clip_rect.right() + 0.5,
                        "{theme:?}: 640px toolbar clipped {:?}: {rect:?} / {:?}",
                        text.galley.text(),
                        clipped.clip_rect
                    );
                }
            }
            assert!(
                bounds_of(&shapes).right() <= 640.5,
                "{theme:?}: selected pill overflowed 640px"
            );

            let mut central_rect = None;
            let shapes = paint(1280.0, 720.0, theme, |ui| {
                egui::Panel::left("test-sidebar")
                    .resizable(false)
                    .exact_size(240.0)
                    .frame(egui::Frame::new())
                    .show_separator_line(false)
                    .show(ui, |_| {});
                egui::Panel::right("test-inspector")
                    .resizable(false)
                    .exact_size(340.0)
                    .frame(egui::Frame::new())
                    .show_separator_line(false)
                    .show(ui, |_| {});
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 10)))
                    .show(ui, |ui| {
                        central_rect = Some(ui.max_rect());
                        let _ = show(ui, selected_bar(2));
                    });
            });
            let central = central_rect.expect("central panel painted");
            let labels = painted_labels(&shapes);
            assert!(
                labels.iter().any(|label| label == "2 selected"),
                "{theme:?}: dual-panel compact pill missing: {labels:?}"
            );
            let bounds = bounds_of(&shapes);
            assert!(
                bounds.left() >= central.left() - 0.5 && bounds.right() <= central.right() + 0.5,
                "{theme:?}: pill escaped the 676px central toolbar: {bounds:?} / {central:?}"
            );
            for clipped in &shapes {
                if let egui::epaint::Shape::Text(text) = &clipped.shape {
                    let rect = painted_text_rect(text);
                    assert!(
                        rect.left() >= clipped.clip_rect.left() - 0.5
                            && rect.right() <= clipped.clip_rect.right() + 0.5,
                        "{theme:?}: dual-panel toolbar clipped {:?}: {rect:?} / {:?}",
                        text.galley.text(),
                        clipped.clip_rect
                    );
                }
            }
        }
    }

    #[test]
    fn selected_pill_uses_accent_tokens_and_click_toggles_popover() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::{paint, text_runs, THEMES};

        for theme in THEMES {
            let dark = theme == ThemeSetting::Dark;
            let tokens = crate::theme::tokens_for(dark);
            let shapes = paint(960.0, 600.0, theme, |ui| {
                ui.set_max_width(960.0);
                let _ = show(ui, selected_bar(2));
            });
            let label = "2 selected · 4.0 KB";
            let runs = text_runs(&shapes, label);
            assert!(
                runs.iter().any(|run| run.is_exactly(tokens.accent_text)),
                "{theme:?}: selected pill label {label:?} must use accent_text: {runs:?}"
            );
            let has_fill = shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::epaint::Shape::Rect(rect) if rect.fill == tokens.accent_soft)
            });
            let has_border = shapes.iter().any(|clipped| {
                matches!(
                    &clipped.shape,
                    egui::epaint::Shape::Rect(rect)
                        if rect.stroke.width == 1.0 && rect.stroke.color == tokens.accent_border
                )
            });
            assert!(
                has_fill,
                "{theme:?}: selected pill must use accent_soft fill"
            );
            assert!(
                has_border,
                "{theme:?}: selected pill must use accent_border stroke"
            );
        }
        let output = click_label(640.0, selected_bar(2), "2 selected");
        assert!(output.toggle_selected_popover);
        assert!(output.selected_popover_rect.is_some());
    }

    #[test]
    fn selected_pill_paints_a_vector_chevron_and_no_unicode_glyph() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::{paint, THEMES};

        for theme in THEMES {
            let tokens = crate::theme::tokens_for(theme == ThemeSetting::Dark);
            let chevron = |shapes: &[egui::epaint::ClippedShape]| {
                shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        egui::epaint::Shape::LineSegment { points, stroke }
                            if (stroke.width - 1.5).abs() < f32::EPSILON
                                && stroke.color == tokens.accent_text =>
                        {
                            Some(*points)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            for width in [640.0_f32, 960.0] {
                let shapes = paint(width, 600.0, theme, |ui| {
                    ui.set_max_width(width);
                    let _ = show(ui, selected_bar(2));
                });
                let labels = painted_labels(&shapes);
                assert!(
                    labels
                        .iter()
                        .all(|label| !label.contains('▾') && !label.contains('□')),
                    "{theme:?} @ {width}: raw Unicode chevron/tofu in pill text: {labels:?}"
                );
                let closed = chevron(&shapes);
                assert!(
                    closed.len() >= 2,
                    "{theme:?} @ {width}: painted chevron segments missing"
                );
                assert!(
                    closed[0][1].y > closed[0][0].y,
                    "{theme:?} @ {width}: closed chevron must point down: {closed:?}"
                );
                let mut open_bar = selected_bar(2);
                open_bar.selected_popover_open = true;
                let opened_shapes = paint(width, 600.0, theme, |ui| {
                    ui.set_max_width(width);
                    let _ = show(ui, open_bar);
                });
                let opened = chevron(&opened_shapes);
                assert!(
                    opened.len() >= 2 && opened[0][1].y < opened[0][0].y,
                    "{theme:?} @ {width}: open chevron must flip up: {opened:?}"
                );
            }
        }
    }
}

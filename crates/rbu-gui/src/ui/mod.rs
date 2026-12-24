pub mod chrome;
pub mod column_resize;
pub mod dead_registry;
pub mod export;
pub mod history;
pub mod inspector;
pub mod modal;
pub mod notes;
pub mod onboarding;
pub mod presets_modal;
pub mod selected_popover;
pub mod settings_modal;
pub mod sidebar;
pub mod startup;
pub mod table;
pub mod target_picker;
pub mod toolbar;
pub mod tools;
pub mod treemap;
pub mod update;
pub mod wizard_ui;

use std::sync::mpsc::Sender;

use egui::{
    pos2, Align2, Color32, CornerRadius, FontId, Frame, Margin, Rect, Response, RichText, Sense,
    Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType,
};
use rbu_core::{
    AppEntry, AppSource, CleanupStatus, ConfidenceLevel, QueueItemStatus, StartupEntry,
};

use crate::state::filters::AppTag;
use crate::theme;
use crate::worker::icons::{startup_icon_spec, IconCache, IconRequest};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
    Orphan,
    Source(AppSource),
}

/// Shared semantic tone for the user's local tags; the sidebar and note editor
/// use the same pill triplets as the table's status pills.
pub fn tag_tone(tag: AppTag) -> Tone {
    match tag {
        AppTag::Safe => Tone::Success,
        AppTag::Bloatware => Tone::Warning,
        AppTag::Caution => Tone::Danger,
    }
}

pub fn tone_color(ui: &Ui, tone: Tone) -> Color32 {
    let tokens = theme::tokens(ui);
    match tone {
        Tone::Neutral => tokens.text_muted,
        Tone::Accent => tokens.accent_text,
        Tone::Success => tokens.success,
        Tone::Warning => tokens.warning,
        Tone::Danger => tokens.danger,
        Tone::Orphan => tokens.badge_orphan_fg,
        Tone::Source(source) => tokens.source_pill(source).text,
    }
}

pub fn tone_soft(ui: &Ui, tone: Tone) -> Color32 {
    let tokens = theme::tokens(ui);
    match tone {
        Tone::Neutral => tokens.sunken,
        Tone::Accent => tokens.accent_soft,
        Tone::Success => tokens.success_soft,
        Tone::Warning => tokens.warning_soft,
        Tone::Danger => tokens.danger_soft,
        Tone::Orphan => tokens.badge_orphan_bg,
        Tone::Source(source) => tokens.source_pill(source).fill,
    }
}

/// Opaque hairline that pairs with [`tone_soft`] for toned chips and badges.
pub fn tone_border(ui: &Ui, tone: Tone) -> Color32 {
    let tokens = theme::tokens(ui);
    match tone {
        Tone::Neutral => tokens.border_strong,
        Tone::Accent => tokens.accent_border,
        Tone::Success => tokens.success_border,
        Tone::Warning => tokens.warning_border,
        Tone::Danger => tokens.danger_border,
        Tone::Orphan => tokens.badge_orphan_border,
        Tone::Source(source) => tokens.source_pill(source).border,
    }
}

fn tint(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// Paints the 1.5px keyboard focus ring after a widget is on screen.
///
/// `egui` only draws a focus indicator for text fields, and every control built
/// here replaces the stock widget painting, so each focusable control calls this
/// once it has been added. `radius` is the widget's own corner radius; the ring
/// sits one radius step outside it, matching [`fluent_checkbox`].
pub fn focus_ring(ui: &Ui, response: &Response, radius: u8) {
    if !response.has_focus() {
        return;
    }
    ui.painter().rect_stroke(
        response.rect.expand(1.5),
        CornerRadius::same(radius.saturating_add(1)),
        Stroke::new(1.5, theme::tokens(ui).focus),
        StrokeKind::Outside,
    );
}

/// Height of every painted badge or neutral pill.
///
/// Explicit because a `Frame` cannot keep this height inside a centered table
/// cell: `egui` grows a frame's content rect to the whole frame rect there,
/// which stretched the pill to the full 34px row.
const PILL_HEIGHT: f32 = 20.0;
/// Horizontal text padding inside a pill. With the 1px inside stroke this keeps
/// the outer width a 7px margin plus stroke produced before.
const PILL_PADDING_X: f32 = 8.0;
/// Shared corner radius for every status, source, and active filter pill.
const PILL_RADIUS: u8 = 9;

fn pill_colors(tokens: &theme::Tokens, tone: Tone) -> (Color32, Color32, Color32) {
    match tone {
        Tone::Neutral => (tokens.surface_subtle, tokens.border, tokens.text_muted),
        Tone::Success => (
            tokens.badge_signed_bg,
            tokens.badge_signed_border,
            tokens.badge_signed_fg,
        ),
        Tone::Warning => (
            tokens.badge_unsigned_bg,
            tokens.badge_unsigned_border,
            tokens.badge_unsigned_fg,
        ),
        Tone::Danger => (
            tokens.badge_invalid_bg,
            tokens.badge_invalid_border,
            tokens.badge_invalid_fg,
        ),
        Tone::Accent => (
            tokens.badge_protected_bg,
            tokens.badge_protected_border,
            tokens.badge_protected_fg,
        ),
        Tone::Orphan => (
            tokens.badge_orphan_bg,
            tokens.badge_orphan_border,
            tokens.badge_orphan_fg,
        ),
        Tone::Source(source) => {
            let pill = tokens.source_pill(source);
            (pill.fill, pill.border, pill.text)
        }
    }
}

pub fn badge(ui: &mut Ui, text: &str, tone: Tone, tooltip: &str) -> Response {
    // Neutral states stay plain text: a pill would read as a status tone.
    if tone == Tone::Neutral {
        return ui
            .label(RichText::new(text).size(11.0).color(theme::faint(ui)))
            .on_hover_text(tooltip);
    }
    let tokens = theme::tokens(ui);
    let (fill, border, color) = pill_colors(tokens, tone);
    painted_pill(
        ui,
        text,
        theme::PillColors {
            fill,
            border,
            text: color,
        },
        Sense::hover(),
        tooltip,
        false,
    )
}

/// Compact status pill shared by the Applications table's Source, Certificate
/// and Quiet columns. Unlike [`badge`], Neutral is a real pill (muted surface,
/// faint border) so pending/unknown states keep the same geometry as colored
/// statuses without borrowing their tone.
pub fn table_pill(ui: &mut Ui, text: &str, tone: Tone, tooltip: &str) -> Response {
    let tokens = theme::tokens(ui);
    let (fill, border, color) = pill_colors(tokens, tone);
    table_pill_colored(
        ui,
        text,
        theme::PillColors {
            fill,
            border,
            text: color,
        },
        tooltip,
    )
}

/// Shared compact table pill with an explicit `(fill, border, text)` triplet,
/// used for categorical Startup Source/Scope columns whose colours are not
/// semantic status tones.
pub fn table_pill_colored(
    ui: &mut Ui,
    text: &str,
    colors: theme::PillColors,
    tooltip: &str,
) -> Response {
    painted_pill(ui, text, colors, Sense::hover(), tooltip, false)
}

/// Clickable table pill for navigation links such as the Boot column.
pub fn table_pill_button(
    ui: &mut Ui,
    text: &str,
    colors: theme::PillColors,
    tooltip: &str,
) -> Response {
    let response = painted_pill(ui, text, colors, Sense::click(), tooltip, false);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, text));
    focus_ring(ui, &response, PILL_RADIUS);
    response
}

/// Clickable pill using the same geometry and token triplet as [`table_pill`].
pub fn pill_button(
    ui: &mut Ui,
    text: &str,
    colors: theme::PillColors,
    selected: bool,
    tooltip: &str,
) -> Response {
    let response = painted_pill(ui, text, colors, Sense::click(), tooltip, selected);
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, selected, text));
    focus_ring(ui, &response, PILL_RADIUS);
    response
}

/// Compact painted pill with an explicit height and a width hugging the text.
///
/// Painted rather than framed so it stays [`PILL_HEIGHT`] tall and horizontally
/// centered inside a 34px table row.
fn painted_pill(
    ui: &mut Ui,
    text: &str,
    colors: theme::PillColors,
    sense: Sense,
    tooltip: &str,
    show_check: bool,
) -> Response {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        FontId::new(11.0, theme::semibold_family()),
        colors.text,
    );
    let check_width = if show_check { 11.0 } else { 0.0 };
    let width = (galley.size().x + 2.0 * PILL_PADDING_X + check_width).ceil();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, PILL_HEIGHT), sense);
    let radius = CornerRadius::same(PILL_RADIUS);
    ui.painter().rect_filled(rect, radius, colors.fill);
    ui.painter().rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, colors.border),
        StrokeKind::Inside,
    );
    let content_width = check_width + galley.size().x;
    let content_left = rect.center().x - content_width / 2.0;
    if show_check {
        paint_check(
            ui,
            pos2(content_left + 4.0, rect.center().y),
            colors.text,
            1.4,
        );
    }
    ui.painter().galley(
        pos2(
            content_left + check_width,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        colors.text,
    );
    response.on_hover_text(tooltip)
}

/// Table/inspector status: quiet neutral text, compact pill only for real states.
pub fn status_cell(ui: &mut Ui, text: &str, tone: Tone, tooltip: &str) -> Response {
    badge(ui, text, tone, tooltip)
}

/// Painted sort arrow: a 7x4px triangle, never a font glyph.
pub fn sort_chevron(ui: &Ui, rect: Rect, ascending: bool, color: Color32) {
    let center = rect.center();
    let half_width = 3.5;
    let half_height = 2.0;
    let (tip_y, base_y) = if ascending {
        (center.y - half_height, center.y + half_height)
    } else {
        (center.y + half_height, center.y - half_height)
    };
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            pos2(center.x - half_width, base_y),
            pos2(center.x + half_width, base_y),
            pos2(center.x, tip_y),
        ],
        color,
        Stroke::NONE,
    ));
}

/// App icon, or a tinted monogram tile while the real icon loads.
pub fn app_icon(
    ui: &mut Ui,
    app: &AppEntry,
    size: f32,
    icons: &mut IconCache,
    requests: &Sender<IconRequest>,
) {
    if let Some(texture) = icons.texture(&app.id) {
        let mut image = egui::Image::new(texture).fit_to_exact_size(Vec2::splat(size));
        let dark = ui.visuals().dark_mode;
        if icons.needs_backdrop(&app.id, dark) {
            image = image
                .bg_fill(egui::Color32::from_gray(if dark { 190 } else { 80 }))
                .corner_radius(3.0);
        }
        let response = ui.add(image);
        if let Some(hint) = icons.fallback_hint(&app.id) {
            response.on_hover_text(hint);
        }
        return;
    }
    initial_tile(ui, &app.display_name, size, false).on_hover_text(&app.display_name);
    if !icons.is_known(&app.id) {
        icons.request(app, requests);
    }
}

/// Startup entry icon: the entry's own executable, else the linked app's icon,
/// else a file or command symbol when the target has no artwork.
pub fn startup_icon(
    ui: &mut Ui,
    entry: &StartupEntry,
    owner: Option<&AppEntry>,
    size: f32,
    icons: &mut IconCache,
    requests: &Sender<IconRequest>,
    dim: bool,
) {
    if let Some(texture) = icons.texture(&entry.id) {
        ui.add(egui::Image::new(texture).fit_to_exact_size(Vec2::splat(size)));
    } else if let Some(texture) = owner.and_then(|app| icons.texture(&app.id)) {
        ui.add(egui::Image::new(texture).fit_to_exact_size(Vec2::splat(size)));
    } else {
        startup_fallback(ui, entry, size, dim);
    }
    // Request both sources: a command whose own executable yields no icon still
    // picks up the owning app's icon once that texture arrives.
    if !icons.is_known(&entry.id) {
        icons.request_spec(&entry.id, startup_icon_spec(entry), requests);
    }
    if let Some(app) = owner {
        if !icons.is_known(&app.id) {
            icons.request(app, requests);
        }
    }
}

fn startup_fallback(ui: &mut Ui, entry: &StartupEntry, size: f32, dim: bool) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let tokens = theme::tokens(ui);
    let missing = entry.missing_target.is_some();
    let (fill, ink) = if dim {
        (tokens.sunken, tokens.text_muted)
    } else if missing {
        (tokens.warning_soft, tokens.warning)
    } else {
        theme::icon_tint(ui.visuals().dark_mode, &entry.name)
    };
    let p = ui.painter();
    p.rect_filled(rect, 6.0, fill);
    let pt = |x: f32, y: f32| rect.min + Vec2::new(x, y) * (size / 20.);
    let stroke = Stroke::new((size / 15.).max(1.), ink);
    if missing {
        p.rect_stroke(
            Rect::from_min_max(pt(5., 4.), pt(15., 16.)),
            2.,
            stroke,
            StrokeKind::Middle,
        );
        p.line_segment([pt(8., 8.), pt(12., 12.)], stroke);
        p.line_segment([pt(8., 12.), pt(12., 8.)], stroke);
        response.on_hover_text("Target missing");
    } else {
        p.line_segment([pt(5., 6.), pt(9., 10.)], stroke);
        p.line_segment([pt(9., 10.), pt(5., 14.)], stroke);
        p.line_segment([pt(10., 14.), pt(15., 14.)], stroke);
        response.on_hover_text("Startup command");
    }
}

/// Deterministic monogram tile for applications without artwork.
fn initial_tile(ui: &mut Ui, name: &str, size: f32, dim: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let tokens = theme::tokens(ui);
    let (background, foreground) = if dim {
        (tokens.sunken, tokens.text_muted)
    } else {
        theme::icon_tint(ui.visuals().dark_mode, name)
    };
    ui.painter().rect_filled(rect, 6.0, background);
    let initial = name
        .chars()
        .find(|character| character.is_alphanumeric())
        .map(|character| character.to_uppercase().to_string())
        .unwrap_or_else(|| "?".into());
    ui.painter().text(
        rect.center() - Vec2::new(0.0, 0.5),
        Align2::CENTER_CENTER,
        initial,
        FontId::new((size * 0.52).max(9.0), theme::semibold_family()),
        foreground,
    );
    response
}

pub fn nav_tab(ui: &mut Ui, selected: bool, text: &str, tooltip: &str) -> Response {
    let tokens = *theme::tokens(ui);
    let color = if selected {
        tokens.text
    } else {
        tokens.text_muted
    };
    let font = if selected {
        FontId::new(12.5, theme::semibold_family())
    } else {
        FontId::proportional(12.5)
    };
    let response = ui
        .scope(|ui| {
            ui.visuals_mut().selection.bg_fill = Color32::TRANSPARENT;
            ui.visuals_mut().selection.stroke = Stroke::NONE;
            let widgets = &mut ui.style_mut().visuals.widgets;
            widgets.noninteractive.weak_bg_fill = Color32::TRANSPARENT;
            widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            widgets.hovered.weak_bg_fill = tokens.overlay_hover;
            widgets.active.weak_bg_fill = tokens.overlay_pressed;
            for state in [&mut widgets.noninteractive, &mut widgets.inactive] {
                state.bg_stroke = Stroke::NONE;
            }
            widgets.hovered.bg_stroke = Stroke::NONE;
            widgets.active.bg_stroke = Stroke::NONE;
            ui.add(
                egui::Button::new(RichText::new(text).font(font).color(color))
                    .frame(true)
                    .corner_radius(CornerRadius::same(4))
                    .min_size(egui::vec2(0.0, 28.0))
                    .selected(selected),
            )
        })
        .inner;
    if selected && response.rect.width() > 20.0 {
        let rect = response.rect;
        ui.painter().rect_filled(
            Rect::from_min_max(
                pos2(rect.left() + 8.0, rect.bottom() - 3.0),
                pos2(rect.right() - 8.0, rect.bottom() - 1.0),
            ),
            1.0,
            tokens.accent,
        );
    }
    focus_ring(ui, &response, 4);
    response.on_hover_text(tooltip)
}

/// Shared painted-chip shell: 26px capsule with an optional 8px leading check.
struct ChipVisual {
    active: bool,
    fill: Color32,
    hover_fill: Color32,
    border: Color32,
    hover_border: Color32,
    text: Color32,
    check: Option<Color32>,
}

fn paint_check(ui: &Ui, center: egui::Pos2, color: Color32, width: f32) {
    let stroke = Stroke::new(width, color);
    ui.painter().line_segment(
        [
            pos2(center.x - 3.6, center.y + 0.1),
            pos2(center.x - 1.0, center.y + 2.6),
        ],
        stroke,
    );
    ui.painter().line_segment(
        [
            pos2(center.x - 1.0, center.y + 2.6),
            pos2(center.x + 3.8, center.y - 2.8),
        ],
        stroke,
    );
}

fn painted_chip(ui: &mut Ui, text: &str, tooltip: &str, visual: ChipVisual) -> Response {
    let font = if visual.active {
        FontId::new(12.0, theme::semibold_family())
    } else {
        FontId::proportional(12.0)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, visual.text);
    let check_width = visual.check.map_or(0.0, |_| 8.0 + 5.0);
    let width = (10.0 + check_width + galley.size().x + 10.0).ceil();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::click());
    let hovered = response.hovered();
    let fill = if hovered {
        visual.hover_fill
    } else {
        visual.fill
    };
    let border = if hovered {
        visual.hover_border
    } else {
        visual.border
    };
    let radius = CornerRadius::same(13);
    ui.painter().rect_filled(rect, radius, fill);
    ui.painter()
        .rect_stroke(rect, radius, Stroke::new(1.0, border), StrokeKind::Inside);
    let mut text_left = rect.left() + 10.0;
    if let Some(check_color) = visual.check {
        paint_check(ui, pos2(text_left + 4.0, rect.center().y), check_color, 1.4);
        text_left += 8.0 + 5.0;
    }
    ui.painter().galley(
        pos2(text_left, rect.center().y - galley.size().y / 2.0),
        galley,
        visual.text,
    );
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, visual.active, text));
    focus_ring(ui, &response, 13);
    response.on_hover_text(tooltip)
}

/// Fluent capsule chip for neutral boolean toggles (Hide system, Store apps…).
pub fn neutral_toggle_chip(ui: &mut Ui, active: bool, text: &str, tooltip: &str) -> Response {
    let tokens = *theme::tokens(ui);
    painted_chip(
        ui,
        text,
        tooltip,
        ChipVisual {
            active,
            fill: if active {
                tokens.chip_on_bg
            } else {
                Color32::TRANSPARENT
            },
            hover_fill: if active {
                tokens.chip_on_bg
            } else {
                tokens.overlay_hover
            },
            border: if active {
                tokens.chip_on_border
            } else {
                tokens.border
            },
            hover_border: tokens.control_border_hover,
            text: if active {
                tokens.text
            } else {
                tokens.text_muted
            },
            check: active.then_some(tokens.text_muted),
        },
    )
}

/// Toned capsule chip; `chip` keeps the accent tone for legacy callers.
pub fn chip_toned(ui: &mut Ui, active: bool, tone: Tone, text: &str, tooltip: &str) -> Response {
    let tokens = *theme::tokens(ui);
    let colors = if active {
        let (fill, border, text) = if tone == Tone::Neutral {
            (tokens.accent_soft, tokens.accent_border, tokens.accent_text)
        } else {
            pill_colors(&tokens, tone)
        };
        theme::PillColors { fill, border, text }
    } else {
        theme::PillColors {
            fill: Color32::TRANSPARENT,
            border: tokens.border,
            text: tokens.text_muted,
        }
    };
    pill_button(ui, text, colors, active, tooltip)
}

pub fn chip(ui: &mut Ui, selected: bool, text: &str, tooltip: &str) -> Response {
    chip_toned(ui, selected, Tone::Accent, text, tooltip)
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilterBarOutput {
    pub dismissed: Option<usize>,
    pub clear_all: bool,
}

/// Pinned, dismissible summary of every active filter. Rendered above the
/// table so it stays visible when the sidebar is collapsed or scrolled away.
pub fn active_filter_bar(ui: &mut Ui, labels: &[String]) -> FilterBarOutput {
    if labels.is_empty() {
        return FilterBarOutput::default();
    }
    let tokens = *theme::tokens(ui);
    let mut output = FilterBarOutput::default();
    egui::Frame::new()
        .fill(tokens.surface_subtle)
        .stroke(Stroke::new(1.0, tokens.border))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                ui.label(
                    RichText::new("Active filters")
                        .size(11.0)
                        .strong()
                        .color(tokens.text_muted),
                );
                let colors = theme::PillColors {
                    fill: tokens.accent_soft,
                    border: tokens.accent_border,
                    text: tokens.accent_text,
                };
                for (index, label) in labels.iter().enumerate() {
                    if pill_button(
                        ui,
                        &format!("{label}  ×"),
                        colors,
                        false,
                        &format!("Remove filter: {label}"),
                    )
                    .clicked()
                    {
                        output.dismissed = Some(index);
                    }
                }
                if ghost_button(ui, "Clear all")
                    .on_hover_text("Clear every active filter")
                    .clicked()
                {
                    output.clear_all = true;
                }
            });
        });
    output
}

/// Sunken two-segment track; returns the option the user picked this frame.
pub fn segmented_toggle<T: PartialEq + Copy>(
    ui: &mut Ui,
    current: T,
    options: &[(T, &str, &str)],
) -> Option<T> {
    let tokens = *theme::tokens(ui);
    let mut picked = None;
    Frame::new()
        .fill(tokens.sunken)
        .stroke(Stroke::new(1.0, tokens.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (value, label, tooltip) in options {
                    let active = *value == current;
                    let response = ui
                        .scope(|ui| {
                            let widgets = &mut ui.style_mut().visuals.widgets;
                            for state in [
                                &mut widgets.noninteractive,
                                &mut widgets.inactive,
                                &mut widgets.hovered,
                                &mut widgets.active,
                            ] {
                                state.weak_bg_fill = if active {
                                    tokens.raised
                                } else {
                                    Color32::TRANSPARENT
                                };
                                state.bg_stroke = if active {
                                    Stroke::new(1.0, tokens.border)
                                } else {
                                    Stroke::NONE
                                };
                                state.corner_radius = CornerRadius::same(4);
                            }
                            widgets.hovered.weak_bg_fill = if active {
                                tokens.raised
                            } else {
                                tokens.overlay_hover
                            };
                            widgets.active.weak_bg_fill = tokens.pressed;
                            ui.spacing_mut().button_padding = Vec2::new(10.0, 0.0);
                            let text = if active {
                                theme::semibold(*label, 11.5).color(tokens.text)
                            } else {
                                RichText::new(*label).size(11.5).color(tokens.text_muted)
                            };
                            ui.add(
                                egui::Button::new(text)
                                    .frame(true)
                                    .corner_radius(CornerRadius::same(4))
                                    .min_size(Vec2::new(0.0, 22.0)),
                            )
                        })
                        .inner;
                    focus_ring(ui, &response, 4);
                    if response.on_hover_text(*tooltip).clicked() {
                        picked = Some(*value);
                    }
                }
            });
        });
    picked
}

/// Small tone dot with a text label; status is never dot-only.
pub fn status_dot_label(
    ui: &mut Ui,
    dot_color: Color32,
    text: &str,
    text_color: Color32,
    tooltip: &str,
) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 3.0, dot_color);
        ui.label(RichText::new(text).size(11.5).color(text_color));
    })
    .response
    .on_hover_text(tooltip);
}

/// 16px Fluent checkbox with an explicit indeterminate state.
///
/// Painted rather than themed so the box keeps a 4px radius, a 1.25px control
/// outline and a crisp vector checkmark in both themes.
pub fn fluent_checkbox(
    ui: &mut Ui,
    checked: bool,
    indeterminate: bool,
    access_label: &str,
) -> Response {
    let (_, response) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
    paint_checkbox(ui, response, checked, indeterminate, access_label)
}

fn paint_checkbox(
    ui: &Ui,
    response: Response,
    checked: bool,
    indeterminate: bool,
    access_label: &str,
) -> Response {
    let rect = response.rect;
    let tokens = *theme::tokens(ui);
    let enabled = ui.is_enabled();
    let hovered = enabled && response.hovered();
    let active = enabled && response.is_pointer_button_down_on();
    let radius = CornerRadius::same(4);
    let marked = checked || indeterminate;
    if marked {
        let fill = if !enabled {
            tokens.text_faint
        } else if active {
            tokens.accent_pressed
        } else if hovered {
            tokens.accent_hover
        } else {
            tokens.accent
        };
        ui.painter().rect_filled(rect, radius, fill);
    } else {
        let fill = if !enabled {
            tokens.surface_subtle
        } else if active {
            tokens.pressed
        } else if hovered {
            tokens.hover
        } else {
            tokens.surface
        };
        let border = if !enabled {
            tokens.border
        } else if hovered || active {
            tokens.control_border_hover
        } else {
            tokens.control_border
        };
        ui.painter().rect_filled(rect, radius, fill);
        ui.painter()
            .rect_stroke(rect, radius, Stroke::new(1.25, border), StrokeKind::Inside);
    }
    let mark_color = if enabled {
        Color32::WHITE
    } else {
        tokens.surface
    };
    if checked && !indeterminate {
        paint_check(ui, rect.center(), mark_color, 1.6);
    } else if indeterminate {
        ui.painter().line_segment(
            [
                pos2(rect.center().x - 4.0, rect.center().y),
                pos2(rect.center().x + 4.0, rect.center().y),
            ],
            Stroke::new(1.6, mark_color),
        );
    }
    focus_ring(ui, &response, 4);
    response.widget_info(|| {
        if indeterminate {
            // `selected: None` makes egui emit AccessKit `Toggled::Mixed`.
            let mut info = WidgetInfo::new(WidgetType::Checkbox);
            info.enabled = enabled;
            info.label = (!access_label.is_empty()).then(|| access_label.to_owned());
            info
        } else {
            WidgetInfo::selected(WidgetType::Checkbox, enabled, checked, access_label)
        }
    });
    response
}

/// Fluent checkbox with a clickable label in one row.
///
/// The returned response is the union of the box and the label, so callers can
/// use `.clicked()` for pointer and Space/Enter activation and attach a tooltip
/// to the whole row.
pub fn fluent_checkbox_row(ui: &mut Ui, checked: bool, label: &str, enabled: bool) -> Response {
    let tokens = *theme::tokens(ui);
    ui.horizontal(|ui| {
        let checkbox = if enabled {
            fluent_checkbox(ui, checked, false, label)
        } else {
            ui.add_enabled_ui(false, |ui| fluent_checkbox(ui, checked, false, label))
                .inner
        };
        let color = if enabled {
            tokens.text
        } else {
            tokens.text_faint
        };
        let label_response = ui.add_enabled(
            enabled,
            egui::Label::new(RichText::new(label).size(12.5).color(color)).sense(Sense::click()),
        );
        checkbox.union(label_response)
    })
    .inner
}

/// Widget visuals for a row of secondary buttons, applied to `ui` in place.
///
/// The stateful helpers below wrap their work in `ui.scope`, and a `scope` claims
/// the remaining width of a wrapping row — so a `horizontal_wrapped` row built
/// from them never wraps and its tail is culled past the panel edge. A row that
/// must wrap applies this once and then adds [`row_action_button`]s, which report
/// their true size and therefore wrap.
pub fn secondary_visuals(ui: &mut Ui) {
    let tokens = *theme::tokens(ui);
    // DESIGN.md: the secondary outline is the opaque `control_border` token, which
    // is the one that clears 3:1 on both elevations. A translucent tint of
    // `border` composites to ~1.19:1 and reads as a ghost button.
    let border = tokens.control_border;
    let border_hover = tokens.control_border_hover;
    let widgets = &mut ui.style_mut().visuals.widgets;
    widgets.noninteractive.weak_bg_fill = tokens.sunken;
    widgets.noninteractive.bg_stroke = Stroke::NONE;
    widgets.inactive.weak_bg_fill = tokens.surface;
    widgets.inactive.bg_stroke = Stroke::new(1.0, border);
    widgets.hovered.weak_bg_fill = tokens.hover;
    widgets.hovered.bg_stroke = Stroke::new(1.0, border_hover);
    widgets.active.weak_bg_fill = tokens.pressed;
    widgets.active.bg_stroke = Stroke::new(1.0, border_hover);
}

/// Widget visuals for ghost controls, applied to `ui` in place.
pub fn ghost_visuals(ui: &mut Ui) {
    let tokens = *theme::tokens(ui);
    let widgets = &mut ui.style_mut().visuals.widgets;
    widgets.noninteractive.weak_bg_fill = Color32::TRANSPARENT;
    widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    widgets.hovered.weak_bg_fill = tokens.overlay_hover;
    widgets.active.weak_bg_fill = tokens.overlay_pressed;
    for state in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
    ] {
        state.bg_stroke = Stroke::NONE;
    }
}

/// The shared 28px / radius-6 / padding-10x4 button shape.
fn button_28(text: String, color: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).size(13.0).color(color))
        .frame(true)
        .corner_radius(CornerRadius::same(6))
        .wrap_mode(egui::TextWrapMode::Extend)
        .min_size(egui::vec2(0.0, 28.0))
}

/// Secondary-shaped button that reports its true size to a wrapping row.
pub fn row_action_button(ui: &Ui, text: impl Into<String>, enabled: bool) -> egui::Button<'static> {
    let tokens = theme::tokens(ui);
    let color = if enabled {
        tokens.text
    } else {
        tokens.text_faint
    };
    button_28(text.into(), color)
}

/// Ghost-shaped button that reports its true size to a wrapping row.
pub fn row_ghost_button(ui: &Ui, text: impl Into<String>, enabled: bool) -> egui::Button<'static> {
    let tokens = theme::tokens(ui);
    let color = if enabled {
        tokens.text_muted
    } else {
        tokens.text_faint
    };
    button_28(text.into(), color)
}

pub fn primary_button(ui: &mut Ui, text: impl Into<String>) -> Response {
    let tokens = *theme::tokens(ui);
    let enabled = ui.is_enabled();
    let color = if enabled {
        Color32::WHITE
    } else {
        tokens.text_faint
    };
    let response = ui
        .scope(|ui| {
            let widgets = &mut ui.style_mut().visuals.widgets;
            widgets.noninteractive.weak_bg_fill = tokens.sunken;
            widgets.inactive.weak_bg_fill = if enabled {
                tokens.accent
            } else {
                tokens.sunken
            };
            widgets.hovered.weak_bg_fill = if enabled {
                tokens.accent_hover
            } else {
                tokens.sunken
            };
            widgets.active.weak_bg_fill = if enabled {
                tokens.accent_pressed
            } else {
                tokens.sunken
            };
            for state in [
                &mut widgets.noninteractive,
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
            ] {
                state.bg_stroke = Stroke::NONE;
            }
            ui.add(
                egui::Button::new(RichText::new(text.into()).size(13.0).color(color))
                    .frame(true)
                    .corner_radius(CornerRadius::same(6))
                    .wrap_mode(egui::TextWrapMode::Extend)
                    .min_size(egui::vec2(0.0, 28.0)),
            )
        })
        .inner;
    focus_ring(ui, &response, 6);
    response
}

pub fn secondary_button(ui: &mut Ui, text: impl Into<String>) -> Response {
    let tokens = *theme::tokens(ui);
    let enabled = ui.is_enabled();
    let color = if enabled {
        tokens.text
    } else {
        tokens.text_faint
    };
    let text = text.into();
    let response = ui
        .scope(|ui| {
            secondary_visuals(ui);
            ui.add(button_28(text, color))
        })
        .inner;
    focus_ring(ui, &response, 6);
    response
}

pub fn ghost_button(ui: &mut Ui, text: impl Into<String>) -> Response {
    let tokens = *theme::tokens(ui);
    let color = if ui.is_enabled() {
        tokens.text_muted
    } else {
        tokens.text_faint
    };
    let text = text.into();
    let response = ui
        .scope(|ui| {
            ghost_visuals(ui);
            ui.add(button_28(text, color))
        })
        .inner;
    focus_ring(ui, &response, 6);
    response
}

pub fn danger_button(ui: &mut Ui, text: impl Into<String>) -> Response {
    let tokens = *theme::tokens(ui);
    let enabled = ui.is_enabled();
    let color = if enabled {
        tokens.danger
    } else {
        tokens.text_faint
    };
    let response = ui
        .scope(|ui| {
            let widgets = &mut ui.style_mut().visuals.widgets;
            widgets.noninteractive.weak_bg_fill = tokens.sunken;
            widgets.inactive.weak_bg_fill = if enabled {
                tint(tokens.danger, 28)
            } else {
                tokens.sunken
            };
            // Above 44 the danger label drops under 4.5:1 on the light canvas
            // once the tint composites over it; 28/36/44 is the readable range.
            widgets.hovered.weak_bg_fill = tint(tokens.danger, 36);
            widgets.active.weak_bg_fill = tint(tokens.danger, 44);
            for state in [
                &mut widgets.noninteractive,
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
            ] {
                state.bg_stroke = Stroke::NONE;
            }
            ui.add(
                egui::Button::new(RichText::new(text.into()).size(13.0).color(color))
                    .frame(true)
                    .corner_radius(CornerRadius::same(6))
                    .wrap_mode(egui::TextWrapMode::Extend)
                    .min_size(egui::vec2(0.0, 28.0)),
            )
        })
        .inner;
    focus_ring(ui, &response, 6);
    response
}

pub fn danger_ghost_button(ui: &mut Ui, text: impl Into<String>) -> Response {
    let tokens = *theme::tokens(ui);
    let enabled = ui.is_enabled();
    let response = ui
        .scope(|ui| {
            let visuals = &mut ui.style_mut().visuals;
            visuals.override_text_color = (!enabled).then_some(tokens.text_faint);
            let widgets = &mut visuals.widgets;
            widgets.noninteractive.weak_bg_fill = Color32::TRANSPARENT;
            widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            widgets.hovered.weak_bg_fill = tint(tokens.danger, 22);
            widgets.active.weak_bg_fill = tint(tokens.danger, 26);
            if enabled {
                widgets.noninteractive.fg_stroke = Stroke::new(1.0, tokens.text_muted);
                widgets.inactive.fg_stroke = Stroke::new(1.0, tokens.text_muted);
                widgets.hovered.fg_stroke = Stroke::new(1.0, tokens.danger);
                widgets.active.fg_stroke = Stroke::new(1.0, tokens.danger);
            }
            for state in [
                &mut widgets.noninteractive,
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
            ] {
                state.bg_stroke = Stroke::NONE;
            }
            ui.add(
                egui::Button::new(RichText::new(text.into()).size(13.0))
                    .frame(true)
                    .corner_radius(CornerRadius::same(6))
                    .wrap_mode(egui::TextWrapMode::Extend)
                    .min_size(egui::vec2(0.0, 28.0)),
            )
        })
        .inner;
    focus_ring(ui, &response, 6);
    response
}

/// Opaque 1px structural hairline across the available width.
///
/// `ui.separator()` paints with the theme's non-interactive stroke, which is
/// translucent; DESIGN.md requires opaque `tokens.divider`/`tokens.border` for
/// every structural line, so separators inside cards and modals use this instead.
pub fn hairline(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, color);
}

pub fn card_frame(ui: &Ui) -> Frame {
    let tokens = theme::tokens(ui);
    Frame::new()
        .fill(tokens.surface)
        .stroke(Stroke::new(1.0, tokens.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(12))
}

pub fn section_title(ui: &mut Ui, text: &str) {
    ui.label(theme::semibold(text, 13.0));
}

pub fn notice(ui: &mut Ui, tone: Tone, text: &str) {
    let color = tone_color(ui, tone);
    Frame::new()
        .fill(tone_soft(ui, tone))
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            let mut job = egui::text::LayoutJob::simple(
                text.to_owned(),
                FontId::proportional(12.0),
                color,
                ui.available_width(),
            );
            // Paths and other clipboard values can be one long unbroken token.
            job.wrap.break_anywhere = true;
            ui.add(egui::Label::new(job));
        });
}

pub fn certificate_tone(status: rbu_core::CertificateStatus) -> Tone {
    use rbu_core::CertificateStatus;
    match status {
        CertificateStatus::Valid => Tone::Success,
        CertificateStatus::Invalid => Tone::Danger,
        CertificateStatus::Unsigned => Tone::Warning,
        CertificateStatus::Unchecked => Tone::Neutral,
    }
}

pub fn quiet_tone(support: rbu_core::QuietSupport) -> Tone {
    use rbu_core::QuietSupport;
    match support {
        QuietSupport::Supported => Tone::Success,
        QuietSupport::Uncertain => Tone::Warning,
        QuietSupport::Unsupported => Tone::Danger,
        QuietSupport::Unknown => Tone::Neutral,
    }
}

pub fn status_tone(status: QueueItemStatus) -> Tone {
    match status {
        QueueItemStatus::Succeeded | QueueItemStatus::DryRun => Tone::Success,
        QueueItemStatus::RebootRequired => Tone::Warning,
        QueueItemStatus::Failed | QueueItemStatus::TimedOut => Tone::Danger,
        QueueItemStatus::Skipped | QueueItemStatus::Cancelled | QueueItemStatus::Pending => {
            Tone::Neutral
        }
        QueueItemStatus::Running => Tone::Accent,
    }
}

pub fn status_label(status: QueueItemStatus) -> &'static str {
    match status {
        QueueItemStatus::Pending => "Pending",
        QueueItemStatus::Running => "Running",
        QueueItemStatus::Succeeded => "Succeeded",
        QueueItemStatus::RebootRequired => "Reboot required",
        QueueItemStatus::Failed => "Failed",
        QueueItemStatus::TimedOut => "Timed out",
        QueueItemStatus::Skipped => "Skipped",
        QueueItemStatus::DryRun => "Dry run",
        QueueItemStatus::Cancelled => "Cancelled",
    }
}

pub fn confidence_tone(confidence: ConfidenceLevel) -> Tone {
    match confidence {
        ConfidenceLevel::VeryGood => Tone::Success,
        ConfidenceLevel::Good => Tone::Accent,
        ConfidenceLevel::Questionable => Tone::Warning,
        ConfidenceLevel::Bad => Tone::Danger,
    }
}

pub fn cleanup_status_tone(status: CleanupStatus) -> Tone {
    match status {
        CleanupStatus::Cleaned | CleanupStatus::Recycled => Tone::Success,
        CleanupStatus::ScheduledOnReboot => Tone::Warning,
        CleanupStatus::Failed => Tone::Danger,
        CleanupStatus::Skipped | CleanupStatus::DryRun => Tone::Neutral,
    }
}

pub fn cleanup_status_label(status: CleanupStatus) -> &'static str {
    match status {
        CleanupStatus::Cleaned => "Deleted",
        CleanupStatus::Recycled => "Recycled",
        CleanupStatus::ScheduledOnReboot => "Scheduled for reboot",
        CleanupStatus::Skipped => "Skipped",
        CleanupStatus::Failed => "Failed",
        CleanupStatus::DryRun => "Dry run",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{paint, THEMES};

    /// Widths of the painted strokes in `color`, so a test can prove a ring or a
    /// hairline actually reached the screen instead of trusting the call site.
    fn stroke_widths(shapes: &[egui::epaint::ClippedShape], color: Color32) -> Vec<f32> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if rect.stroke.color == color => Some(rect.stroke.width),
                _ => None,
            })
            .collect()
    }

    fn fills(shapes: &[egui::epaint::ClippedShape]) -> Vec<(Color32, Color32, f32)> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) => Some((rect.fill, rect.stroke.color, rect.stroke.width)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn focused_controls_paint_the_shared_ring() {
        for theme in THEMES {
            let dark = theme == crate::state::settings::ThemeSetting::Dark;
            let focus = theme::tokens_for(dark).focus;
            // Each control is painted alone: egui keeps one focused widget.
            let chip = paint(600.0, 200.0, theme, |ui| {
                let response = neutral_toggle_chip(ui, false, "Store apps", "tip");
                response.request_focus();
            });
            assert!(
                stroke_widths(&chip, focus)
                    .iter()
                    .any(|width| *width >= 1.5),
                "{theme:?}: the focused chip painted no 1.5px focus ring"
            );

            let button = paint(600.0, 200.0, theme, |ui| {
                let response = secondary_button(ui, "Rescan");
                response.request_focus();
            });
            assert!(
                stroke_widths(&button, focus)
                    .iter()
                    .any(|width| *width >= 1.5),
                "{theme:?}: the focused button painted no 1.5px focus ring"
            );
        }
    }

    #[test]
    fn secondary_buttons_use_the_opaque_control_outline() {
        for theme in THEMES {
            let dark = theme == crate::state::settings::ThemeSetting::Dark;
            let tokens = theme::tokens_for(dark);
            let shapes = paint(600.0, 200.0, theme, |ui| {
                secondary_button(ui, "Rescan");
            });
            assert!(
                fills(&shapes)
                    .iter()
                    .any(|(fill, stroke, width)| *fill == tokens.surface
                        && *stroke == tokens.control_border
                        && (*width - 1.0).abs() < f32::EPSILON),
                "{theme:?}: the secondary button has no opaque control_border hairline"
            );
        }
    }

    #[test]
    fn active_toned_chips_match_table_pill_triplets_in_both_themes() {
        for theme in THEMES {
            let dark = theme == crate::state::settings::ThemeSetting::Dark;
            let tokens = theme::tokens_for(dark);
            let cases = [
                (
                    Tone::Danger,
                    "Invalid uninstallers",
                    theme::PillColors {
                        fill: tokens.badge_invalid_bg,
                        border: tokens.badge_invalid_border,
                        text: tokens.badge_invalid_fg,
                    },
                ),
                (
                    Tone::Warning,
                    "Unsigned",
                    theme::PillColors {
                        fill: tokens.badge_unsigned_bg,
                        border: tokens.badge_unsigned_border,
                        text: tokens.badge_unsigned_fg,
                    },
                ),
                (
                    Tone::Accent,
                    "Protected",
                    theme::PillColors {
                        fill: tokens.badge_protected_bg,
                        border: tokens.badge_protected_border,
                        text: tokens.badge_protected_fg,
                    },
                ),
            ];
            for (tone, label, expected) in cases {
                let chips = paint(600.0, 200.0, theme, |ui| {
                    chip_toned(ui, true, tone, label, "tip");
                });
                let pills = paint(600.0, 200.0, theme, |ui| {
                    table_pill(ui, label, tone, "tip");
                });
                for shapes in [&chips, &pills] {
                    let text_rect = shapes
                        .iter()
                        .find_map(|clipped| match &clipped.shape {
                            egui::Shape::Text(text) if text.galley.text() == label => {
                                Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                            }
                            _ => None,
                        })
                        .expect("pill label");
                    let rect = shapes
                        .iter()
                        .find_map(|clipped| match &clipped.shape {
                            egui::Shape::Rect(rect)
                                if rect.fill == expected.fill
                                    && rect.corner_radius.nw == 9
                                    && (rect.rect.height() - 20.0).abs() < 0.1
                                    && rect.rect.contains(text_rect.center()) =>
                            {
                                Some(rect.rect)
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| {
                            panic!("{theme:?}: {label} does not use its badge fill")
                        });
                    assert!(
                        shapes.iter().any(|clipped| match &clipped.shape {
                            egui::Shape::Rect(outer) => {
                                outer.rect == rect
                                    && outer.stroke.width == 1.0
                                    && outer.stroke.color == expected.border
                            }
                            _ => false,
                        }),
                        "{theme:?}: {label} does not use its 1px badge border"
                    );
                    let runs = crate::test_support::text_runs(shapes, label);
                    assert!(
                        runs.iter().any(|run| run.is_exactly(expected.text)),
                        "{theme:?}: {label} text is not {:?}",
                        expected.text
                    );
                }
            }
        }
    }

    fn checkbox_fill(shapes: &[egui::epaint::ClippedShape], fill: Color32) -> bool {
        shapes.iter().any(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) => {
                (rect.rect.width() - 16.0).abs() < 0.01
                    && (rect.rect.height() - 16.0).abs() < 0.01
                    && rect.fill == fill
            }
            _ => false,
        })
    }

    fn checkbox_outline(shapes: &[egui::epaint::ClippedShape], color: Color32) -> bool {
        shapes.iter().any(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) => {
                (rect.rect.width() - 16.0).abs() < 0.01
                    && (rect.rect.height() - 16.0).abs() < 0.01
                    && rect.stroke.color == color
            }
            _ => false,
        })
    }

    #[test]
    fn fluent_checkbox_renders_all_states_in_both_themes() {
        for theme in THEMES {
            let dark = theme == crate::state::settings::ThemeSetting::Dark;
            let tokens = theme::tokens_for(dark);

            let checked = paint(160.0, 80.0, theme, |ui| {
                let response = fluent_checkbox(ui, true, false, "Checked");
                assert!(response.enabled());
            });
            assert!(
                checkbox_fill(&checked, tokens.accent),
                "{theme:?}: checked box must paint the Fluent accent fill"
            );
            let check_strokes = checked
                .iter()
                .filter(|clipped| {
                    matches!(
                        &clipped.shape,
                        egui::Shape::LineSegment { stroke, .. }
                            if stroke.color == Color32::WHITE && (stroke.width - 1.6).abs() < 0.01
                    )
                })
                .count();
            assert!(
                check_strokes >= 2,
                "{theme:?}: checked box must paint the white vector checkmark"
            );

            let unchecked = paint(160.0, 80.0, theme, |ui| {
                let _ = fluent_checkbox(ui, false, false, "Unchecked");
            });
            assert!(
                checkbox_fill(&unchecked, tokens.surface)
                    && checkbox_outline(&unchecked, tokens.control_border),
                "{theme:?}: unchecked box must use the surface fill and control outline"
            );

            let mixed = paint(160.0, 80.0, theme, |ui| {
                let _ = fluent_checkbox(ui, false, true, "Partially selected");
            });
            assert!(
                checkbox_fill(&mixed, tokens.accent),
                "{theme:?}: indeterminate box must keep the accent fill"
            );
            assert!(
                mixed.iter().any(|clipped| matches!(
                    &clipped.shape,
                    egui::Shape::LineSegment { stroke, .. }
                        if stroke.color == Color32::WHITE && (stroke.width - 1.6).abs() < 0.01
                )),
                "{theme:?}: indeterminate box must paint the white dash"
            );
        }
    }

    #[test]
    fn disabled_fluent_checkbox_uses_muted_palette_and_shared_focus_ring() {
        for theme in THEMES {
            let dark = theme == crate::state::settings::ThemeSetting::Dark;
            let tokens = theme::tokens_for(dark);
            let disabled = paint(160.0, 80.0, theme, |ui| {
                ui.add_enabled_ui(false, |ui| {
                    let response = fluent_checkbox(ui, true, false, "Disabled");
                    assert!(!response.enabled());
                });
            });
            assert!(
                !checkbox_fill(&disabled, tokens.accent),
                "{theme:?}: disabled checked box must not paint the enabled accent"
            );
            assert!(
                disabled.iter().any(|clipped| matches!(
                    &clipped.shape,
                    egui::Shape::Rect(rect)
                        if (rect.rect.width() - 16.0).abs() < 0.01
                            && (rect.rect.height() - 16.0).abs() < 0.01
                            && rect.fill.a() > 0
                            && rect.fill.a() < 255
                )),
                "{theme:?}: disabled checked box must be painted with the faded muted fill"
            );

            let focused = paint(160.0, 80.0, theme, |ui| {
                let response = fluent_checkbox(ui, false, false, "Focused");
                response.request_focus();
            });
            assert!(
                stroke_widths(&focused, tokens.focus)
                    .iter()
                    .any(|width| *width >= 1.5),
                "{theme:?}: focused checkbox must paint the shared 1.5px focus ring"
            );
        }
    }

    #[test]
    fn selected_filter_chips_paint_a_check_indicator_in_both_themes() {
        for theme in THEMES {
            let dark = theme == crate::state::settings::ThemeSetting::Dark;
            let tokens = theme::tokens_for(dark);
            let shapes = paint(320.0, 80.0, theme, |ui| {
                let _ = chip_toned(ui, true, Tone::Warning, "Unsigned", "tip");
            });
            let check_strokes = shapes
                .iter()
                .filter(|clipped| {
                    matches!(
                        &clipped.shape,
                        egui::Shape::LineSegment { stroke, .. }
                            if stroke.color == tokens.badge_unsigned_fg
                                && (stroke.width - 1.4).abs() < 0.01
                    )
                })
                .count();
            assert!(
                check_strokes >= 2,
                "{theme:?}: active filter chip must paint the vector check indicator"
            );
        }
    }

    #[test]
    fn active_filter_bar_paints_without_clipping_in_both_themes_at_both_viewports() {
        let labels: Vec<String> = [
            "Drive: C:\\",
            "Source: Registry",
            "Unsigned",
            "Invalid uninstallers",
            "Windows features",
            "Tag: Safe",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        for theme in THEMES {
            for (width, height) in [(1280.0, 800.0), (960.0, 600.0)] {
                let shapes = paint(width, height, theme, |ui| {
                    egui::Frame::new()
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            let output = active_filter_bar(ui, &labels);
                            assert_eq!(output, FilterBarOutput::default());
                        });
                });
                let painted = crate::test_support::texts(&shapes);
                for label in &labels {
                    assert!(
                        painted
                            .iter()
                            .any(|(text, _)| text.starts_with(label.as_str())),
                        "{theme:?} {width}x{height}: missing chip {label:?}"
                    );
                }
                for clipped in &shapes {
                    let egui::Shape::Text(text) = &clipped.shape else {
                        continue;
                    };
                    let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                    assert!(
                        rect.left() >= clipped.clip_rect.left() - 0.5
                            && rect.right() <= clipped.clip_rect.right() + 0.5
                            && rect.top() >= clipped.clip_rect.top() - 0.5
                            && rect.bottom() <= clipped.clip_rect.bottom() + 0.5,
                        "{theme:?} {width}x{height}: active filter bar clipped {:?}",
                        text.galley.text()
                    );
                }
            }
        }
    }
}

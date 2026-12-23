//! Fluent "Selected Apps" viewer popover: anchors to the action-bar pill or
//! status-bar selection segment, lists every selected app (including off-filter
//! ones), and owns the session-only `Show selected only` toggle.

use std::sync::mpsc::Sender;

use egui::{
    pos2, Align, Area, Color32, Context, CornerRadius, FontId, Frame, Id, Key, Label, Layout,
    Margin, Modifiers, Order, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, Vec2, WidgetInfo, WidgetType,
};
use rbu_core::AppEntry;

use crate::state::view_model::{format_size, AppListModel};
use crate::theme;
use crate::ui::{app_icon, fluent_checkbox, focus_ring, ghost_button, hairline};
use crate::worker::icons::{IconCache, IconRequest};

pub const POPOVER_WIDTH: f32 = 340.0;
/// Position budget for placing the whole popover above/below its anchor.
pub const POPOVER_MAX_HEIGHT: f32 = 320.0;
const LIST_MAX_HEIGHT: f32 = 190.0;
const ROW_HEIGHT: f32 = 30.0;
const ICON_SIZE: f32 = 18.0;
const SIZE_COLUMN_WIDTH: f32 = 64.0;
const FILTERED_BADGE_WIDTH: f32 = 50.0;
const REMOVE_BUTTON_WIDTH: f32 = 24.0;
const INNER_PADDING: f32 = 12.0;

#[derive(Default)]
pub struct SelectedPopoverState {
    open: bool,
    anchor: Option<Rect>,
}

impl SelectedPopoverState {
    pub fn toggle(&mut self, anchor: Rect) {
        if self.open {
            self.close();
        } else {
            self.open_at(anchor);
        }
    }

    pub fn open_at(&mut self, anchor: Rect) {
        self.open = true;
        self.anchor = Some(anchor);
    }

    pub fn close(&mut self) {
        self.open = false;
        self.anchor = None;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectedPopoverAction {
    Focus(String),
    Deselect(String),
    ClearAll,
    SetSelectedOnly(bool),
}

/// Draw the popover when open. Returns at most one action to apply to the app.
pub fn show(
    ctx: &Context,
    state: &mut SelectedPopoverState,
    model: &AppListModel,
    icons: &mut IconCache,
    requests: &Sender<IconRequest>,
) -> Option<SelectedPopoverAction> {
    if !state.open {
        return None;
    }
    if model.selected.is_empty() {
        state.close();
        return None;
    }
    if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
        state.close();
        return None;
    }
    let Some(anchor) = state.anchor else {
        state.close();
        return None;
    };

    let screen = ctx.content_rect();
    let width = POPOVER_WIDTH.min((screen.width() - 16.0).max(0.0));
    let min_x = screen.left() + 8.0;
    let max_x = (screen.right() - width - 8.0).max(min_x);
    let x = anchor.left().clamp(min_x, max_x);
    let below = anchor.bottom() + 6.0;
    let y = if below + POPOVER_MAX_HEIGHT <= screen.bottom() - 8.0 {
        below
    } else {
        (anchor.top() - 6.0 - POPOVER_MAX_HEIGHT).max(screen.top() + 8.0)
    };
    // The frame's 1px stroke sits outside the inner width, so reserve it here
    // to keep the painted surface at the documented 340px.
    let content_width = (width - INNER_PADDING * 2.0 - 2.0).max(0.0);
    let mut action = None;

    let area = Area::new(Id::new("rbu-selected-apps-popover"))
        .order(Order::Foreground)
        .fixed_pos(Pos2::new(x, y))
        .constrain_to(screen.shrink(8.0))
        .show(ctx, |ui| {
            let tokens = *theme::tokens(ui);
            let frame = Frame::new()
                .fill(tokens.raised)
                .stroke(Stroke::new(1.0, tokens.hairline))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(INNER_PADDING as i8));
            frame
                .show(ui, |ui| {
                    ui.set_width(content_width);
                    ui.style_mut().interaction.selectable_labels = false;
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                    let count = model.selected_count();
                    let total = model.selected_size_bytes();
                    ui.horizontal(|ui| {
                        ui.set_min_width(content_width);
                        ui.label(
                            theme::semibold(format!("Selected apps ({count})"), 13.0)
                                .color(tokens.text),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(format!("{} on disk", format_size(Some(total))))
                                .size(11.0)
                                .color(tokens.text_muted),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ghost_button(ui, "Clear all")
                                .on_hover_text(
                                    "Clear every selected app, including off-filter apps",
                                )
                                .clicked()
                            {
                                action = Some(SelectedPopoverAction::ClearAll);
                            }
                        });
                    });
                    ui.add_space(4.0);
                    hairline(ui, tokens.hairline);
                    ui.add_space(4.0);
                    ScrollArea::vertical()
                        .id_salt("rbu-selected-apps-list")
                        .max_height(LIST_MAX_HEIGHT)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.set_width(content_width);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            for app in model.selected_entries() {
                                if let Some(row_action) =
                                    selected_row(ui, app, model, icons, requests)
                                {
                                    action = Some(row_action);
                                }
                            }
                        });
                    ui.add_space(4.0);
                    hairline(ui, tokens.hairline);
                    ui.add_space(4.0);
                    footer(ui, model, &tokens, content_width, &mut action);
                })
                .inner
        });

    if ctx.input(|input| input.pointer.any_click()) {
        if let Some(pos) = ctx.input(|input| input.pointer.interact_pos()) {
            if !area.response.rect.contains(pos)
                && !state.anchor.is_some_and(|anchor| anchor.contains(pos))
            {
                state.close();
                return None;
            }
        }
    }
    if matches!(
        action,
        Some(SelectedPopoverAction::Focus(_)) | Some(SelectedPopoverAction::ClearAll)
    ) {
        state.close();
    }
    action
}

fn footer(
    ui: &mut Ui,
    model: &AppListModel,
    tokens: &theme::Tokens,
    content_width: f32,
    action: &mut Option<SelectedPopoverAction>,
) {
    let checked = model.selected_only;
    let fill = if checked {
        tokens.accent_soft
    } else {
        Color32::TRANSPARENT
    };
    Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(4, 2))
        .show(ui, |ui| {
            ui.set_min_width((content_width - 8.0).max(0.0));
            ui.horizontal(|ui| {
                let checkbox = fluent_checkbox(ui, checked, false, "Show selected only");
                let text_color = if checked {
                    tokens.accent_text
                } else {
                    tokens.text
                };
                let label = ui.add(
                    egui::Button::new(
                        RichText::new("Show selected only")
                            .size(12.0)
                            .color(text_color),
                    )
                    .frame(false)
                    .min_size(Vec2::new(0.0, 24.0)),
                );
                focus_ring(ui, &label, 4);
                let clicked = checkbox.clicked() || label.clicked();
                let _ = checkbox.union(label).on_hover_text(if checked {
                    "Showing only selected apps · click to show all apps"
                } else {
                    "Show only selected apps for this session"
                });
                if clicked {
                    *action = Some(SelectedPopoverAction::SetSelectedOnly(!checked));
                }
            });
        });
}

fn selected_row(
    ui: &mut Ui,
    app: &AppEntry,
    model: &AppListModel,
    icons: &mut IconCache,
    requests: &Sender<IconRequest>,
) -> Option<SelectedPopoverAction> {
    let tokens = *theme::tokens(ui);
    let row_width = ui.available_width();
    let main_width = (row_width - REMOVE_BUTTON_WIDTH - 4.0).max(0.0);
    let mut action = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(main_width, ROW_HEIGHT), Sense::click());
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(5), tokens.hover);
        }

        let filtered = model.is_filtered_out(&app.id);
        let badge_width = if filtered { FILTERED_BADGE_WIDTH } else { 0.0 };
        let inner_width = (main_width - 12.0).max(0.0);
        let name_width = (inner_width
            - ICON_SIZE
            - 6.0
            - SIZE_COLUMN_WIDTH
            - 6.0
            - if filtered { badge_width + 6.0 } else { 0.0 })
        .max(16.0);
        let inner_rect = rect.shrink2(Vec2::new(6.0, 4.0));
        let mut row_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(inner_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        row_ui.spacing_mut().item_spacing.x = 6.0;
        app_icon(&mut row_ui, app, ICON_SIZE, icons, requests);
        row_ui
            .allocate_ui_with_layout(
                Vec2::new(name_width, 20.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    // Fixed name slot: a short name must not pull the size
                    // column and × button left.
                    ui.set_min_width(name_width);
                    ui.add(
                        Label::new(
                            RichText::new(&app.display_name)
                                .size(12.0)
                                .color(tokens.text),
                        )
                        .truncate(),
                    );
                },
            )
            .response
            .on_hover_text(&app.display_name);
        if filtered {
            filtered_badge(&mut row_ui, badge_width);
        }
        // Fixed-width, right-pinned size slot: every row's size ends on the
        // same right edge regardless of the name column's content width.
        let (size_rect, size_response) =
            row_ui.allocate_exact_size(Vec2::new(SIZE_COLUMN_WIDTH, 20.0), Sense::hover());
        let size_text = format_size(app.footprint_bytes());
        let size_tooltip = if app.disk_usage.is_some() {
            format!("{size_text} private disk use including matched data")
        } else {
            format!("{size_text} estimated size")
        };
        let size_galley =
            row_ui
                .painter()
                .layout_no_wrap(size_text, FontId::monospace(10.5), tokens.text_muted);
        let size_pos = pos2(
            size_rect.right() - size_galley.size().x,
            size_rect.center().y - size_galley.size().y / 2.0,
        );
        row_ui
            .painter()
            .galley(size_pos, size_galley, tokens.text_muted);
        size_response.on_hover_text(size_tooltip);

        focus_ring(ui, &response, 5);
        response.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Button,
                true,
                format!("Focus {} in Inspector", app.display_name),
            )
        });
        let response =
            response.on_hover_text(format!("Show {} in the Inspector", app.display_name));
        if response.clicked() {
            action = Some(SelectedPopoverAction::Focus(app.id.clone()));
        }
        if remove_button(ui, &app.display_name).clicked() {
            action = Some(SelectedPopoverAction::Deselect(app.id.clone()));
        }
    });
    action
}

fn filtered_badge(ui: &mut Ui, width: f32) {
    let tokens = *theme::tokens(ui);
    let galley = ui.painter().layout_no_wrap(
        "Filtered".to_owned(),
        FontId::new(10.0, theme::semibold_family()),
        tokens.text_muted,
    );
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 16.0), Sense::hover());
    let radius = CornerRadius::same(4);
    ui.painter().rect_filled(rect, radius, tokens.sunken);
    ui.painter().rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, tokens.hairline),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        tokens.text_muted,
    );
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, "Filtered"));
    response.on_hover_text("Hidden by the current search or filters");
}

fn remove_button(ui: &mut Ui, app_name: &str) -> egui::Response {
    let tokens = *theme::tokens(ui);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(REMOVE_BUTTON_WIDTH, ROW_HEIGHT), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(5), tokens.overlay_hover);
    }
    let color = if response.hovered() {
        tokens.danger
    } else {
        tokens.text_muted
    };
    let galley = ui
        .painter()
        .layout_no_wrap("×".to_owned(), FontId::proportional(15.0), color);
    ui.painter().galley(
        pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
    focus_ring(ui, &response, 5);
    response.widget_info(|| {
        WidgetInfo::labeled(WidgetType::Button, true, format!("Deselect {app_name}"))
    });
    response.on_hover_text(format!("Deselect {app_name}"))
}

#[cfg(test)]
mod tests {
    use super::{show, SelectedPopoverAction, SelectedPopoverState, POPOVER_WIDTH};
    use crate::state::settings::ThemeSetting;
    use crate::state::view_model::AppListModel;
    use crate::test_support::THEMES;
    use crate::theme;
    use crate::worker::icons::{IconCache, IconRequest};
    use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
    use rbu_core::{AppEntry, AppSource};
    use std::sync::mpsc;

    fn app(id: &str, name: &str, size: u64) -> AppEntry {
        let mut entry = AppEntry::new(id, name, AppSource::Registry);
        entry.estimated_size_bytes = Some(size);
        entry
    }

    fn model() -> AppListModel {
        let mut model = AppListModel::default();
        model.set_apps(vec![
            app("Alpha", "Alpha", 1_024),
            app("Beta", "Beta", 3_072),
            app("Gamma", "Gamma", 8_192),
        ]);
        model.toggle_selection("Alpha");
        model.toggle_selection("Beta");
        model
    }

    fn context(theme_setting: ThemeSetting) -> Context {
        let ctx = Context::default();
        theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        theme::apply(&ctx, theme_setting, &mut applied_theme, &mut applied_dark);
        let active = ctx.theme();
        let mut style = (*ctx.style_of(active)).clone();
        style.animation_time = 0.0;
        ctx.set_style_of(active, style);
        ctx
    }

    struct Harness {
        ctx: Context,
        state: SelectedPopoverState,
        model: AppListModel,
        icons: IconCache,
        requests: mpsc::Sender<IconRequest>,
        _requests_rx: mpsc::Receiver<IconRequest>,
    }

    impl Harness {
        fn new(theme_setting: ThemeSetting, model: AppListModel) -> Self {
            let mut state = SelectedPopoverState::default();
            state.open_at(Rect::from_min_size(
                Pos2::new(80.0, 80.0),
                Vec2::new(120.0, 26.0),
            ));
            let (requests, requests_rx) = mpsc::channel();
            let mut harness = Self {
                ctx: context(theme_setting),
                state,
                model,
                icons: IconCache::default(),
                requests,
                _requests_rx: requests_rx,
            };
            // Areas are deliberately invisible on their first frame while egui
            // measures them; warm up so interaction tests see the painted UI.
            let _ = harness.frame(Vec::new());
            harness
        }

        fn frame(
            &mut self,
            events: Vec<Event>,
        ) -> (
            Option<SelectedPopoverAction>,
            Vec<egui::epaint::ClippedShape>,
        ) {
            let Self {
                ctx,
                state,
                model,
                icons,
                requests,
                ..
            } = self;
            let popup_ctx = ctx.clone();
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 480.0))),
                events,
                ..Default::default()
            };
            let mut action = None;
            let full = ctx.run_ui(input, |_ui| {
                action = show(&popup_ctx, state, model, icons, requests);
            });
            (action, flatten_shapes(&full.shapes))
        }

        fn click_at(&mut self, pos: Pos2) -> Option<SelectedPopoverAction> {
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            for events in [
                vec![Event::PointerMoved(pos)],
                vec![button(true)],
                vec![button(false)],
            ] {
                let (action, _) = self.frame(events);
                if action.is_some() {
                    return action;
                }
            }
            None
        }
    }

    fn flatten_shapes(shapes: &[egui::epaint::ClippedShape]) -> Vec<egui::epaint::ClippedShape> {
        fn push_shape(
            shape: &egui::epaint::Shape,
            clip_rect: egui::Rect,
            out: &mut Vec<egui::epaint::ClippedShape>,
        ) {
            match shape {
                egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        push_shape(shape, clip_rect, out);
                    }
                }
                _ => out.push(egui::epaint::ClippedShape {
                    shape: shape.clone(),
                    clip_rect,
                }),
            }
        }
        let mut out = Vec::new();
        for clipped in shapes {
            push_shape(&clipped.shape, clipped.clip_rect, &mut out);
        }
        out
    }

    fn label_positions(shapes: &[egui::epaint::ClippedShape], label: &str) -> Vec<egui::Rect> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == label => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            })
            .collect()
    }

    fn labels(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn popover_uses_raised_surface_and_fits_both_themes() {
        for theme_setting in THEMES {
            let dark = theme_setting == ThemeSetting::Dark;
            let tokens = theme::tokens_for(dark);
            let mut harness = Harness::new(theme_setting, model());
            harness.model.set_search("beta".into());
            let (action, shapes) = harness.frame(Vec::new());
            assert!(action.is_none());
            let text = labels(&shapes);
            for required in [
                "Selected apps (2)",
                "4.0 KB on disk",
                "Clear all",
                "Alpha",
                "Filtered",
                "Show selected only",
            ] {
                assert!(
                    text.iter().any(|label| label == required),
                    "{theme_setting:?}: missing {required:?}: {text:?}"
                );
            }
            let surface = shapes.iter().find_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Rect(rect)
                    if rect.fill == tokens.raised && rect.stroke.color == tokens.hairline =>
                {
                    Some(rect.rect)
                }
                _ => None,
            });
            let surface = surface.unwrap_or_else(|| {
                panic!("{theme_setting:?}: popover must paint raised surface + hairline")
            });
            assert!(
                (surface.width() - POPOVER_WIDTH).abs() <= 1.0,
                "{theme_setting:?}: popover width should be about {POPOVER_WIDTH}px: {surface:?}"
            );
            let bounds = shapes
                .iter()
                .map(|clipped| clipped.shape.visual_bounding_rect())
                .fold(Rect::NOTHING, |acc, rect| acc.union(rect));
            assert!(
                bounds.left() >= -0.5
                    && bounds.top() >= -0.5
                    && bounds.right() <= 640.5
                    && bounds.bottom() <= 480.5,
                "{theme_setting:?}: popover escaped the viewport: {bounds:?}"
            );
        }
    }

    #[test]
    fn deselect_x_and_clear_all_emit_actions_and_empty_selection_closes() {
        let mut harness = Harness::new(ThemeSetting::Light, model());
        let (_, shapes) = harness.frame(Vec::new());
        let crosses = label_positions(&shapes, "×");
        assert_eq!(crosses.len(), 2, "one compact × per selected app");
        let action = harness.click_at(crosses[0].center());
        assert_eq!(
            action,
            Some(SelectedPopoverAction::Deselect("Alpha".into()))
        );
        harness.model.deselect("Alpha");
        assert_eq!(harness.model.selected_count(), 1);
        assert!(harness.model.selected.contains("Beta"));
        harness.model.set_selected_only(true);

        let (_, shapes) = harness.frame(Vec::new());
        let clear = label_positions(&shapes, "Clear all");
        let action = harness.click_at(clear[0].center());
        assert_eq!(action, Some(SelectedPopoverAction::ClearAll));
        harness.model.clear_selection();
        assert!(!harness.model.selected_only);
        assert_eq!(harness.model.visible_count(), 3);
        let (action, _) = harness.frame(Vec::new());
        assert!(action.is_none());
        assert!(
            !harness.state.is_open(),
            "zero selection closes the popover"
        );
    }

    #[test]
    fn row_click_focuses_inspector_target() {
        let mut harness = Harness::new(ThemeSetting::Light, model());
        let (_, shapes) = harness.frame(Vec::new());
        let rows = label_positions(&shapes, "Alpha");
        let action = harness.click_at(rows[0].center());
        assert_eq!(action, Some(SelectedPopoverAction::Focus("Alpha".into())));
    }

    #[test]
    fn show_selected_only_toggles_both_directions() {
        let mut harness = Harness::new(ThemeSetting::Light, model());
        let (_, shapes) = harness.frame(Vec::new());
        let toggle = label_positions(&shapes, "Show selected only");
        let action = harness.click_at(toggle[0].center());
        assert_eq!(action, Some(SelectedPopoverAction::SetSelectedOnly(true)));
        harness.model.set_selected_only(true);
        assert!(harness.model.selected_only);
        assert_eq!(harness.model.visible_count(), 2);

        let (_, shapes) = harness.frame(Vec::new());
        let toggle = label_positions(&shapes, "Show selected only");
        let action = harness.click_at(toggle[0].center());
        assert_eq!(action, Some(SelectedPopoverAction::SetSelectedOnly(false)));
        harness.model.set_selected_only(false);
        assert!(!harness.model.selected_only);
        assert_eq!(harness.model.visible_count(), 3);
    }

    #[test]
    fn deselecting_last_app_auto_clears_selected_only() {
        let mut harness = Harness::new(ThemeSetting::Light, model());
        harness.model.set_selected_only(true);
        for expected in [
            SelectedPopoverAction::Deselect("Alpha".into()),
            SelectedPopoverAction::Deselect("Beta".into()),
        ] {
            let (_, shapes) = harness.frame(Vec::new());
            let crosses = label_positions(&shapes, "×");
            let action = harness.click_at(crosses[0].center());
            assert_eq!(action, Some(expected.clone()));
            if let SelectedPopoverAction::Deselect(id) = expected {
                harness.model.deselect(&id);
            }
        }
        assert_eq!(harness.model.selected_count(), 0);
        assert!(!harness.model.selected_only);
        assert_eq!(harness.model.visible_count(), 3);
    }

    #[test]
    fn escape_and_outside_click_close_the_popover() {
        let mut harness = Harness::new(ThemeSetting::Light, model());
        let (action, _) = harness.frame(vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        assert!(action.is_none());
        assert!(!harness.state.is_open());

        let mut harness = Harness::new(ThemeSetting::Light, model());
        let action = harness.click_at(Pos2::new(10.0, 10.0));
        assert!(action.is_none());
        assert!(!harness.state.is_open());
    }

    #[test]
    fn popover_size_column_right_edges_align_across_rows() {
        for theme_setting in THEMES {
            let mut aligned = AppListModel::default();
            let mut short = AppEntry::new("short", "A", AppSource::Registry);
            short.estimated_size_bytes = None;
            let mut medium = AppEntry::new("medium", "Notepad++", AppSource::Registry);
            medium.estimated_size_bytes = Some(16_384);
            let long = app(
                "long",
                "Microsoft Visual C++ 2015-2022 Redistributable (x64)",
                133_800_000,
            );
            aligned.set_apps(vec![short, medium, long]);
            for id in ["short", "medium", "long"] {
                aligned.toggle_selection(id);
            }
            let mut harness = Harness::new(theme_setting, aligned);
            let (_, shapes) = harness.frame(Vec::new());
            let mut rights = Vec::new();
            for label in ["—", "16.0 KB", "127.6 MB"] {
                let positions = label_positions(&shapes, label);
                assert_eq!(
                    positions.len(),
                    1,
                    "{theme_setting:?}: expected one {label:?} size cell"
                );
                rights.push(positions[0].right());
            }
            let max_delta = rights.iter().cloned().fold(f32::MIN, f32::max)
                - rights.iter().cloned().fold(f32::MAX, f32::min);
            assert!(
                max_delta <= 0.5,
                "{theme_setting:?}: size column right edges drift: {rights:?}"
            );
        }
    }
}

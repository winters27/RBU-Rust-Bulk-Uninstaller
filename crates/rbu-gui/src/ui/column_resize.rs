//! Shared column-resize model for the Applications, Hidden, and Startup tables.
//!
//! Fixed columns keep an optional user override in egui temp state; the one
//! flexible column is recomputed from the viewport every frame. A drag changes
//! only the dragged column and borrows or returns slack from that flexible
//! column, so unrelated metadata columns never move or shrink.

use std::collections::BTreeMap;

use egui::{pos2, CursorIcon, Rect, Sense, Ui};

use crate::theme;

const GRAB_ZONE: f32 = 8.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct ColumnSpec {
    pub id: &'static str,
    pub min: f32,
    pub default: f32,
    pub max: f32,
    pub resizable: bool,
    pub flexible: bool,
}

impl ColumnSpec {
    pub(crate) fn fixed(id: &'static str, width: f32) -> Self {
        Self {
            id,
            min: width,
            default: width,
            max: width,
            resizable: false,
            flexible: false,
        }
    }

    pub(crate) fn resizable(id: &'static str, min: f32, default: f32, max: f32) -> Self {
        Self {
            id,
            min,
            default,
            max: max.max(min),
            resizable: true,
            flexible: false,
        }
    }

    pub(crate) fn flexible(id: &'static str, min: f32) -> Self {
        Self {
            id,
            min,
            default: min,
            max: f32::INFINITY,
            resizable: false,
            flexible: true,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct ResizeState {
    widths: BTreeMap<&'static str, f32>,
    drag: Option<DragState>,
}

#[derive(Clone, Debug)]
struct DragState {
    id: &'static str,
    start_width: f32,
    start_pointer_x: f32,
    ceiling: f32,
}

fn state_id(key: &'static str) -> egui::Id {
    egui::Id::new(("rbu-table-column-resize", key))
}

fn read_state(ui: &Ui, key: &'static str) -> ResizeState {
    ui.data(|data| data.get_temp::<ResizeState>(state_id(key)))
        .unwrap_or_default()
}

/// Resolve this frame's widths. User overrides survive viewport changes; the
/// flexible column absorbs all remaining width (or sits at its minimum while
/// the caller auto-hides optional columns that no longer fit).
pub(crate) fn layout(
    ui: &Ui,
    key: &'static str,
    specs: &[ColumnSpec],
    available: f32,
    gap: f32,
) -> Vec<f32> {
    let state = read_state(ui, key);
    let mut widths: Vec<f32> = specs
        .iter()
        .map(|spec| {
            if spec.flexible {
                spec.min
            } else {
                state
                    .widths
                    .get(spec.id)
                    .copied()
                    .unwrap_or(spec.default)
                    .clamp(spec.min, spec.max.max(spec.min))
            }
        })
        .collect();
    let gaps = gap * specs.len().saturating_sub(1) as f32;
    let Some(flex_index) = specs.iter().position(|spec| spec.flexible) else {
        return widths;
    };
    let fixed_sum: f32 = widths
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != flex_index)
        .map(|(_, width)| *width)
        .sum();
    widths[flex_index] = (available - gaps - fixed_sum).max(specs[flex_index].min);
    widths
}

/// Register the 8px grab zones on every resizable column boundary, update the
/// dragged width, and paint the hover/drag guide. Call after the table body has
/// been laid out so the guide sits on top of the rows.
pub(crate) fn dividers(
    ui: &mut Ui,
    key: &'static str,
    table_rect: Rect,
    specs: &[ColumnSpec],
    widths: &[f32],
    gap: f32,
) {
    let tokens = *theme::tokens(ui);
    let id = state_id(key);
    let mut state = read_state(ui, key);
    let primary_down = ui.input(|input| input.pointer.primary_down());
    let flex_index = specs.iter().position(|spec| spec.flexible);
    let flex_slack = flex_index
        .and_then(|index| {
            specs
                .get(index)
                .zip(widths.get(index))
                .map(|(spec, width)| (width - spec.min).max(0.0))
        })
        .unwrap_or(0.0);

    let mut prefix = 0.0;
    let mut hover_guide = None;
    let mut active_guide = None;

    for (index, spec) in specs.iter().enumerate() {
        prefix += widths.get(index).copied().unwrap_or(0.0);
        if !spec.resizable {
            continue;
        }
        let x = if index + 1 == specs.len() {
            table_rect.left() + prefix + gap * index as f32
        } else {
            table_rect.left() + prefix + gap * (index as f32 + 0.5)
        };
        let x = x.clamp(table_rect.left() + 4.0, table_rect.right() - 4.0);
        let grab = Rect::from_min_max(
            pos2(x - GRAB_ZONE * 0.5, table_rect.top()),
            pos2(x + GRAB_ZONE * 0.5, table_rect.bottom()),
        );
        let response = ui.interact(grab, id.with(("divider", spec.id)), Sense::click_and_drag());
        let is_active = state.drag.as_ref().is_some_and(|drag| drag.id == spec.id);

        if response.double_clicked() {
            state.widths.remove(spec.id);
            state.drag = None;
            ui.ctx().request_repaint();
        }

        if response.drag_started() {
            let pointer_x = ui
                .input(|input| input.pointer.press_origin().map(|p| p.x))
                .or_else(|| response.interact_pointer_pos().map(|position| position.x))
                .unwrap_or(x);
            let current = widths
                .get(index)
                .copied()
                .unwrap_or(spec.default)
                .clamp(spec.min, spec.max.max(spec.min));
            let ceiling = spec.max.min(current + flex_slack);
            state.drag = Some(DragState {
                id: spec.id,
                start_width: current,
                start_pointer_x: pointer_x,
                ceiling: ceiling.max(spec.min),
            });
        }

        if response.dragged() {
            if let Some(drag) = state.drag.as_ref().filter(|drag| drag.id == spec.id) {
                let pointer_x = response
                    .interact_pointer_pos()
                    .map(|position| position.x)
                    .or_else(|| ui.input(|input| input.pointer.latest_pos().map(|p| p.x)))
                    .unwrap_or(drag.start_pointer_x);
                let previous_width = widths.get(index).copied().unwrap_or(spec.default);
                let width = (drag.start_width + pointer_x - drag.start_pointer_x)
                    .clamp(spec.min, drag.ceiling);
                state.widths.insert(spec.id, width);
                // Keep the guide on the real column boundary after the width is
                // clamped, even while the pointer keeps moving past a limit.
                let boundary_x = x + (width - previous_width);
                active_guide =
                    Some(boundary_x.clamp(table_rect.left() + 4.0, table_rect.right() - 4.0));
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                ui.ctx().request_repaint();
            }
        }

        if response.drag_stopped() && is_active {
            state.drag = None;
        }
        if response.hovered() && state.drag.is_none() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            hover_guide = Some(x);
        }
    }

    if state.drag.is_some() && primary_down {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    } else if state.drag.is_some() {
        state.drag = None;
    }

    if let Some(guide_x) = active_guide.or(hover_guide) {
        ui.painter().rect_filled(
            Rect::from_min_max(
                pos2(guide_x - 1.0, table_rect.top()),
                pos2(guide_x + 1.0, table_rect.bottom()),
            ),
            0.0,
            tokens.accent,
        );
    }

    ui.data_mut(|data| data.insert_temp(id, state));
}

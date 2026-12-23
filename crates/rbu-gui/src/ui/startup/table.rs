//! Startup table: the virtualized rows, sortable headers, cells, and row actions.

use egui::{FontId, Response};

use super::confirm::copy_item;
use super::*;

/// `Some(reason)` when an entry's Enabled state and row actions are blocked.
/// Machine-wide rows need administrator rights for both the status toggle and
/// the context-menu actions, so the widgets are disabled instead of failing later.
fn edit_block_reason(entry: &StartupEntry, elevated: bool) -> Option<&'static str> {
    (entry.scope == StartupScope::Machine && !elevated).then_some(MACHINE_ELEVATION_REASON)
}

/// Optional startup columns for one table width. Narrowing a width only ever
/// clears flags, so the sets stay strictly nested like the Applications set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Columns {
    app: bool,
    source: bool,
    scope: bool,
    status: bool,
}

impl Columns {
    fn all() -> Self {
        Self {
            app: true,
            source: true,
            scope: true,
            status: true,
        }
    }

    fn min_width(self) -> f32 {
        let mut sum = SELECT_WIDTH + ICON_WIDTH + NAME_MIN + COMMAND_MIN;
        let mut count = 4;
        for (visible, width) in [
            (self.app, APP_MIN),
            (self.source, SOURCE_MIN),
            (self.scope, SCOPE_MIN),
            (self.status, STATUS_MIN),
        ] {
            if visible {
                sum += width;
                count += 1;
            }
        }
        sum + COLUMN_GAP * (count - 1) as f32
    }

    fn mask(self) -> u32 {
        1 | 1 << 1
            | u32::from(self.app) << 2
            | u32::from(self.source) << 3
            | u32::from(self.scope) << 4
            | u32::from(self.status) << 5
    }
}

/// Drop order: the linked app, then Scope, Source, and finally Status. `Name`
/// and `Command` never drop, so they keep the generous room the task asks for.
fn visible_columns(table_width: f32) -> Columns {
    let mut columns = Columns::all();
    if table_width >= columns.min_width() {
        return columns;
    }
    for next in [
        |c: &mut Columns| c.app = false,
        |c: &mut Columns| c.scope = false,
        |c: &mut Columns| c.source = false,
        |c: &mut Columns| c.status = false,
    ] {
        next(&mut columns);
        if table_width >= columns.min_width() {
            break;
        }
    }
    columns
}

/// Per-column upper bounds that keep the adjustable columns inside the
/// table while leaving the remainder column its minimum. The most recent
/// painted widths stand in for the columns the table owns internally.
fn column_caps(available: f32, last: &[f32], mins: &[f32], remainder: usize) -> Vec<f32> {
    let count = mins.len();
    let mut caps = vec![f32::INFINITY; count];
    if last.len() != count || count == 0 || remainder >= count {
        return caps;
    }
    let gaps = COLUMN_GAP * count.saturating_sub(1) as f32;
    let target_fixed = available - gaps - mins[remainder];
    let fixed_sum: f32 = last
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != remainder)
        .map(|(_, width)| *width)
        .sum();
    if fixed_sum <= target_fixed {
        for (index, cap) in caps.iter_mut().enumerate() {
            if index != remainder {
                *cap = (target_fixed - (fixed_sum - last[index])).max(mins[index]);
            }
        }
        return caps;
    }

    // The table shrank. Give back the overflow from the adjustable columns in
    // proportion to the slack each one had, instead of resetting the layout.
    let excess = fixed_sum - target_fixed;
    let total_slack: f32 = (0..count)
        .filter(|index| *index != remainder)
        .map(|index| (last[index] - mins[index]).max(0.0))
        .sum();
    let ratio = if total_slack > 0.0 {
        (excess / total_slack).min(1.0)
    } else {
        1.0
    };
    for (index, cap) in caps.iter_mut().enumerate() {
        if index != remainder {
            let slack = (last[index] - mins[index]).max(0.0);
            *cap = (last[index] - slack * ratio).max(mins[index]);
        }
    }
    caps
}

pub(super) fn table(
    ui: &mut Ui,
    view: TableView<'_>,
    icons: &mut IconCache,
    requests: &Sender<IconRequest>,
    actions: &mut Vec<StartupAction>,
) -> RowOutcome {
    let TableView {
        model,
        indices,
        entries,
        sort,
        busy,
        elevated,
        selection,
        focused,
        scroll_to,
    } = view;
    let owners = model.install_owners();
    let tokens = *theme::tokens(ui);
    let mut outcome = RowOutcome::default();
    let mut header_bottom = None;

    let total = indices.len();
    let selected = selection.count();
    // The selection is pruned to the visible rows on every refresh and filter
    // change, so the count is the on-screen count.
    let all_selected = total > 0 && selected == total;
    let some_selected = selected > 0 && selected < total;
    // Read the modifier once: `ui` is mutably borrowed by the builder below, so
    // the row closures cannot query input themselves.
    let shift_held = ui.input(|input| input.modifiers.shift);

    // Rows are click targets, not text: dragging must never select cell text.
    ui.style_mut().interaction.selectable_labels = false;

    let card = egui::Frame::new()
        .fill(tokens.surface)
        .stroke(egui::Stroke::new(1.0, tokens.border))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::ZERO);
    card.show(ui, |ui| {
        // Flush rows: the 34px cell height is the whole row pitch.
        ui.spacing_mut().item_spacing = Vec2::new(COLUMN_GAP, 0.0);
        ui.visuals_mut().widgets.noninteractive.bg_stroke = egui::Stroke::NONE;
        ui.visuals_mut().selection.stroke = egui::Stroke::new(1.0, tokens.text);
        // Content rect, already 1px inside the card stroke: the header band and
        // every divider stay off the rounded border.
        let table_rect = ui.max_rect();
        let available = ui.available_width();
        let columns = visible_columns(available);
        let ctx = ui.ctx().clone();
        let width_state_id = egui::Id::new(("startup-table-column-widths", columns.mask()));
        let last_widths: Vec<f32> = ui
            .data(|data| data.get_temp::<Vec<f32>>(width_state_id))
            .unwrap_or_default();
        let mut mins = vec![SELECT_WIDTH, ICON_WIDTH, NAME_MIN, COMMAND_MIN];
        for (visible, width) in [
            (columns.app, APP_MIN),
            (columns.source, SOURCE_MIN),
            (columns.scope, SCOPE_MIN),
            (columns.status, STATUS_MIN),
        ] {
            if visible {
                mins.push(width);
            }
        }
        let caps = column_caps(
            available - ui.spacing().scroll.allocated_width(),
            &last_widths,
            &mins,
            2,
        );
        let mut painted_widths = Vec::with_capacity(mins.len());
        let mut column_index = 0;
        // Header band sits inside the card stroke; only its top corners round.
        ui.painter().rect_filled(
            Rect::from_min_size(table_rect.min, Vec2::new(table_rect.width(), HEADER_HEIGHT)),
            egui::CornerRadius {
                nw: 7,
                ne: 7,
                sw: 0,
                se: 0,
            },
            tokens.surface_subtle,
        );

        let scroll_row =
            scroll_to.and_then(|id| indices.iter().position(|index| entries[*index].id == id));
        let mut builder = TableBuilder::new(ui)
            .id_salt(("startup-table", columns.mask()))
            .striped(false)
            .resizable(true)
            .auto_shrink([false, false])
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::exact(SELECT_WIDTH))
            .column(Column::exact(ICON_WIDTH))
            // Name takes the leftover width so App names keep priority; Command
            // is user-resizable but capped at COMMAND_MAX so a long command line
            // can never crush the linked app/name columns.
            .column(
                Column::remainder()
                    .at_least(NAME_MIN)
                    .clip(true)
                    .resizable(false),
            )
            .column(
                Column::initial(COMMAND_MIN)
                    .at_least(COMMAND_MIN)
                    .at_most(caps[3].min(COMMAND_MAX))
                    .clip(true),
            );
        column_index += 4;
        if columns.app {
            builder = builder.column(
                Column::initial(APP_MIN)
                    .at_least(APP_MIN)
                    .at_most(caps[column_index])
                    .clip(true),
            );
            column_index += 1;
        }
        if columns.source {
            builder = builder.column(
                Column::initial(SOURCE_MIN)
                    .at_least(SOURCE_MIN)
                    .at_most(caps[column_index])
                    .clip(true),
            );
            column_index += 1;
        }
        if columns.scope {
            builder = builder.column(
                Column::initial(SCOPE_MIN)
                    .at_least(SCOPE_MIN)
                    .at_most(caps[column_index])
                    .clip(true),
            );
            column_index += 1;
        }
        if columns.status {
            builder = builder.column(
                Column::initial(STATUS_MIN)
                    .at_least(STATUS_MIN)
                    .at_most(caps[column_index])
                    .clip(true),
            );
        }
        // `None` keeps a keyboard step from re-centering the view; only an
        // off-screen row scrolls.
        if let Some(row) = scroll_row {
            builder = builder.scroll_to_row(row, None);
        }
        builder
            .header(HEADER_HEIGHT, |mut header| {
                header.col(|ui| {
                    painted_widths.push(ui.max_rect().width());
                    divider(ui, table_rect, &tokens);
                    pad_checkbox(ui);
                    let label = if all_selected {
                        "Clear selection"
                    } else {
                        "Select all shown startup entries"
                    };
                    if fluent_checkbox(ui, all_selected, some_selected, label).clicked() {
                        if all_selected {
                            outcome.clear_selection = true;
                        } else {
                            outcome.select_all = true;
                        }
                    }
                });
                header.col(|ui| {
                    painted_widths.push(ui.max_rect().width());
                });
                for column in [StartupSortColumn::Name, StartupSortColumn::Command] {
                    header.col(|ui| {
                        painted_widths.push(ui.max_rect().width());
                        if sortable_header(ui, column, sort) {
                            outcome.sort = Some(column);
                        }
                    });
                }
                if columns.app {
                    header.col(|ui| {
                        painted_widths.push(ui.max_rect().width());
                        ui.label(
                            RichText::new("App")
                                .font(egui::FontId::new(11.0, theme::semibold_family()))
                                .color(tokens.text_muted),
                        )
                        .on_hover_text("Application whose install folder contains this command");
                    });
                }
                for column in [StartupSortColumn::Source, StartupSortColumn::Scope] {
                    let visible = match column {
                        StartupSortColumn::Source => columns.source,
                        _ => columns.scope,
                    };
                    if visible {
                        header.col(|ui| {
                            painted_widths.push(ui.max_rect().width());
                            if sortable_header(ui, column, sort) {
                                outcome.sort = Some(column);
                            }
                        });
                    }
                }
                if columns.status {
                    header.col(|ui| {
                        painted_widths.push(ui.max_rect().width());
                        if sortable_header(ui, StartupSortColumn::Enabled, sort) {
                            outcome.sort = Some(StartupSortColumn::Enabled);
                        }
                    });
                }
                header_bottom = Some(header.response().rect.bottom());
                ctx.data_mut(|data| {
                    data.insert_temp(width_state_id, std::mem::take(&mut painted_widths));
                });
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, indices.len(), |mut row| {
                    let entry = &entries[indices[row.index()]];
                    let id = entry.id.as_str();
                    let dim = !entry.enabled;
                    let owner =
                        crate::state::startup::owner_app_id(owners, entry).and_then(|app_id| {
                            model
                                .app(app_id)
                                .map(|app| (app_id, app.display_name.as_str()))
                        });
                    let owner_app = owner.and_then(|(app_id, _)| model.app(app_id));
                    // The focused row renders with the same selection fill the
                    // Applications table uses, so Up/Down has a visible target.
                    row.set_selected(focused == Some(id));

                    row.col(|ui| {
                        divider(ui, table_rect, &tokens);
                        let is_selected = selection.contains(id);
                        if is_selected {
                            // Inset 1px so the accent rail never covers the card
                            // stroke; `accent_text` clears 3:1 in both themes.
                            let rect = ui.max_rect();
                            ui.painter().rect_filled(
                                Rect::from_min_size(
                                    egui::pos2(table_rect.left() + 1.0, rect.top()),
                                    Vec2::new(3.0, rect.height()),
                                ),
                                0.0,
                                tokens.accent_text,
                            );
                        }
                        pad_checkbox(ui);
                        let response =
                            fluent_checkbox(ui, is_selected, false, "Select startup entry");
                        if response.clicked() {
                            outcome.select = Some((id.to_owned(), shift_held));
                        }
                    });
                    row.col(|ui| {
                        startup_icon(ui, entry, owner_app, ICON_SIZE, icons, requests, dim);
                    });
                    row.col(|ui| {
                        // Disabled rows drop weight and colour rather than the
                        // tile, which keeps the row scannable.
                        let text = if dim {
                            RichText::new(&entry.name)
                                .size(12.5)
                                .color(tokens.text_muted)
                        } else {
                            theme::semibold(&entry.name, 12.5)
                        };
                        if let Some(path) = &entry.missing_target {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new("Target missing")
                                        .size(11.0)
                                        .color(tokens.warning),
                                )
                                .on_hover_text(path.display().to_string());
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add(egui::Label::new(text).truncate())
                                        .on_hover_text(&entry.name);
                                });
                            });
                            return;
                        }
                        ui.add(egui::Label::new(text).truncate()).on_hover_ui(|ui| {
                            ui.set_max_width(ui.spacing().tooltip_width);
                            ui.add(egui::Label::new(name_tooltip(
                                entry,
                                owner.map(|(_, name)| name),
                            )));
                        });
                    });
                    row.col(|ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&entry.command)
                                    .font(egui::FontId::monospace(11.5))
                                    .color(tokens.text_muted),
                            )
                            .wrap_mode(egui::TextWrapMode::Truncate),
                        )
                        .on_hover_ui(|ui| {
                            ui.set_max_width(ui.spacing().tooltip_width);
                            ui.add(egui::Label::new(entry.command.as_str()));
                        });
                    });
                    if columns.app {
                        row.col(|ui| match owner {
                            Some((app_id, name)) => {
                                if owner_cell(ui, name, dim) {
                                    outcome.go_to_app = Some(app_id.to_owned());
                                }
                            }
                            None => {
                                ui.label(RichText::new("—").size(12.0).color(tokens.text_faint))
                                    .on_hover_text("No installed app could be matched");
                            }
                        });
                    }
                    if columns.source {
                        row.col(|ui| {
                            ui.label(
                                RichText::new(source_label(entry.source))
                                    .size(12.0)
                                    .color(tokens.text_muted),
                            )
                            .on_hover_text(entry.source.label());
                        });
                    }
                    if columns.scope {
                        row.col(|ui| {
                            ui.label(
                                RichText::new(scope_label(entry.scope))
                                    .size(12.0)
                                    .color(tokens.text_muted),
                            )
                            .on_hover_text(
                                if entry.scope == StartupScope::Machine {
                                    "Applies to every user"
                                } else {
                                    "Applies to this user"
                                },
                            );
                        });
                    }
                    if columns.status {
                        row.col(|ui| {
                            if status_cell(ui, entry, busy, elevated).clicked() {
                                outcome.toggle = Some((id.to_owned(), !entry.enabled));
                            }
                        });
                    }

                    let response = row.response();
                    if response.clicked() {
                        // A Shift+Click anywhere on the row extends the selection
                        // from the anchor, like the Applications table; a plain
                        // click seats the keyboard focus there, so the arrows
                        // continue from what the user last touched.
                        if shift_held {
                            outcome.select = Some((id.to_owned(), true));
                        }
                        outcome.focus = Some(id.to_owned());
                    }
                    response.context_menu(|ui| {
                        let block = edit_block_reason(entry, elevated);
                        let editable = block.is_none();
                        let label = if entry.enabled { "Disable" } else { "Enable" };
                        let toggle = ui.add_enabled(!busy && editable, egui::Button::new(label));
                        let toggle = match block {
                            Some(reason) => toggle.on_disabled_hover_text(reason),
                            None => toggle,
                        };
                        if toggle.clicked() {
                            outcome.toggle = Some((id.to_owned(), !entry.enabled));
                            ui.close();
                        }
                        ui.menu_button("Copy", |ui| {
                            copy_item(ui, "Name", "name", Some(&entry.name), actions);
                            copy_item(ui, "Command", "command", Some(&entry.command), actions);
                            copy_item(
                                ui,
                                "Location / Key",
                                "location",
                                Some(&entry.location),
                                actions,
                            );
                        });
                        if ui.button("Open file location").clicked() {
                            actions.push(StartupAction::OpenLocation {
                                command: entry.location_command(),
                            });
                            ui.close();
                        }
                        if let Some((app_id, name)) = owner {
                            if ui.button(format!("Go to app: {name}")).clicked() {
                                outcome.go_to_app = Some(app_id.to_owned());
                                ui.close();
                            }
                        }
                        if let Some(app) = uninstall_owner(entry, model) {
                            if ui
                                .add_enabled(
                                    !busy,
                                    egui::Button::new(format!("Uninstall {}…", app.display_name)),
                                )
                                .on_hover_text(format!("Review uninstalling {}", app.display_name))
                                .clicked()
                            {
                                actions.push(StartupAction::UninstallApp {
                                    app_id: app.id.clone(),
                                });
                                ui.close();
                            }
                        }
                        if ui.button("Reload list").clicked() {
                            outcome.refresh = true;
                            ui.close();
                        }
                        ui.separator();
                        let delete = ui.add_enabled(
                            !busy && editable,
                            egui::Button::new("Remove startup entry…"),
                        );
                        let delete = match block {
                            Some(reason) => delete.on_disabled_hover_text(reason),
                            None => delete,
                        };
                        if delete.clicked() {
                            outcome.delete.push(id.to_owned());
                            ui.close();
                        }
                    });
                });
            });

        if let Some(bottom) = header_bottom {
            let y = (bottom - 0.5).round();
            ui.painter().rect_filled(
                Rect::from_min_max(
                    egui::pos2(table_rect.left(), y),
                    egui::pos2(table_rect.right(), y + 1.0),
                ),
                0.0,
                tokens.border,
            );
        }
    });

    outcome
}

/// Centers the 16px checkbox in its 42px gutter.
fn pad_checkbox(ui: &mut Ui) {
    ui.add_space(((ui.available_width() - 16.0) * 0.5).max(0.0));
}

fn sortable_header(ui: &mut Ui, column: StartupSortColumn, sort: StartupSort) -> bool {
    let tokens = *theme::tokens(ui);
    let active = sort.column == column;
    let color = if active {
        tokens.text
    } else {
        tokens.text_muted
    };
    let label = RichText::new(column.label())
        .font(egui::FontId::new(11.0, theme::semibold_family()))
        .color(color);
    let response = quiet_text_button(ui, label);
    if active {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(8.0, 14.0), Sense::hover());
        sort_chevron(ui, rect, sort.direction.is_ascending(), tokens.text);
    }
    crate::ui::focus_ring(ui, &response, 4);
    response
        .on_hover_text(format!("Sort by {}", column.label()))
        .clicked()
}

/// Borderless 22px button used by the sort headers and the ownership cell.
///
/// One definition so the two surfaces can never drift: same padding, radius and
/// hover washes, and the caller paints the shared focus ring.
fn quiet_text_button(ui: &mut Ui, label: RichText) -> egui::Response {
    let tokens = *theme::tokens(ui);
    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        widgets.noninteractive.weak_bg_fill = egui::Color32::TRANSPARENT;
        widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
        widgets.hovered.weak_bg_fill = tokens.overlay_hover;
        widgets.active.weak_bg_fill = tokens.overlay_pressed;
        for state in [
            &mut widgets.noninteractive,
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
        ] {
            state.bg_stroke = egui::Stroke::NONE;
        }
        ui.spacing_mut().button_padding = Vec2::new(4.0, 3.0);
        ui.add(
            egui::Button::new(label)
                .frame(true)
                .corner_radius(CornerRadius::same(4))
                .min_size(Vec2::new(0.0, 22.0)),
        )
    })
    .inner
}

/// The owning app, as a quiet button that opens it in Applications.
fn owner_cell(ui: &mut Ui, name: &str, dim: bool) -> bool {
    let tokens = *theme::tokens(ui);
    let color = if dim {
        tokens.text_faint
    } else {
        tokens.accent_text
    };
    let label = RichText::new(name).size(12.0).color(color);
    let response = quiet_text_button(ui, label);
    crate::ui::focus_ring(ui, &response, 4);
    response
        .on_hover_ui(|ui| {
            ui.label(format!("Go to {name} in Applications"));
        })
        .clicked()
}

fn name_tooltip(entry: &StartupEntry, owner: Option<&str>) -> String {
    let base = format!(
        "{}\n{}\n{}\n{}",
        entry.name,
        entry.source.label(),
        scope_label(entry.scope),
        entry.location
    );
    match owner {
        Some(name) => format!("{base}\nOwned by {name}"),
        None => base,
    }
}

/// `● Enabled` / `Disabled`, in the Applications status-cell style.
///
/// The label is the control: clicking it toggles the entry, so there is no
/// second checkbox column. Pending operations and machine-wide rows an
/// unelevated RBU cannot change render disabled with the reason on hover.
fn status_cell(ui: &mut Ui, entry: &StartupEntry, busy: bool, elevated: bool) -> Response {
    let tokens = *theme::tokens(ui);
    let block = edit_block_reason(entry, elevated);
    let enabled = entry.enabled;
    let label = if enabled { "Enabled" } else { "Disabled" };
    let color = if enabled {
        tokens.text_muted
    } else {
        tokens.text_faint
    };
    let response = ui
        .add_enabled_ui(!busy && block.is_none(), |ui| {
            let galley =
                ui.painter()
                    .layout_no_wrap(label.to_owned(), FontId::proportional(11.5), color);
            let track_width = 26.0;
            let track_height = 14.0;
            let gap = 6.0;
            let width = track_width + gap + galley.size().x;
            let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::click());
            if response.hovered() && ui.is_enabled() {
                ui.painter().rect_filled(
                    rect.expand2(Vec2::new(4.0, 2.0)),
                    CornerRadius::same(4),
                    tokens.overlay_hover,
                );
            }
            // Painted inline toggle switch: the knob slides between off and on
            // over 120ms with the stable per-entry animation id.
            let progress = ui.ctx().animate_bool_with_time(
                egui::Id::new(("rbu.startup.toggle", entry.id.as_str())),
                enabled,
                0.12,
            );
            let eased = 1.0 - (1.0 - progress).powi(3);
            let track = Rect::from_min_size(
                egui::pos2(rect.left(), rect.center().y - track_height / 2.0),
                Vec2::new(track_width, track_height),
            );
            let track_fill = if !enabled {
                tokens.control_border
            } else if ui.is_enabled() {
                tokens.success
            } else {
                tokens.control_border_hover
            };
            ui.painter()
                .rect_filled(track, CornerRadius::same(7), track_fill);
            let knob_radius = 5.0;
            let knob_x = track.left()
                + knob_radius
                + 2.0
                + eased * (track_width - 2.0 * (knob_radius + 2.0));
            ui.painter().circle_filled(
                egui::pos2(knob_x, track.center().y),
                knob_radius,
                egui::Color32::WHITE,
            );
            ui.painter().galley(
                egui::pos2(
                    rect.left() + track_width + gap,
                    rect.center().y - galley.size().y / 2.0,
                ),
                galley,
                color,
            );
            response
        })
        .inner;
    let response = match block {
        Some(reason) => response.on_disabled_hover_text(reason),
        None if busy => response.on_disabled_hover_text("An entry operation is already running"),
        None => response.on_hover_text(if enabled {
            "Disable this startup entry"
        } else {
            "Enable this startup entry"
        }),
    };
    crate::ui::focus_ring(ui, &response, 4);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), enabled, label)
    });
    response
}

fn divider(ui: &Ui, table_rect: Rect, tokens: &theme::Tokens) {
    let rect = ui.max_rect();
    let clip = ui.clip_rect();
    let y = (rect.bottom() - 1.0).round();
    let line = Rect::from_min_max(
        egui::pos2(table_rect.left(), y),
        egui::pos2(table_rect.right(), y + 1.0),
    );
    let viewport = Rect::from_min_max(
        egui::pos2(table_rect.left(), clip.top()),
        egui::pos2(table_rect.right(), clip.bottom()),
    );
    if line.intersects(viewport) {
        ui.painter()
            .with_clip_rect(viewport)
            .rect_filled(line, 0.0, tokens.divider);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{rects_with_radius, texts};
    use egui::{Event, Modifiers, PointerButton, Pos2};
    use std::sync::mpsc::{self, Receiver};

    fn entry() -> StartupEntry {
        StartupEntry::new(
            "Acme Updater",
            r"C:\Program Files\Acme\updater.exe",
            StartupSource::Run,
            StartupScope::User,
            true,
            r"HKLM64\Software\Microsoft\Windows\CurrentVersion\Run",
        )
    }

    fn machine_entry() -> StartupEntry {
        StartupEntry::new(
            "Acme Service",
            r"C:\Program Files\Acme\agent.exe",
            StartupSource::ScheduledTask,
            StartupScope::Machine,
            true,
            r"\Acme\Agent",
        )
    }

    /// Runs the real table headlessly, so cell geometry and click reporting are
    /// asserted on what reached the screen.
    struct Harness {
        ctx: egui::Context,
        entries: Vec<StartupEntry>,
        indices: Vec<usize>,
        model: AppListModel,
        selection: StartupSelection,
        actions: Vec<StartupAction>,
        icons: IconCache,
        requests: mpsc::Sender<IconRequest>,
        _request_rx: Receiver<IconRequest>,
        outcome: RowOutcome,
    }

    impl Harness {
        fn new(entries: Vec<StartupEntry>) -> Self {
            let ctx = egui::Context::default();
            crate::theme::install_fonts(&ctx);
            let (requests, _request_rx) = mpsc::channel();
            Self {
                ctx,
                indices: (0..entries.len()).collect(),
                entries,
                model: AppListModel::default(),
                selection: StartupSelection::default(),
                actions: Vec::new(),
                icons: IconCache::default(),
                requests,
                _request_rx,
                outcome: RowOutcome::default(),
            }
        }

        fn run(
            &mut self,
            events: Vec<Event>,
            modifiers: Modifiers,
            elevated: bool,
        ) -> Vec<egui::epaint::ClippedShape> {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(960.0, 400.0),
                )),
                events,
                modifiers,
                ..Default::default()
            };
            let Self {
                ctx,
                entries,
                indices,
                model,
                selection,
                actions,
                icons,
                requests,
                outcome,
                ..
            } = self;
            ctx.run_ui(input, |ui| {
                *outcome = table(
                    ui,
                    TableView {
                        model,
                        indices,
                        entries,
                        sort: StartupSort::default(),
                        busy: false,
                        elevated,
                        selection,
                        focused: None,
                        scroll_to: None,
                    },
                    icons,
                    requests,
                    actions,
                );
            })
            .shapes
        }

        fn click(&mut self, position: Pos2, modifiers: Modifiers, elevated: bool) {
            self.run(vec![Event::PointerMoved(position)], modifiers, elevated);
            for pressed in [true, false] {
                self.run(
                    vec![Event::PointerButton {
                        pos: position,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers,
                    }],
                    modifiers,
                    elevated,
                );
            }
        }

        fn label_center(shapes: &[egui::epaint::ClippedShape], label: &str) -> Pos2 {
            texts(shapes)
                .into_iter()
                .find(|(text, _)| text == label)
                .map(|(_, rect)| rect.center())
                .unwrap_or_else(|| panic!("the table paints {label:?}"))
        }
    }

    /// The row selector's 16px box, skipping the header's select-all box.
    fn selection_checkbox_center(shapes: &[egui::epaint::ClippedShape]) -> Pos2 {
        for clipped in shapes {
            let egui::Shape::Rect(rect) = &clipped.shape else {
                continue;
            };
            let size = rect.rect.size();
            if !(14.0..=18.0).contains(&size.x) || !(14.0..=18.0).contains(&size.y) {
                continue;
            }
            if rect.rect.center().y > HEADER_HEIGHT {
                return rect.rect.center();
            }
        }
        panic!("the row selector paints a 16px box");
    }

    #[test]
    fn machine_entries_block_edits_without_elevation() {
        let machine = machine_entry();
        assert_eq!(
            edit_block_reason(&machine, false),
            Some(MACHINE_ELEVATION_REASON)
        );
        assert_eq!(edit_block_reason(&machine, true), None);
        assert_eq!(edit_block_reason(&entry(), false), None);
    }

    #[test]
    fn visible_columns_drop_in_the_documented_order() {
        // The full set fits the 936px central panel at the 960px window.
        assert_eq!(visible_columns(936.0), Columns::all());
        assert_eq!(visible_columns(Columns::all().min_width()), Columns::all());
        // Narrower widths drop App, Scope, Source, then Status; Name and Command
        // are always visible. Larger Name/Command minimums move the thresholds up.
        let at_820 = visible_columns(820.0);
        assert!(!at_820.app && at_820.scope && at_820.source && at_820.status);
        let at_716 = visible_columns(716.0);
        assert!(!at_716.app && !at_716.scope && at_716.source && at_716.status);
        let at_626 = visible_columns(626.0);
        assert!(!at_626.app && !at_626.scope && !at_626.source && at_626.status);
        let at_546 = visible_columns(546.0);
        assert!(!at_546.app && !at_546.scope && !at_546.source && !at_546.status);
        for width in [936.0, 820.0, 716.0, 626.0, 546.0, 492.0] {
            assert!(
                visible_columns(width).min_width() <= width,
                "columns do not fit {width}"
            );
        }
        assert_eq!(visible_columns(492.0).min_width(), 492.0);
    }

    #[test]
    fn the_selector_reports_plain_and_shift_clicks() {
        let mut harness = Harness::new(vec![entry()]);
        let shapes = harness.run(Vec::new(), Modifiers::NONE, true);
        let selector = selection_checkbox_center(&shapes);
        let name = Harness::label_center(&shapes, "Acme Updater");

        harness.click(selector, Modifiers::NONE, true);
        let plain = harness.outcome.select.clone();
        harness.run(Vec::new(), Modifiers::NONE, true);
        harness.click(name, Modifiers::SHIFT, true);
        let shifted = harness.outcome.select.clone();

        assert_eq!(plain, Some((entry().id.clone(), false)));
        assert_eq!(shifted, Some((entry().id, true)));
    }

    #[test]
    fn user_status_cell_toggles_unelevated() {
        let mut harness = Harness::new(vec![entry()]);
        let shapes = harness.run(Vec::new(), Modifiers::NONE, false);
        let position = Harness::label_center(&shapes, "Enabled");
        harness.click(position, Modifiers::NONE, false);
        assert_eq!(harness.outcome.toggle, Some((entry().id, false)));
    }

    #[test]
    fn machine_status_cell_is_blocked_without_elevation() {
        let mut harness = Harness::new(vec![machine_entry()]);
        let shapes = harness.run(Vec::new(), Modifiers::NONE, false);
        let position = Harness::label_center(&shapes, "Enabled");
        harness.click(position, Modifiers::NONE, false);
        assert_eq!(
            harness.outcome.toggle, None,
            "an unelevated machine entry cannot be toggled"
        );
    }

    #[test]
    fn the_icon_column_paints_the_fallback_tile_before_the_name() {
        let mut harness = Harness::new(vec![entry()]);
        let shapes = harness.run(Vec::new(), Modifiers::NONE, true);
        // The 20px monogram tile is a radius-6 fill; buttons are taller, so the
        // size pins the icon cell.
        let tile = rects_with_radius(&shapes, 6)
            .into_iter()
            .find(|rect| (rect.width() - 20.0).abs() < 0.5 && (rect.height() - 20.0).abs() < 0.5)
            .expect("the icon column paints its 20px fallback tile");
        assert!(
            (45.0..=65.0).contains(&tile.center().x),
            "the tile sits in the 26px icon column: {tile:?}"
        );
    }

    #[test]
    fn source_scope_and_status_never_paint_a_pill() {
        let mut harness = Harness::new(vec![entry(), machine_entry()]);
        let shapes = harness.run(Vec::new(), Modifiers::NONE, true);
        // `badge` paints radius-9 pills; the startup cells are plain text
        // plus a status dot, so no such shape may exist.
        assert!(
            rects_with_radius(&shapes, 9).is_empty(),
            "startup cells must not paint pills"
        );
        let labels: Vec<String> = texts(&shapes).into_iter().map(|(label, _)| label).collect();
        for expected in [
            "Source", "Scope", "Status", "Enabled", "Run", "Task", "User", "Machine",
        ] {
            assert!(
                labels.iter().any(|label| label == expected),
                "the table does not paint {expected:?}: {labels:?}"
            );
        }
    }

    #[test]
    fn status_toggle_switch_paints_track_knob_and_animates_between_states() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        theme::apply(
            &ctx,
            crate::state::settings::ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        let mut state = entry();
        let mut run = |enabled: bool, time: f64| -> (Rect, Pos2, Vec<String>) {
            state.enabled = enabled;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(300.0, 80.0))),
                time: Some(time),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                theme::apply(
                    ui.ctx(),
                    crate::state::settings::ThemeSetting::Light,
                    &mut None,
                    &mut None,
                );
                let tokens = *theme::tokens(ui);
                let _ = ui.allocate_ui(Vec2::new(200.0, 24.0), |ui| {
                    let _ = status_cell(ui, &state, false, true);
                });
                let _ = tokens;
            });
            let mut track = None;
            let mut knob = None;
            let mut labels = Vec::new();
            for clipped in &output.shapes {
                match &clipped.shape {
                    egui::Shape::Rect(rect)
                        if (rect.rect.width() - 26.0).abs() < 0.5
                            && (rect.rect.height() - 14.0).abs() < 0.5 =>
                    {
                        track = Some(rect.rect);
                    }
                    egui::Shape::Circle(circle) if (circle.radius - 5.0).abs() < 0.01 => {
                        knob = Some(circle.center);
                    }
                    egui::Shape::Text(text) => labels.push(text.galley.text().to_owned()),
                    _ => {}
                }
            }
            (
                track.expect("toggle paints a 26x14 track"),
                knob.expect("toggle paints a 10px knob"),
                labels,
            )
        };

        let (track_left, off_knob, labels) = run(false, 0.0);
        assert!(labels.iter().any(|label| label == "Disabled"));
        let (_, on_knob_init, _) = run(true, 0.016);
        // Halfway through the 120ms slide the knob has started moving but has
        // not reached the enabled end yet.
        let (_, mid_knob, labels) = run(true, 0.076);
        assert!(labels.iter().any(|label| label == "Enabled"));
        let (_, on_knob, _) = run(true, 0.3);
        assert!(
            (off_knob.x - (track_left.left() + 7.0)).abs() < 0.6,
            "disabled knob sits at the left end: {off_knob:?} in {track_left:?}"
        );
        assert!(
            (on_knob.x - (track_left.right() - 7.0)).abs() < 0.6,
            "enabled knob sits at the right end: {on_knob:?} in {track_left:?}"
        );
        assert!(
            mid_knob.x > off_knob.x && mid_knob.x < on_knob.x,
            "knob must slide between the ends: off={off_knob:?} mid={mid_knob:?} on={on_knob:?} init={on_knob_init:?}"
        );
    }
}

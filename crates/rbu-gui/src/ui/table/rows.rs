//! One painted table row: the selection column, the icon, and every cell.

use super::columns::*;
use super::*;

/// Compact row pitch for a collapsible group header.
pub(super) const GROUP_HEADER_HEIGHT: f32 = 30.0;
/// Mirrors the master animation table's 80ms hover pairing.
const HOVER_ANIM_SECONDS: f32 = 0.08;
/// Width of a row's left status accent.
const STATUS_RAIL_WIDTH: f32 = 3.0;

/// One painted group header's visible rectangle, registered for click/hover
/// after the virtualized body finishes.
pub(super) struct GroupHit {
    pub key: String,
    pub label: String,
    pub collapsed: bool,
    pub rect: Rect,
}

fn fade(color: Color32, alpha: f32) -> Color32 {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * alpha.clamp(0.0, 1.0)).round() as u8)
}

/// A row plus the table state it reads. Bundled because the row needs eleven
/// values, and a positional argument list that long stops being readable.
pub(super) struct RowView<'a> {
    pub model: &'a AppListModel,
    pub app: &'a AppEntry,
    pub app_id: &'a str,
    /// Pre-formatted cells, cached by [`AppListModel`] between repaints.
    pub size_text: &'a str,
    pub date_text: &'a str,
    pub columns: TableColumns,
    pub table_rect: Rect,
    pub tokens: theme::Tokens,
    pub shift_held: bool,
    pub can_remove: bool,
    pub classic_row_tint: bool,
    pub hover_sync: &'a mut HoverSync,
    pub actions: &'a mut Vec<RowAction>,
}

/// Vivid status rail accent for one row. Precedence keeps an unusable
/// uninstaller/signature and a dead registry entry in the danger tone, then
/// surfaces protection ahead of the certificate/orphan warnings.
fn status_rail_color(
    tokens: &theme::Tokens,
    app: &AppEntry,
    model: &AppListModel,
) -> Option<Color32> {
    if crate::state::filters::invalid_uninstaller(app)
        || model.is_dead_registry(&app.id)
        || app.certificate_status == CertificateStatus::Invalid
    {
        Some(tokens.rail_danger)
    } else if model.is_protected(&app.id) {
        Some(tokens.rail_info)
    } else if app.is_orphaned {
        Some(tokens.rail_danger)
    } else if app.certificate_status == CertificateStatus::Unsigned {
        Some(tokens.rail_warning)
    } else if app.certificate_status == CertificateStatus::Valid {
        Some(tokens.rail_success)
    } else {
        None
    }
}

pub(super) fn row(
    row: &mut egui_extras::TableRow<'_, '_>,
    view: &mut RowView<'_>,
    icons: &mut IconCache,
    icon_requests: &Sender<IconRequest>,
) {
    row.col(|ui| {
        let rect = ui.max_rect();
        let clip = ui.clip_rect();
        let y = (rect.bottom() - 1.0).round();
        let line = Rect::from_min_max(
            pos2(view.table_rect.left(), y),
            pos2(view.table_rect.right(), y + 1.0),
        );
        let viewport = Rect::from_min_max(
            pos2(view.table_rect.left(), clip.top()),
            pos2(view.table_rect.right(), clip.bottom()),
        );
        // Table cells clip their own painter to the cell. Full-row surfaces
        // must use the layer painter with the table viewport instead.
        let row_painter = ui
            .ctx()
            .layer_painter(ui.layer_id())
            .with_clip_rect(viewport);
        if view.classic_row_tint {
            let wash = if crate::state::filters::invalid_uninstaller(view.app)
                || view.model.is_dead_registry(view.app_id)
            {
                Some(view.tokens.danger_soft)
            } else if view.app.is_orphaned
                || view.app.certificate_status == CertificateStatus::Unsigned
            {
                Some(view.tokens.warning_soft)
            } else if view.app.certificate_status == CertificateStatus::Valid {
                Some(view.tokens.success_soft)
            } else {
                None
            };
            if let Some(color) = wash {
                let row_rect = Rect::from_min_max(
                    pos2(view.table_rect.left(), rect.top()),
                    pos2(view.table_rect.right(), rect.bottom()),
                );
                row_painter.rect_filled(row_rect, 0.0, color);
            }
        }
        // Hover highlight: pointer hover over this row or the synced Treemap
        // tile. `hover_sync.table` feeds the Treemap next frame; clearing it
        // when no row is hovered lets the tile highlight fade out.
        let row_rect = Rect::from_min_max(
            pos2(view.table_rect.left(), rect.top()),
            pos2(view.table_rect.right(), rect.bottom()),
        );
        let hover_rect = row_rect.intersect(viewport);
        // The first cell's clip is only 42px wide, so test the full row rect
        // against the layer directly instead of `Ui::rect_contains_pointer`.
        let pointer_hover = ui.ctx().rect_contains_pointer(ui.layer_id(), hover_rect);
        if pointer_hover {
            view.hover_sync.table = Some(view.app_id.to_owned());
        }
        let synced_hover = view.hover_sync.treemap.as_deref() == Some(view.app_id);
        let hovered = pointer_hover || synced_hover;
        let hover_progress = ui.ctx().animate_bool_with_time(
            egui::Id::new(("rbu.table.hover", view.app_id)),
            hovered,
            HOVER_ANIM_SECONDS,
        );
        if hover_progress > 0.0 {
            row_painter.rect_filled(
                row_rect,
                0.0,
                fade(view.tokens.overlay_hover, hover_progress),
            );
        }
        if line.intersects(viewport) {
            row_painter.rect_filled(line, 0.0, view.tokens.divider);
        }
        if let Some(color) = status_rail_color(&view.tokens, view.app, view.model) {
            row_painter.rect_filled(
                Rect::from_min_size(
                    pos2(view.table_rect.left(), rect.top()),
                    Vec2::new(STATUS_RAIL_WIDTH, rect.height()),
                ),
                CornerRadius::ZERO,
                color,
            );
        }
        let selected = view.model.selected.contains(view.app_id);
        if selected {
            // Inset 5px so the selection rail sits beside the 3px status rail
            // with a 2px gap and still clears the centered checkbox.
            // `accent_text` clears 3:1 on the selected fill in both
            // themes; `accent` only reaches 2.31:1 on the dark one.
            row_painter.rect_filled(
                Rect::from_min_size(
                    pos2(view.table_rect.left() + STATUS_RAIL_WIDTH + 2.0, rect.top()),
                    Vec2::new(3.0, rect.height()),
                ),
                0.0,
                view.tokens.accent_text,
            );
        }
        pad_checkbox(ui);
        let response = fluent_checkbox(ui, selected, false, "Select application");
        if response.clicked() {
            view.actions.push(RowAction::ToggleSelection {
                id: view.app_id.to_owned(),
                extend: view.shift_held,
            });
        }
    });
    row.col(|ui| {
        app_icon(ui, view.app, 20.0, icons, icon_requests);
    });
    row.col(|ui| {
        name_cell(ui, view.app, view.model);
    });
    if view.columns.publisher {
        row.col(|ui| {
            match view
                .app
                .publisher
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                Some(publisher) => {
                    ui.add(
                        egui::Label::new(
                            RichText::new(publisher)
                                .size(12.0)
                                .color(view.tokens.text_muted),
                        )
                        .truncate(),
                    )
                    .on_hover_text(publisher);
                }
                None => {
                    ui.label(RichText::new("—").size(12.0).color(view.tokens.text_faint));
                }
            }
        });
    }
    if view.columns.version {
        row.col(|ui| {
            match view
                .app
                .version
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                Some(version) => {
                    let color = view.tokens.text_muted;
                    // A long dotted version ("26.20.26316.0352") is
                    // wider than the 104px column minimum. DESIGN.md
                    // forbids truncating a version mid-number, so
                    // step down to the 10.5px mono size first and
                    // clip only a value that still cannot fit.
                    let available = ui.available_width();
                    let measured = ui.painter().layout_no_wrap(
                        version.to_owned(),
                        FontId::monospace(11.5),
                        color,
                    );
                    let response = if measured.size().x <= available {
                        // Paint the galley we already measured instead of
                        // shaping the same string a second time.
                        let (rect, mut response) =
                            ui.allocate_exact_size(measured.size(), label_sense(ui));
                        response.set_intrinsic_size(measured.intrinsic_size());
                        ui.painter().galley(rect.left_top(), measured, color);
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Label,
                                ui.is_enabled(),
                                version,
                            )
                        });
                        response
                    } else {
                        ui.add(
                            egui::Label::new(
                                RichText::new(version)
                                    .font(FontId::monospace(10.5))
                                    .color(color),
                            )
                            .truncate(),
                        )
                    };
                    response.on_hover_ui(|ui| {
                        ui.set_max_width(ui.spacing().tooltip_width);
                        ui.add(egui::Label::new(version));
                    });
                }
                None => {
                    ui.label(RichText::new("—").size(11.5).color(view.tokens.text_faint));
                }
            }
        });
    }
    row.col(|ui| {
        // Right-aligned numeric cell painted exactly, with the same
        // gutter as its header; an RTL label would overshoot the cell
        // clip.
        let (color, font, text, tip) = match view.app.footprint_bytes() {
            Some(_) => (
                view.tokens.text,
                FontId::monospace(11.5),
                view.size_text.to_owned(),
                "Estimated installed size. Updates, caches and shared files can change how much space uninstalling will free.",
            ),
            None => (
                view.tokens.text_faint,
                FontId::proportional(11.5),
                "—".to_owned(),
                "No size reported",
            ),
        };
        let galley = ui.painter().layout_no_wrap(text, font, color);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
        ui.painter().galley(
            pos2(
                rect.right() - SIZE_GUTTER - galley.size().x,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            color,
        );
        if let Some(usage) = view.app.disk_usage {
            response.on_hover_ui(|ui| {
                use crate::state::view_model::format_size;
                ui.strong(if usage.partial {
                    "Partial measurement"
                } else {
                    "Private space on disk"
                });
                if usage.partial
                    && view.app.estimated_size_bytes.is_some_and(|v| v > usage.private())
                {
                    ui.label("The reported estimate is larger than the partial measurement, so it remains in the table.");
                }
                for (label, bytes) in [
                    ("Program and other files", usage.program),
                    ("Likely cache", usage.cache),
                    ("Likely app data", usage.data),
                    ("Shared, excluded", usage.shared),
                ] {
                    ui.label(format!("{label}   {}", format_size(Some(bytes))));
                }
                ui.label("Uninstalling may leave data behind. See app details for the full breakdown.");
            });
        } else {
            response.on_hover_text(tip);
        }
    });
    if view.columns.install_date {
        row.col(|ui| {
            if view.app.install_date.is_some() {
                let response = ui.label(mono(ui, view.date_text, view.tokens.text_muted));
                if view.app.install_date_estimated {
                    response.on_hover_text(match view.app.source {
                        AppSource::AppX => "Windows reports when this package was installed or last updated.",
                        AppSource::Chocolatey | AppSource::Scoop => "Estimated from when the package folder was created. Moving or updating it can change this date.",
                        AppSource::Steam => "Estimated from when Steam created the local game manifest.",
                        _ => "Estimated from the last change to the uninstall registry entry. Updates and repairs can change this date.",
                    });
                }
            } else {
                ui.label(
                    RichText::new(view.date_text)
                        .size(11.5)
                        .color(view.tokens.text_faint),
                );
            }
        });
    }
    if view.columns.source {
        row.col(|ui| {
            source_cell(ui, view.app);
        });
    }
    if view.columns.certificate {
        row.col(|ui| {
            certificate_cell(
                ui,
                view.app.certificate_status,
                view.model.is_verifying(view.app_id),
            );
        });
    }
    if view.columns.quiet {
        row.col(|ui| {
            quiet_cell(ui, view.app.quiet_support);
        });
    }
    if view.columns.boot {
        row.col(|ui| {
            boot_cell(ui, view.model.startup_presence(view.app_id), &view.tokens);
        });
    }

    let response = row.response();
    // Only a primary click focuses the row. A secondary click owns the context
    // menu; routing it through Focus would open the Inspector and reflow the
    // table columns while the popup is opening.
    if response.clicked() {
        // A Shift+Click anywhere on the row extends the range from
        // the anchor; a plain click only moves the inspector.
        if view.shift_held {
            view.actions.push(RowAction::ToggleSelection {
                id: view.app_id.to_owned(),
                extend: true,
            });
        } else {
            view.actions.push(RowAction::Focus(view.app_id.to_owned()));
        }
    }
    super::menu::show(response, view);
}

fn boot_cell(
    ui: &mut Ui,
    presence: crate::state::startup::StartupPresence,
    tokens: &theme::Tokens,
) {
    use crate::state::startup::StartupPresence;
    let color = match presence {
        StartupPresence::Enabled(_) => tokens.boot_enabled,
        StartupPresence::Disabled => tokens.boot_disabled,
        StartupPresence::None => tokens.text_faint,
    };
    let tooltip = boot_tooltip(presence);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::hover());
    match presence {
        StartupPresence::None => {
            let galley =
                ui.painter()
                    .layout_no_wrap("—".to_owned(), FontId::proportional(11.5), color);
            ui.painter().galley(
                pos2(
                    rect.center().x - galley.size().x / 2.0,
                    rect.center().y - galley.size().y / 2.0,
                ),
                galley,
                color,
            );
        }
        StartupPresence::Enabled(_) | StartupPresence::Disabled => {
            paint_power_icon(ui.painter(), rect.center(), color);
        }
    }
    response.on_hover_text(tooltip.as_ref());
}

/// Crisp 12px power glyph: an open 9px circle with a centered top stem, both
/// drawn as 1.5px strokes around a half-pixel-snapped centre.
fn paint_power_icon(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    let center = pos2(
        (center.x * 2.0).round() / 2.0,
        (center.y * 2.0).round() / 2.0,
    );
    let stroke = Stroke::new(1.5, color);
    let circle_center = pos2(center.x, center.y + 0.75);
    let radius = 4.5;
    let start = (-60.0_f32).to_radians();
    let end = 240.0_f32.to_radians();
    let steps = 32;
    let mut arc = Vec::with_capacity(steps + 1);
    for step in 0..=steps {
        let angle = start + (end - start) * step as f32 / steps as f32;
        arc.push(pos2(
            circle_center.x + radius * angle.cos(),
            circle_center.y + radius * angle.sin(),
        ));
    }
    painter.add(egui::Shape::line(arc, stroke));
    painter.add(egui::Shape::line(
        vec![
            pos2(center.x, center.y - 5.25),
            pos2(center.x, center.y - 0.5),
        ],
        stroke,
    ));
}

fn boot_tooltip(
    presence: crate::state::startup::StartupPresence,
) -> std::borrow::Cow<'static, str> {
    use crate::state::startup::StartupPresence;
    match presence {
        StartupPresence::Enabled(1) => {
            std::borrow::Cow::Borrowed("Starts with Windows (1 enabled)")
        }
        StartupPresence::Enabled(count) => {
            std::borrow::Cow::Owned(format!("Starts with Windows ({count} enabled)"))
        }
        StartupPresence::Disabled => std::borrow::Cow::Borrowed("Startup entry disabled"),
        StartupPresence::None => std::borrow::Cow::Borrowed("No startup entry linked"),
    }
}

/// Paint one collapsible group header row. The content spans every column, so
/// it is drawn with the layer painter clipped to the table's scroll viewport.
pub(super) fn group_header(
    row: &mut egui_extras::TableRow<'_, '_>,
    header: &crate::state::grouping::GroupHeader,
    table_rect: Rect,
    tokens: &theme::Tokens,
    hits: &mut Vec<GroupHit>,
) {
    row.col(|ui| {
        let cell = ui.max_rect();
        let clip = ui.clip_rect();
        let row_rect = Rect::from_min_max(
            pos2(table_rect.left(), cell.top()),
            pos2(table_rect.right(), cell.bottom()),
        );
        let viewport = Rect::from_min_max(
            pos2(table_rect.left(), clip.top()),
            pos2(table_rect.right(), clip.bottom()),
        );
        let visible = row_rect.intersect(viewport);
        if !visible.is_positive() {
            return;
        }
        let painter = ui
            .ctx()
            .layer_painter(ui.layer_id())
            .with_clip_rect(viewport);
        painter.rect_filled(row_rect, 0.0, tokens.surface_subtle);
        let y = (row_rect.bottom() - 0.5).round();
        painter.rect_filled(
            Rect::from_min_max(
                pos2(table_rect.left(), y),
                pos2(table_rect.right(), y + 1.0),
            ),
            0.0,
            tokens.divider,
        );
        let center_y = row_rect.center().y;
        let chevron_x = table_rect.left() + 15.0;
        let chevron = if header.collapsed {
            vec![
                pos2(chevron_x - 2.5, center_y - 4.0),
                pos2(chevron_x + 3.5, center_y),
                pos2(chevron_x - 2.5, center_y + 4.0),
            ]
        } else {
            vec![
                pos2(chevron_x - 4.0, center_y - 2.0),
                pos2(chevron_x + 4.0, center_y - 2.0),
                pos2(chevron_x, center_y + 3.0),
            ]
        };
        painter.add(egui::Shape::convex_polygon(
            chevron,
            tokens.text_muted,
            Stroke::NONE,
        ));
        let label_x = table_rect.left() + 30.0;
        let label_galley = painter.layout_no_wrap(
            if matches!(header.key.as_str(), "recent:new" | "recent:store") {
                format!("{} (today and the previous 7 days)", header.label)
            } else {
                header.label.clone()
            },
            FontId::new(12.5, theme::semibold_family()),
            tokens.text,
        );
        let label_width = label_galley.size().x;
        painter.galley(
            pos2(label_x, center_y - label_galley.size().y / 2.0),
            label_galley,
            tokens.text,
        );
        let size = header
            .total_bytes
            .map(|bytes| format!(" · {}", crate::state::view_model::format_size(Some(bytes))))
            .unwrap_or_default();
        let summary_text = format!(
            "{} {}{size}",
            header.count,
            if header.count == 1 { "app" } else { "apps" }
        );
        let summary_galley =
            painter.layout_no_wrap(summary_text, FontId::monospace(10.5), tokens.text_muted);
        painter.galley(
            pos2(
                label_x + label_width + 10.0,
                center_y - summary_galley.size().y / 2.0,
            ),
            summary_galley,
            tokens.text_muted,
        );
        hits.push(GroupHit {
            key: header.key.clone(),
            label: header.label.clone(),
            collapsed: header.collapsed,
            rect: visible,
        });
    });
}

fn source_cell(ui: &mut Ui, app: &AppEntry) {
    if app.is_orphaned || app.source == AppSource::Orphaned {
        table_pill(
            ui,
            "Orphaned",
            Tone::Orphan,
            "No registered install location",
        );
        return;
    }
    let label = source_label(app.source);
    table_pill(ui, label, Tone::Source(app.source), label);
}

fn certificate_cell(ui: &mut Ui, status: CertificateStatus, verifying: bool) {
    // Inline progress shares the neutral pill geometry while the worker runs
    // WinVerifyTrust off the UI thread.
    if verifying {
        table_pill(
            ui,
            "Checking…",
            Tone::Neutral,
            "Verifying the Authenticode signature of the uninstaller",
        );
        return;
    }
    match status {
        CertificateStatus::Valid => table_pill(
            ui,
            "Signed",
            Tone::Success,
            "Authenticode status of the uninstaller",
        ),
        CertificateStatus::Unsigned => table_pill(
            ui,
            "Unsigned",
            Tone::Warning,
            "The uninstaller is not code-signed",
        ),
        CertificateStatus::Invalid => table_pill(
            ui,
            "Invalid",
            Tone::Danger,
            "The uninstaller signature is invalid",
        ),
        CertificateStatus::Unchecked => table_pill(
            ui,
            "Unchecked",
            Tone::Neutral,
            "Authenticode status has not been checked yet",
        ),
    };
}

fn quiet_cell(ui: &mut Ui, support: QuietSupport) {
    match support {
        QuietSupport::Supported => {
            table_pill(
                ui,
                "Quiet",
                Tone::Accent,
                "A silent uninstall command is known",
            );
        }
        QuietSupport::Uncertain => {
            table_pill(
                ui,
                "Maybe",
                Tone::Warning,
                "A silent uninstall command may work",
            );
        }
        QuietSupport::Unsupported => {
            table_pill(
                ui,
                "Interactive",
                Tone::Neutral,
                "The uninstaller requires interaction",
            );
        }
        QuietSupport::Unknown => {
            table_pill(ui, "Unknown", Tone::Neutral, quiet_label(support));
        }
    }
}

/// Same interaction sense a non-selectable [`egui::Label`] uses, so a painted
/// galley stays as accessible as the widget it replaces.
fn label_sense(ui: &Ui) -> Sense {
    if ui.memory(|memory| memory.options.screen_reader) {
        Sense::focusable_noninteractive()
    } else {
        Sense::hover()
    }
}

fn mono(_ui: &Ui, text: &str, color: Color32) -> RichText {
    RichText::new(text)
        .font(FontId::monospace(11.5))
        .color(color)
}

/// Gap before each inline pill after the name (and between pills).
const PILL_GAP: f32 = 6.0;
/// Radius of the note-indicator dot at the name cell's trailing edge.
const NOTE_DOT_RADIUS: f32 = 2.0;
/// Distance from the cell's right edge to the note dot's centre.
const NOTE_DOT_INSET: f32 = 5.0;
/// Horizontal space the note dot claims: its leftmost point sits this far
/// from the cell's right edge, so name text and pills must end before it.
const NOTE_DOT_RESERVE: f32 = NOTE_DOT_INSET + NOTE_DOT_RADIUS;

/// Width trailing content claims in the name cell: every pill plus its gap,
/// and the note dot's footprint when the app has a note.
fn name_cell_reserved(pills: &[NamePill], has_note: bool) -> f32 {
    let pills_width: f32 = pills.iter().map(|pill| pill.width + PILL_GAP).sum();
    pills_width + if has_note { NOTE_DOT_RESERVE } else { 0.0 }
}

/// Width left for the name text once `reserved` is set aside. Never negative
/// and never larger than the space actually left: the old 20px floor could
/// push text into the pills/dot when the budget fell below it. That floor is
/// unreachable in the table anyway — at `NAME_MIN` (160px) with both pills
/// and a note reserved (139px) the budget is still 21px — so dropping it
/// changes no reachable layout.
fn name_text_max_width(available: f32, reserved: f32) -> f32 {
    (available - reserved).max(0.0)
}

fn name_cell(ui: &mut Ui, app: &AppEntry, model: &AppListModel) {
    let tokens = *theme::tokens(ui);
    let pills: Vec<NamePill> = name_pills(app, model, &tokens);
    let has_note = model.note_for(app).is_some();
    let reserved = name_cell_reserved(&pills, has_note);
    let available = ui.available_width();
    let font = FontId::new(12.5, theme::semibold_family());
    let measured = ui
        .painter()
        .layout_no_wrap(app.display_name.clone(), font, tokens.text);
    let max_width = name_text_max_width(available, reserved);
    let text_width = measured.size().x.min(max_width);
    let response = if measured.size().x <= max_width {
        // A name that fits is already shaped; paint that galley instead of
        // asking `Label` to shape the same string again.
        let (rect, mut response) =
            ui.allocate_exact_size(Vec2::new(text_width, 18.0), label_sense(ui));
        response.set_intrinsic_size(measured.intrinsic_size());
        ui.painter().galley(
            pos2(rect.left(), rect.center().y - measured.size().y / 2.0),
            measured,
            tokens.text,
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Label,
                ui.is_enabled(),
                app.display_name.as_str(),
            )
        });
        response
    } else {
        // Only an overlong name needs the truncating shape.
        ui.add_sized(
            [text_width, 18.0],
            egui::Label::new(theme::semibold(&app.display_name, 12.5).color(tokens.text))
                .truncate(),
        )
    };
    // Compact inline pills after the truncated name, never a suffix.
    let mut left = response.rect.right();
    for pill in pills {
        let rect = Rect::from_min_size(
            pos2(left + PILL_GAP, response.rect.center().y - 8.5),
            Vec2::new(pill.width, 17.0),
        );
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), pill.fill);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(1.0, pill.border),
            StrokeKind::Inside,
        );
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            pill.text,
            FontId::new(10.0, theme::semibold_family()),
            pill.color,
        );
        left = rect.right();
    }
    if has_note {
        let cell = ui.max_rect();
        ui.painter().circle_filled(
            pos2(cell.right() - NOTE_DOT_INSET, cell.center().y),
            NOTE_DOT_RADIUS,
            tokens.accent_text,
        );
    }
    // The name is the one value this cell truncates, so it leads the tooltip:
    // without it the full label would be unrecoverable. Build it only when the
    // tooltip is shown: this cell repaints on every pointer move.
    response.on_hover_ui(|ui| {
        ui.set_max_width(ui.spacing().tooltip_width);
        let mut tooltip = app.display_name.clone();
        tooltip.push('\n');
        match app.install_location.as_ref() {
            Some(path) => tooltip.push_str(&path.display().to_string()),
            None => tooltip.push_str(&app.id),
        }
        if app.is_orphaned {
            tooltip.push_str("\nNo registered install location");
        }
        if app.is_system_component {
            tooltip.push_str("\nSystem component");
        }
        if model.is_protected(&app.id) {
            tooltip.push_str("\nProtected from bulk uninstall");
        }
        if app.source == AppSource::AppX {
            tooltip.push_str("\nStore app");
        }
        tooltip.push_str(&format!(
            "\n{}\n{}",
            installer_label(app.installer_type),
            architecture_label(app.architecture)
        ));
        if let Some(note) = model.note_for(app) {
            tooltip.push_str("\nNote: ");
            tooltip.push_str(note);
        }
        ui.add(egui::Label::new(tooltip));
    });
}

/// One compact pill painted inline after the app name.
struct NamePill {
    text: &'static str,
    width: f32,
    fill: Color32,
    border: Color32,
    color: Color32,
}

/// The exception states a row names beside the app: protected.
///
/// `DESIGN.md` allows a badge only for the exception, so no pill appears for
/// the default state.
fn name_pills(app: &AppEntry, model: &AppListModel, tokens: &theme::Tokens) -> Vec<NamePill> {
    let mut pills = Vec::new();
    if model.is_protected(&app.id) {
        pills.push(NamePill {
            text: "Protected",
            width: 62.0,
            fill: tokens.badge_protected_bg,
            border: tokens.badge_protected_border,
            color: tokens.badge_protected_fg,
        });
    }
    pills
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::THEMES;

    fn pill(width: f32) -> NamePill {
        NamePill {
            text: "Pill",
            width,
            fill: Color32::TRANSPARENT,
            border: Color32::TRANSPARENT,
            color: Color32::TRANSPARENT,
        }
    }

    #[test]
    fn reserved_width_counts_pills_and_note_dot() {
        assert_eq!(NOTE_DOT_RADIUS, 2.0);
        assert_eq!(NOTE_DOT_INSET, 5.0);
        assert_eq!(NOTE_DOT_RESERVE, 7.0);
        assert_eq!(name_cell_reserved(&[], false), 0.0);
        assert_eq!(name_cell_reserved(&[], true), NOTE_DOT_RESERVE);
        assert_eq!(name_cell_reserved(&[pill(58.0)], false), 64.0);
        assert_eq!(name_cell_reserved(&[pill(58.0)], true), 71.0);
        assert_eq!(name_cell_reserved(&[pill(62.0)], false), 68.0);
        assert_eq!(name_cell_reserved(&[pill(62.0)], true), 75.0);
        // Both pills: 58 + 6 + 62 + 6 = 132, plus the 7px note dot.
        assert_eq!(name_cell_reserved(&[pill(58.0), pill(62.0)], false), 132.0);
        assert_eq!(name_cell_reserved(&[pill(58.0), pill(62.0)], true), 139.0);
    }

    #[test]
    fn real_pills_with_a_note_reserve_their_full_width() {
        let mut app = AppEntry::new("alpha", "Alpha", AppSource::Registry);
        app.is_orphaned = true;
        app.custom_note = Some("remember".to_owned());
        let mut model = AppListModel::default();
        model.set_apps(vec![app.clone()]);
        model.toggle_protected("alpha");

        let pills = name_pills(&app, &model, theme::tokens_for(false));
        let widths: Vec<f32> = pills.iter().map(|pill| pill.width).collect();
        assert_eq!(widths, [62.0], "Orphaned belongs in Source, not Name");
        let has_note = model.note_for(&app).is_some();
        assert!(has_note);
        assert_eq!(name_cell_reserved(&pills, has_note), 75.0);
        assert_eq!(name_cell_reserved(&pills, false), 68.0);
    }

    #[test]
    fn orphaned_source_cell_uses_the_danger_pill_in_both_themes() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::{paint, text_color, texts};

        for theme_setting in THEMES {
            let mut app = AppEntry::new("alpha", "Alpha", AppSource::Registry);
            app.is_orphaned = true;
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let shapes = paint(120.0, 40.0, theme_setting, |ui| {
                source_cell(ui, &app);
            });
            assert!(
                texts(&shapes).iter().any(|(text, _)| text == "Orphaned"),
                "{theme_setting:?}: Orphaned source label missing"
            );
            assert_eq!(
                text_color(&shapes, "Orphaned"),
                Some(tokens.badge_invalid_fg),
                "{theme_setting:?}: Orphaned pill text must use the danger foreground"
            );
            let pill = shapes.iter().find_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect)
                    if rect.fill == tokens.badge_invalid_bg
                        && rect.stroke.width == 0.0
                        && rect.corner_radius.nw == 9
                        && (rect.rect.height() - 20.0).abs() < 0.01 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            });
            assert!(
                pill.is_some(),
                "{theme_setting:?}: Orphaned must paint the shared danger pill"
            );
            let pill = pill.expect("pill rect was checked above");
            assert!(
                shapes.iter().any(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) => {
                        rect.rect == pill
                            && rect.stroke.width == 1.0
                            && rect.stroke.color == tokens.badge_invalid_border
                    }
                    _ => false,
                }),
                "{theme_setting:?}: Orphaned pill needs its danger hairline border"
            );
        }
    }

    #[test]
    fn every_source_cell_paints_its_compact_toned_pill() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::{paint, text_color, texts};

        let sources = [
            AppSource::Registry,
            AppSource::Msi,
            AppSource::AppX,
            AppSource::Winget,
            AppSource::Scoop,
            AppSource::Chocolatey,
            AppSource::Steam,
            AppSource::Epic,
            AppSource::Gog,
            AppSource::Ea,
            AppSource::Ubisoft,
            AppSource::Orphaned,
        ];
        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            for source in sources {
                let app = AppEntry::new("app", "App", source);
                let expected = tokens.source_pill(source);
                let label = source_label(source);
                let shapes = paint(180.0, 40.0, theme_setting, |ui| {
                    source_cell(ui, &app);
                });
                assert!(
                    texts(&shapes).iter().any(|(text, _)| text == label),
                    "{theme_setting:?}: {source:?} pill label missing"
                );
                assert_eq!(
                    text_color(&shapes, label),
                    Some(expected.text),
                    "{theme_setting:?}: {source:?} pill text colour mismatch"
                );
                let fill = shapes.iter().find_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == expected.fill
                            && rect.stroke.width == 0.0
                            && rect.corner_radius.nw == 9
                            && (rect.rect.height() - 20.0).abs() < 0.01 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                });
                let fill = fill.unwrap_or_else(|| {
                    panic!("{theme_setting:?}: {source:?} pill fill rectangle missing")
                });
                assert!(
                    shapes.iter().any(|clipped| match &clipped.shape {
                        egui::Shape::Rect(rect) => {
                            rect.rect == fill
                                && rect.stroke.width == 1.0
                                && rect.stroke.color == expected.border
                        }
                        _ => false,
                    }),
                    "{theme_setting:?}: {source:?} pill hairline border mismatch"
                );
            }
        }
    }

    #[test]
    fn status_rails_use_vivid_semantic_accents_with_expected_precedence() {
        use crate::state::settings::ThemeSetting;
        use rbu_core::CertificateStatus;
        use std::collections::BTreeMap;

        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let mut usable = AppEntry::new("usable", "Usable", AppSource::Registry);
            usable.uninstall_string = Some("unins000.exe".to_owned());
            let empty = AppListModel::default();

            assert_eq!(status_rail_color(tokens, &usable, &empty), None);

            let mut valid = usable.clone();
            valid.certificate_status = CertificateStatus::Valid;
            assert_eq!(
                status_rail_color(tokens, &valid, &empty),
                Some(tokens.rail_success)
            );

            let mut unsigned = usable.clone();
            unsigned.certificate_status = CertificateStatus::Unsigned;
            assert_eq!(
                status_rail_color(tokens, &unsigned, &empty),
                Some(tokens.rail_warning)
            );

            let mut orphaned = usable.clone();
            orphaned.is_orphaned = true;
            assert_eq!(
                status_rail_color(tokens, &orphaned, &empty),
                Some(tokens.rail_danger)
            );
            assert_ne!(
                status_rail_color(tokens, &orphaned, &empty),
                status_rail_color(tokens, &unsigned, &empty),
                "{theme_setting:?}: orphaned must stay distinct from unsigned"
            );

            let missing = AppEntry::new("missing", "Missing", AppSource::Registry);
            assert_eq!(
                status_rail_color(tokens, &missing, &empty),
                Some(tokens.rail_danger)
            );

            let mut invalid_cert = usable.clone();
            invalid_cert.certificate_status = CertificateStatus::Invalid;
            assert_eq!(
                status_rail_color(tokens, &invalid_cert, &empty),
                Some(tokens.rail_danger)
            );

            let mut dead = usable.clone();
            dead.id = "dead".to_owned();
            let mut dead_model = AppListModel::default();
            dead_model.set_apps(vec![dead.clone()]);
            dead_model.set_dead_registry(BTreeMap::from([("dead".to_owned(), true)]));
            assert_eq!(
                status_rail_color(tokens, &dead, &dead_model),
                Some(tokens.rail_danger)
            );

            let mut protected = usable.clone();
            protected.id = "protected".to_owned();
            protected.certificate_status = CertificateStatus::Valid;
            let mut protected_model = AppListModel::default();
            protected_model.set_apps(vec![protected.clone()]);
            protected_model.toggle_protected("protected");
            assert_eq!(
                status_rail_color(tokens, &protected, &protected_model),
                Some(tokens.rail_info),
                "{theme_setting:?}: protection accent must be visible on a valid row"
            );
        }
    }

    #[test]
    fn painted_rows_show_status_rail_and_inset_selection_rail() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::{paint, THEMES};
        use rbu_core::CertificateStatus;

        for theme_setting in THEMES {
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);
            let mut app = AppEntry::new("alpha", "Alpha", AppSource::Registry);
            app.uninstall_string = Some("unins000.exe".to_owned());
            app.certificate_status = CertificateStatus::Unsigned;
            let mut model = AppListModel::default();
            model.set_apps(vec![app]);
            model.toggle_selection("alpha");
            let mut icons = IconCache::default();
            let (requests, _service) = std::sync::mpsc::channel::<IconRequest>();
            let mut actions = Vec::new();
            let mut hover = HoverSync::default();
            let shapes = paint(960.0, 600.0, theme_setting, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        crate::ui::table::show(
                            ui,
                            &model,
                            &mut icons,
                            &requests,
                            None,
                            false,
                            crate::ui::table::TableOptions {
                                group_by: GroupBy::None,
                                collapsed_groups: &BTreeSet::new(),
                                column_visibility: ColumnVisibility::default(),
                                inspector_open: false,
                                hover_sync: &mut hover,
                                classic_row_tint: false,
                                flat_rows: None,
                            },
                            &mut actions,
                        );
                    });
            });
            let rails: Vec<(Rect, Color32, u8)> = shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect)
                        if ((rect.rect.width() - STATUS_RAIL_WIDTH).abs() < 0.1
                            || (rect.rect.width() - 3.0).abs() < 0.1)
                            && rect.rect.height() >= 20.0 =>
                    {
                        Some((rect.rect, rect.fill, rect.corner_radius.nw))
                    }
                    _ => None,
                })
                .collect();
            let status = rails
                .iter()
                .find(|(_, fill, _)| *fill == tokens.rail_warning)
                .unwrap_or_else(|| panic!("{theme_setting:?}: warning status rail missing"));
            let selection = rails
                .iter()
                .find(|(_, fill, _)| *fill == tokens.accent_text)
                .unwrap_or_else(|| panic!("{theme_setting:?}: selection rail missing"));
            assert!((status.0.width() - STATUS_RAIL_WIDTH).abs() < 0.1);
            assert!(
                (status.0.height() - ROW_HEIGHT).abs() < 0.1,
                "{theme_setting:?}: status rail must span the full row height: {status:?}"
            );
            assert_eq!(
                status.2,
                CornerRadius::ZERO.nw,
                "{theme_setting:?}: status rail corners must be square"
            );
            assert!(
                (status.0.top() - selection.0.top()).abs() < 0.1
                    && (selection.0.bottom() - status.0.bottom()).abs() < 0.1,
                "{theme_setting:?}: status rail must run edge-to-edge: {status:?} vs {selection:?}"
            );
            assert!(
                (selection.0.left() - status.0.left() - (STATUS_RAIL_WIDTH + 2.0)).abs() < 0.1,
                "{theme_setting:?}: selection rail not inset beside status rail: {selection:?} vs {status:?}"
            );
            assert!(
                selection.0.left() > status.0.right(),
                "{theme_setting:?}: selection and status rails overlap"
            );
        }
    }

    #[test]
    fn boot_cell_paints_green_enabled_red_disabled_power_icon_and_dash_when_unlinked() {
        use crate::state::startup::StartupPresence;
        use crate::test_support::{text_color, texts};

        for presence in [
            StartupPresence::Enabled(1),
            StartupPresence::Enabled(3),
            StartupPresence::Disabled,
            StartupPresence::None,
        ] {
            let ctx = egui::Context::default();
            theme::install_fonts(&ctx);
            let mut painted_tokens = None;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(300.0, 80.0),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                let tokens = *theme::tokens(ui);
                painted_tokens = Some(tokens);
                ui.allocate_ui(Vec2::new(60.0, 24.0), |ui| {
                    boot_cell(ui, presence, &tokens);
                });
            });
            let shapes = output.shapes;
            let tokens = painted_tokens.expect("tokens were captured");
            let paths: Vec<(usize, bool, Color32, f32, Rect)> = shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Path(path) if path.stroke.width > 0.0 => {
                        let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
                        let (mut top, mut bottom) = (f32::INFINITY, f32::NEG_INFINITY);
                        for point in &path.points {
                            left = left.min(point.x);
                            right = right.max(point.x);
                            top = top.min(point.y);
                            bottom = bottom.max(point.y);
                        }
                        Some((
                            path.points.len(),
                            path.closed,
                            match &path.stroke.color {
                                egui::epaint::ColorMode::Solid(color) => *color,
                                _ => Color32::TRANSPARENT,
                            },
                            path.stroke.width,
                            Rect::from_min_max(pos2(left, top), pos2(right, bottom)),
                        ))
                    }
                    _ => None,
                })
                .collect();
            if !matches!(presence, StartupPresence::None) {
                let expected = match presence {
                    StartupPresence::Enabled(_) => tokens.boot_enabled,
                    StartupPresence::Disabled => tokens.boot_disabled,
                    StartupPresence::None => tokens.text_faint,
                };
                assert_eq!(
                    paths.len(),
                    2,
                    "power icon is an open arc plus a centered stem"
                );
                assert!(
                    paths.iter().all(|(_, closed, color, width, _)| !*closed
                        && (*width - 1.5).abs() < 0.01
                        && *color == expected),
                    "power icon stroke mismatch for {presence:?}: {paths:?}"
                );
                assert!(
                    paths.iter().any(|(points, _, _, _, _)| *points > 10),
                    "power icon arc is missing"
                );
                let stem = paths
                    .iter()
                    .find(|(points, _, _, _, _)| *points == 2)
                    .expect("power icon stem is missing");
                let bounds = paths
                    .iter()
                    .fold(None::<Rect>, |bounds, (_, _, _, _, rect)| {
                        Some(match bounds {
                            Some(existing) => existing.union(*rect),
                            None => *rect,
                        })
                    })
                    .expect("power icon has painted bounds");
                assert!(
                    (bounds.center().x - stem.4.center().x).abs() < 0.01,
                    "power icon stem is not centered: {stem:?} in {bounds:?}"
                );
                assert!(
                    (bounds.width() - 9.0).abs() < 0.05 && (bounds.height() - 10.5).abs() < 0.05,
                    "power icon proportions drifted: {bounds:?}"
                );
            }
            let painted_text = texts(&shapes);
            match presence {
                StartupPresence::None => {
                    assert!(paths.is_empty());
                    assert!(painted_text.iter().any(|(text, _)| text == "—"));
                    assert_eq!(text_color(&shapes, "—"), Some(tokens.text_faint));
                }
                StartupPresence::Enabled(_) | StartupPresence::Disabled => {
                    assert!(!painted_text.iter().any(|(text, _)| text == "—"));
                }
            }
        }
        assert_eq!(
            boot_tooltip(StartupPresence::Enabled(1)),
            "Starts with Windows (1 enabled)"
        );
        assert_eq!(
            boot_tooltip(StartupPresence::Enabled(4)),
            "Starts with Windows (4 enabled)"
        );
        assert_eq!(
            boot_tooltip(StartupPresence::Disabled),
            "Startup entry disabled"
        );
        assert_eq!(
            boot_tooltip(StartupPresence::None),
            "No startup entry linked"
        );
    }

    #[test]
    fn text_budget_never_invades_the_reserve() {
        // Worst case at the column minimum: 160 - 139 = 21px for the name.
        assert_eq!(name_text_max_width(NAME_MIN, 139.0), 21.0);
        assert_eq!(name_text_max_width(159.0, 139.0), 20.0);
        // Extreme widths truncate the text rather than overlapping.
        assert_eq!(name_text_max_width(100.0, 139.0), 0.0);
        assert_eq!(name_text_max_width(0.0, 7.0), 0.0);

        for (pills, has_note) in [
            (vec![pill(58.0), pill(62.0)], true),
            (vec![pill(58.0), pill(62.0)], false),
            (vec![pill(58.0)], true),
            (vec![], true),
            (vec![], false),
        ] {
            let reserved = name_cell_reserved(&pills, has_note);
            for step in 0..=44 {
                let available = NAME_MIN + step as f32 * 10.0;
                let budget = name_text_max_width(available, reserved);
                assert!(
                    budget + reserved <= available + 0.01,
                    "available {available}: budget {budget} + reserved {reserved} overflows"
                );
                assert!(budget >= 20.0, "available {available}: budget {budget}");
            }
        }
    }

    /// Regression for the note dot painting over the trailing pill/name:
    /// at the 160px column minimum with both pills and a note, the dot must
    /// start at or after the last pill's right edge, and the (truncated)
    /// name text must end before the dot.
    #[test]
    fn note_dot_clears_pills_and_name_at_name_min_in_both_themes() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::{paint, texts};

        for theme_setting in THEMES {
            let mut app = AppEntry::new(
                "alpha",
                "A very long application name that cannot fit",
                AppSource::Registry,
            );
            app.is_orphaned = true;
            app.custom_note = Some("remember the milk".to_owned());
            let mut model = AppListModel::default();
            model.set_apps(vec![app.clone()]);
            model.toggle_protected("alpha");
            let tokens = theme::tokens_for(theme_setting == ThemeSetting::Dark);

            let shapes = paint(NAME_MIN, 48.0, theme_setting, |ui| {
                name_cell(ui, &app, &model);
            });

            let dot = shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Circle(circle)
                        if circle.fill == tokens.accent_text
                            && (circle.radius - NOTE_DOT_RADIUS).abs() < 0.01 =>
                    {
                        Some(Rect::from_center_size(
                            circle.center,
                            Vec2::new(2.0 * NOTE_DOT_RADIUS, 2.0 * NOTE_DOT_RADIUS),
                        ))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{theme_setting:?}: note dot missing"));

            let mut pill_rights = Vec::new();
            for clipped in &shapes {
                let egui::Shape::Rect(rect) = &clipped.shape else {
                    continue;
                };
                if rect.corner_radius.nw == 4
                    && (rect.rect.height() - 17.0).abs() < 0.5
                    && rect.fill == tokens.badge_protected_bg
                {
                    pill_rights.push(rect.rect.right());
                }
            }
            assert_eq!(
                pill_rights.len(),
                1,
                "{theme_setting:?}: expected only the Protected name pill, got rights {pill_rights:?}"
            );
            let pill_right = pill_rights.iter().copied().reduce(f32::max).unwrap_or(0.0);
            assert!(
                dot.left() + 0.5 >= pill_right,
                "{theme_setting:?}: note dot starts at {:.1}, last pill ends at {:.1}",
                dot.left(),
                pill_right
            );

            let painted = texts(&shapes);
            assert!(
                !painted.iter().any(|(text, _)| text == "Orphaned"),
                "{theme_setting:?}: Orphaned must not render inline in Name"
            );
            for (text, rect) in painted {
                if text == "Protected" {
                    continue;
                }
                assert!(
                    rect.right() <= dot.left() + 0.5,
                    "{theme_setting:?}: name text {text:?} ends at {:.1}, \
                     note dot starts at {:.1}",
                    rect.right(),
                    dot.left()
                );
            }
        }
    }
}

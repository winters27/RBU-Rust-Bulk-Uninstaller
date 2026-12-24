//! Status bar: tab-aware counts, shown footprint, on disk selection
//! wording, clickable mode pills, and the transient status message.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModePillTone {
    Accent,
    Success,
    Neutral,
    Disabled,
}

fn mode_pill(
    ui: &mut egui::Ui,
    label: &str,
    tone: ModePillTone,
    clickable: bool,
    tooltip: &str,
) -> egui::Response {
    let tokens = *theme::tokens(ui);
    let font = egui::FontId::proportional(11.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, tokens.text);
    let width = (galley.size().x + 16.0).max(36.0).ceil();
    let sense = if clickable {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::new(width, 24.0), sense);
    let pill = egui::Rect::from_center_size(rect.center(), egui::Vec2::new(width, 20.0));
    let (fill, stroke, color) = match tone {
        ModePillTone::Accent => (
            tokens.accent_soft,
            egui::Stroke::new(1.0, tokens.accent_border),
            tokens.accent_text,
        ),
        ModePillTone::Success => (
            tokens.success_soft,
            egui::Stroke::new(1.0, tokens.success_border),
            tokens.success,
        ),
        ModePillTone::Neutral => (
            tokens.sunken,
            egui::Stroke::new(1.0, tokens.border),
            tokens.text_muted,
        ),
        ModePillTone::Disabled => (
            tokens.sunken,
            egui::Stroke::new(1.0, tokens.border),
            tokens.text_faint,
        ),
    };
    let (fill, stroke) = if clickable && response.hovered() {
        (
            if tone == ModePillTone::Accent {
                tokens.accent_tint
            } else {
                tokens.hover
            },
            egui::Stroke::new(1.0, tokens.control_border_hover),
        )
    } else {
        (fill, stroke)
    };
    ui.painter().rect(
        pill,
        egui::CornerRadius::same(9),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );
    let text_color = color;
    ui.painter()
        .galley(pill.center() - galley.size() / 2.0, galley, text_color);
    if clickable {
        ui::focus_ring(ui, &response, 9);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        response.on_hover_text(tooltip)
    } else {
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label));
        response.on_hover_text(tooltip)
    }
}

/// Paints the summary on the left and gives the remaining row to the
/// right-to-left controls. The right group gets its own clipped allocation so
/// an oversized status message or pill cluster can never intrude over the
/// summary or shift the panel's left clip edge into the first characters.
fn status_bar_row(
    ui: &mut egui::Ui,
    summary: &str,
    selection: Option<&str>,
    selection_clickable: bool,
    selection_active: bool,
    scanning: bool,
    add_right: impl FnOnce(&mut egui::Ui),
) -> Option<egui::Rect> {
    let tokens = *theme::tokens(ui);
    let row_width = ui.available_width();
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.set_min_width(row_width);
        ui.set_max_width(row_width);
        ui.label(
            egui::RichText::new(summary)
                .size(11.0)
                .color(tokens.text_muted),
        );
        if let Some(selection) = selection {
            ui.label(egui::RichText::new("·").size(11.0).color(tokens.text_faint));
            if selection_clickable {
                let galley = ui.painter().layout_no_wrap(
                    selection.to_owned(),
                    egui::FontId::proportional(11.0),
                    tokens.text_muted,
                );
                let width = (galley.size().x + 8.0).ceil();
                let (rect, response) =
                    ui.allocate_exact_size(egui::Vec2::new(width, 20.0), egui::Sense::click());
                let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                let radius = egui::CornerRadius::same(4);
                if selection_active {
                    ui.painter().rect_filled(rect, radius, tokens.accent_soft);
                } else if response.hovered() {
                    ui.painter().rect_filled(rect, radius, tokens.overlay_hover);
                }
                ui.painter().galley(
                    egui::pos2(rect.left() + 4.0, rect.center().y - galley.size().y / 2.0),
                    galley,
                    tokens.text_muted,
                );
                ui::focus_ring(ui, &response, 4);
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        format!("{selection}. View selected apps."),
                    )
                });
                let response = response.on_hover_text("View selected apps");
                if response.clicked() {
                    clicked = Some(rect);
                }
            } else {
                ui.label(
                    egui::RichText::new(selection)
                        .size(11.0)
                        .color(tokens.text_muted),
                );
            }
        }
        if scanning {
            ui.add(egui::Spinner::new().size(12.0));
            ui.label(
                egui::RichText::new("Scanning installed apps…")
                    .size(11.0)
                    .color(tokens.accent_text),
            );
        }
        let remaining = ui.available_width().max(0.0);
        ui.allocate_ui_with_layout(
            egui::Vec2::new(remaining, 24.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                add_right(ui);
            },
        );
    });
    clicked
}

impl RbuApp {
    pub(super) fn bottom_bar(&mut self, root: &mut egui::Ui) {
        let tokens = *theme::tokens(root);
        let dark = root.visuals().dark_mode;
        let footer_fill = if dark { tokens.sunken } else { tokens.bg_panel };
        let divider = if dark { tokens.border } else { tokens.divider };
        let frame = egui::Frame::new()
            .fill(footer_fill)
            .inner_margin(egui::Margin {
                left: 12,
                right: 12,
                top: 0,
                bottom: 4,
            });
        egui::Panel::bottom("status-bar")
            .frame(frame)
            .show_separator_line(false)
            .show(root, |ui| {
                let rect = ui.max_rect();
                // The top edge carries the hairline; the 4px inset moves inside.
                ui.painter().hline(
                    rect.x_range(),
                    rect.top() + 0.5,
                    egui::Stroke::new(1.0, divider),
                );
                ui.add_space(4.0);
                // 4px inset + 22px content keeps the DESIGN 26px status bar.
                ui.set_min_height(22.0);
                let summary = match self.tab {
                    Tab::Applications => format_shown_summary(
                        self.model.visible_count(),
                        self.model.apps.len(),
                        self.model.sized_visible(),
                        self.model.visible_total_bytes(),
                    ),
                    Tab::Startup => match self.startup.listing.as_ref() {
                        None => "Loading startup entries…".to_owned(),
                        Some(listing) => {
                            let enabled =
                                listing.entries.iter().filter(|entry| entry.enabled).count();
                            let total = listing.entries.len();
                            let filtered = !self.startup.query.is_empty()
                                || self.startup.filters.active_count() > 0;
                            let shown = self.startup.row_count();
                            startup_summary(shown, total, enabled, filtered)
                        }
                    },
                    Tab::Hidden => format!(
                        "{} hidden · {} shown",
                        self.model.hidden_count(),
                        self.model.visible_count()
                    ),
                };
                let (selected, selected_bytes) = match self.tab {
                    Tab::Applications | Tab::Hidden => (
                        self.model.selected_count(),
                        Some(self.model.selected_size_bytes()),
                    ),
                    Tab::Startup => (self.startup.selection.count(), None),
                };
                let selection = (selected > 0).then(|| selection_summary(selected, selected_bytes));
                let selection_clickable =
                    matches!(self.tab, Tab::Applications | Tab::Hidden) && selected > 0;
                let selection_open = self.selected_popover.is_open();
                let anchor = status_bar_row(
                    ui,
                    &summary,
                    selection.as_deref(),
                    selection_clickable,
                    selection_open,
                    self.scanning,
                    |ui| {
                    let show_hint = ui.ctx().content_rect().width() >= 900.0;
                    if show_hint {
                        ui.label(
                            egui::RichText::new("F5 rescan  ·  Ctrl+F search")
                                .size(11.0)
                                .color(tokens.text_faint),
                        );
                    }
                    if let Some(status) = &self.status {
                        if status.at.elapsed() < Duration::from_secs(10) {
                            let color = if status.error {
                                tokens.danger
                            } else {
                                tokens.success
                            };
                            ui.label(egui::RichText::new("●").size(8.0).color(color));
                            let label = egui::Label::new(
                                egui::RichText::new(&status.text).size(11.0).color(color),
                            )
                            .truncate();
                            ui.add(label).on_hover_text(&status.text);
                        }
                    }

                    ui.add_space(4.0);
                    // Right-to-left: add Admin first so the visual order is
                    // Quiet | Restore Point | Admin.
                    let can_elevate = !self.wizard.open && !self.scanning;
                    if self.elevated {
                        mode_pill(
                            ui,
                            "Admin",
                            ModePillTone::Success,
                            false,
                            "Running with administrator rights",
                        );
                    } else if can_elevate {
                        if mode_pill(
                            ui,
                            "Admin",
                            ModePillTone::Accent,
                            true,
                            "Restart with administrator rights for machine-wide apps",
                        )
                        .clicked()
                        {
                            self.restart_elevated();
                        }
                    } else {
                        mode_pill(
                            ui,
                            "Admin",
                            ModePillTone::Disabled,
                            false,
                            "Wait for the current operation to finish",
                        );
                    }
                    let restore_on = self.wizard_prefs.restore_point;
                    let restore = mode_pill(
                        ui,
                        "Restore Point",
                        if restore_on {
                            ModePillTone::Accent
                        } else {
                            ModePillTone::Neutral
                        },
                        true,
                        if restore_on {
                            "Create restore point is on for new uninstall runs · click to toggle"
                        } else {
                            "Create restore point is off for new uninstall runs · click to toggle"
                        },
                    );
                    if restore.clicked() {
                        self.wizard_prefs.restore_point = !self.wizard_prefs.restore_point;
                        self.settings_dirty = true;
                    }
                    let quiet_on = self.wizard_prefs.quiet;
                    let quiet = mode_pill(
                        ui,
                        "Quiet",
                        if quiet_on {
                            ModePillTone::Accent
                        } else {
                            ModePillTone::Neutral
                        },
                        true,
                        if quiet_on {
                            "Quiet mode is on for new uninstall runs · click to toggle"
                        } else {
                            "Quiet mode is off for new uninstall runs · click to toggle"
                        },
                    );
                    if quiet.clicked() {
                        self.wizard_prefs.quiet = !self.wizard_prefs.quiet;
                        self.settings_dirty = true;
                    }
                    },
                );
                if let Some(anchor) = anchor {
                    self.selected_popover.toggle(anchor);
                }
            });
    }
}

pub(super) fn startup_summary(
    shown: usize,
    total: usize,
    enabled: usize,
    filtered: bool,
) -> String {
    if filtered {
        format!("{shown} shown / {total} startup items · {enabled} enabled")
    } else {
        format!("{enabled} enabled · {total} startup items")
    }
}

/// Applications summary: shown count with known footprint when at least one
/// visible row reports a size, followed by the total row count.
pub(super) fn format_shown_summary(
    shown: usize,
    total: usize,
    sized_visible: usize,
    total_bytes: u64,
) -> String {
    if sized_visible > 0 {
        format!(
            "{shown} shown ({}) · {total} total",
            format_size(Some(total_bytes))
        )
    } else {
        format!("{shown} shown · {total} total")
    }
}

/// Applications and Hidden include the selected byte total with explicit
/// on disk wording; Startup entries have no size, so they stay count-only.
fn selection_summary(count: usize, bytes: Option<u64>) -> String {
    match bytes {
        Some(bytes) => format!("{count} selected ({} on disk)", format_size(Some(bytes))),
        None => format!("{count} selected"),
    }
}

#[cfg(test)]
mod tests {
    use super::{format_shown_summary, selection_summary};

    #[test]
    fn selection_summary_omits_size_only_for_startup() {
        assert_eq!(
            selection_summary(3, Some(2_048)),
            "3 selected (2.0 KB on disk)"
        );
        assert_eq!(selection_summary(3, None), "3 selected");
    }

    #[test]
    fn shown_summary_includes_footprint_only_when_rows_are_sized() {
        assert_eq!(
            format_shown_summary(247, 518, 118, 24_600_000_000),
            "247 shown (22.9 GB) · 518 total"
        );
        assert_eq!(
            format_shown_summary(247, 518, 0, 0),
            "247 shown · 518 total"
        );
    }

    #[test]
    fn summary_text_starts_inside_the_visible_left_margin() {
        use super::{startup_summary, status_bar_row};
        use crate::test_support::{paint, THEMES};

        let summaries = [
            format_shown_summary(284, 518, 118, 24_600_000_000),
            startup_summary(30, 50, 30, false),
            "0 hidden · 284 shown".to_owned(),
        ];
        for width in [1280.0_f32, 960.0] {
            for theme_setting in THEMES {
                for summary in &summaries {
                    let shapes = paint(width, 720.0, theme_setting, |ui| {
                        let tokens = *crate::theme::tokens(ui);
                        egui::Panel::top("top-bar")
                            .frame(egui::Frame::new().inner_margin(egui::Margin {
                                left: 12,
                                right: 0,
                                top: 0,
                                bottom: 0,
                            }))
                            .show_separator_line(false)
                            .show(ui, |ui| {
                                ui.label("RBU");
                            });
                        let frame =
                            egui::Frame::new()
                                .fill(tokens.sunken)
                                .inner_margin(egui::Margin {
                                    left: 12,
                                    right: 12,
                                    top: 0,
                                    bottom: 4,
                                });
                        egui::Panel::bottom("status-bar")
                            .frame(frame)
                            .show_separator_line(false)
                            .show(ui, |ui| {
                                ui.add_space(4.0);
                                ui.set_min_height(22.0);
                                status_bar_row(ui, summary, None, false, false, false, |ui| {
                                    // Deliberately oversized right side: it must be
                                    // clipped to its own region, never overpaint or
                                    // shift the left summary.
                                    ui.label("Target Window armed — move over a window and press Space, or drag and release");
                                    ui.label("F5 rescan  ·  Ctrl+F search");
                                    ui.add_space(4.0);
                                    for label in ["Admin", "Restore Point", "Quiet"] {
                                        let galley = ui.painter().layout_no_wrap(
                                            label.to_owned(),
                                            egui::FontId::proportional(11.0),
                                            tokens.text,
                                        );
                                        let pill_width = (galley.size().x + 16.0).max(36.0).ceil();
                                        let _ = ui.allocate_exact_size(
                                            egui::Vec2::new(pill_width, 24.0),
                                            egui::Sense::click(),
                                        );
                                    }
                                });
                            });
                    });

                    let (summary_shape, summary_clip) = shapes
                        .iter()
                        .find_map(|clipped| match &clipped.shape {
                            egui::Shape::Text(text) if text.galley.text() == summary => {
                                Some((text, clipped.clip_rect))
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("missing summary {summary:?}"));
                    let summary_rect =
                        egui::Rect::from_min_size(summary_shape.pos, summary_shape.galley.size());
                    assert!(
                        summary_rect.left() >= 12.0 - 0.5,
                        "width {width}, {theme_setting:?}: summary starts left of the 12px inset: {summary_rect:?}"
                    );
                    assert!(
                        summary_rect.left() >= summary_clip.left() - 0.5
                            && summary_rect.right() <= summary_clip.right() + 0.5,
                        "width {width}, {theme_setting:?}: summary {summary:?} is clipped: {summary_rect:?} / {summary_clip:?}"
                    );
                    for clipped in &shapes {
                        let egui::Shape::Text(text) = &clipped.shape else {
                            continue;
                        };
                        if text.galley.text() == summary
                            || clipped.clip_rect.bottom() <= summary_rect.top()
                        {
                            continue;
                        }
                        assert!(
                            clipped.clip_rect.left() >= summary_rect.right() - 0.5,
                            "width {width}, {theme_setting:?}: right-side text {:?} can overpaint summary: clip {:?} vs summary {:?}",
                            text.galley.text(),
                            clipped.clip_rect,
                            summary_rect
                        );
                    }
                }
            }
        }
    }

    fn painted_text_center(shapes: &[egui::epaint::ClippedShape], label: &str) -> egui::Pos2 {
        shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == label => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()).center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing status text {label:?}"))
    }

    #[test]
    fn clickable_selection_segment_returns_anchor_and_preserves_summary_guard() {
        use super::status_bar_row;
        use crate::state::settings::ThemeSetting;
        use crate::test_support::{paint, THEMES};
        use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};

        let summary = format_shown_summary(284, 518, 118, 24_600_000_000);
        let selection = "2 selected (4.0 KB on disk)";
        for theme_setting in THEMES {
            for width in [1280.0_f32, 960.0, 640.0] {
                let shapes = paint(width, 720.0, theme_setting, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            left: 12,
                            right: 12,
                            top: 0,
                            bottom: 0,
                        })
                        .show(ui, |ui| {
                            status_bar_row(
                                ui,
                                &summary,
                                Some(selection),
                                true,
                                false,
                                false,
                                |ui| {
                                    ui.label("F5 rescan  ·  Ctrl+F search");
                                    ui.label(
                                        "Target Window armed — move over a window and press Space, or drag and release",
                                    );
                                },
                            );
                        });
                });
                let (summary_shape, summary_clip) = shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) if text.galley.text() == summary => {
                            Some((text, clipped.clip_rect))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing summary {summary:?}"));
                let summary_rect =
                    Rect::from_min_size(summary_shape.pos, summary_shape.galley.size());
                assert!(summary_rect.left() >= 12.0 - 0.5);
                assert!(
                    summary_rect.left() >= summary_clip.left() - 0.5
                        && summary_rect.right() <= summary_clip.right() + 0.5,
                    "{theme_setting:?}/{width}: summary clipped: {summary_rect:?} / {summary_clip:?}"
                );
                let (selection_shape, selection_clip) = shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) if text.galley.text() == selection => {
                            Some((text, clipped.clip_rect))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing selection {selection:?}"));
                let selection_rect =
                    Rect::from_min_size(selection_shape.pos, selection_shape.galley.size());
                assert!(
                    selection_rect.left() >= selection_clip.left() - 0.5
                        && selection_rect.right() <= selection_clip.right() + 0.5,
                    "{theme_setting:?}/{width}: selection clipped: {selection_rect:?} / {selection_clip:?}"
                );
                for clipped in &shapes {
                    let egui::Shape::Text(text) = &clipped.shape else {
                        continue;
                    };
                    if text.galley.text() == summary
                        || text.galley.text() == selection
                        || text.galley.text() == "·"
                        || clipped.clip_rect.bottom() <= summary_rect.top()
                    {
                        continue;
                    }
                    assert!(
                        clipped.clip_rect.left() >= summary_rect.right() - 0.5,
                        "{theme_setting:?}/{width}: right text {:?} can overpaint summary",
                        text.galley.text()
                    );
                }
            }
        }

        // Click the selection segment and prove it returns its painted anchor.
        let ctx = Context::default();
        crate::theme::install_fonts(&ctx);
        let mut applied_theme = None;
        let mut applied_dark = None;
        crate::theme::apply(
            &ctx,
            ThemeSetting::Light,
            &mut applied_theme,
            &mut applied_dark,
        );
        let active = ctx.theme();
        let mut style = (*ctx.style_of(active)).clone();
        style.animation_time = 0.0;
        ctx.set_style_of(active, style);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(960.0, 480.0));
        let frame = |events: Vec<Event>| {
            let mut anchor = None;
            let full = ctx.run_ui(
                RawInput {
                    screen_rect: Some(rect),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::Panel::bottom("status-bar-test")
                        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 0)))
                        .show(ui, |ui| {
                            anchor = status_bar_row(
                                ui,
                                &summary,
                                Some(selection),
                                true,
                                false,
                                false,
                                |_ui| {},
                            );
                        });
                },
            );
            (full.shapes, anchor)
        };
        let _ = frame(Vec::new());
        let (shapes, _) = frame(Vec::new());
        let pos = painted_text_center(&shapes, selection);
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let _ = frame(vec![Event::PointerMoved(pos)]);
        let _ = frame(vec![button(true)]);
        let (_, anchor) = frame(vec![button(false)]);
        let anchor = anchor.expect("clicking the selection segment must return its anchor rect");
        assert!(
            anchor.contains(pos),
            "anchor must cover the clicked text: {anchor:?}"
        );
    }
}

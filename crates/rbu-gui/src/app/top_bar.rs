//! Title bar and status bar: brand densities, the theme menu, the admin
//! control, and the density arithmetic both bars share.

use super::*;

impl RbuApp {
    pub(super) fn top_bar(&mut self, root: &mut egui::Ui) {
        let tokens = *theme::tokens(root);
        let divider = if root.visuals().dark_mode {
            tokens.border
        } else {
            tokens.divider
        };
        let maximized = root
            .ctx()
            .input(|i| i.viewport().maximized.unwrap_or(false));
        let frame = egui::Frame::new()
            .fill(tokens.canvas)
            .inner_margin(egui::Margin {
                left: 12,
                right: 0,
                top: 0,
                bottom: 0,
            });
        egui::Panel::top("top-bar")
            .frame(frame)
            .show_separator_line(false)
            .show(root, |ui| {
                let rect = ui.max_rect();
                // Opaque hairline: the title bar owns its separation, not the frame stroke.
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() - 0.5,
                    egui::Stroke::new(1.0, divider),
                );
                let drag = ui.interact(
                    rect,
                    egui::Id::new("titlebar-drag"),
                    // Non-focusable click+drag: keeps the bar draggable without
                    // inserting an invisible Tab stop before the real controls.
                    egui::Sense::CLICK | egui::Sense::DRAG,
                );
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), ui::chrome::BAR_HEIGHT),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        // Brand density follows the window, not the panel: the top
                        // bar has already consumed its margins here.
                        let density = top_bar_density(ui.ctx().content_rect().width());
                        let compact = density != TopBarDensity::Full;
                        ui.add(
                            egui::Image::new(&self.app_icon)
                                .fit_to_exact_size(egui::vec2(20.0, 20.0)),
                        );
                        ui.add_space(8.0);
                        let brand = ui
                            .add(egui::Label::new(theme::semibold("RBU", 13.5)).selectable(false));
                        if density == TopBarDensity::Tight {
                            brand.on_hover_text("Rust Bulk Uninstaller");
                        }
                        if density != TopBarDensity::Tight {
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new("Rust Bulk Uninstaller")
                                        .size(12.0)
                                        .color(tokens.text_muted),
                                )
                                .selectable(false),
                            );
                        }
                        if density == TopBarDensity::Full {
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("v{}", update::current_version()))
                                        .font(egui::FontId::monospace(11.0))
                                        .color(tokens.text_faint),
                                )
                                .selectable(false),
                            );
                        }
                        ui.add_space(10.0);
                        let (rule, _) =
                            ui.allocate_exact_size(egui::vec2(1.0, 16.0), egui::Sense::hover());
                        ui.painter().rect_filled(rule, 0.0, divider);
                        ui.add_space(10.0);

                        let apps = ui::nav_tab(
                            ui,
                            self.tab == Tab::Applications,
                            "Applications",
                            "Manage installed applications",
                        );
                        if apps.clicked() && !self.wizard.open {
                            self.change_tab(Tab::Applications);
                        }
                        ui.add_space(2.0);
                        let startup = ui::nav_tab(
                            ui,
                            self.tab == Tab::Startup,
                            "Startup",
                            "Manage startup entries",
                        );
                        if startup.clicked() && !self.wizard.open {
                            self.change_tab(Tab::Startup);
                        }
                        ui.add_space(2.0);
                        let hidden_count = self.model.hidden_count();
                        let hidden_label = if hidden_count > 0 {
                            format!("Hidden · {hidden_count}")
                        } else {
                            "Hidden".to_owned()
                        };
                        let hidden = ui::nav_tab(
                            ui,
                            self.tab == Tab::Hidden,
                            &hidden_label,
                            "Apps you hid from the main list",
                        );
                        if hidden.clicked() && !self.wizard.open {
                            self.change_tab(Tab::Hidden);
                        }
                        ui.add_space(6.0);
                        let menu = ui::tools::menu(
                            ui,
                            &mut self.tools,
                            &mut self.history_ui,
                            ui::tools::MenuContext {
                                commands: &self.command_tx,
                                wizard_open: self.wizard.open,
                                can_scan: self.apps_loaded && !self.scanning,
                                history_ready: self.history.is_some(),
                                selected: self.model.selected_count(),
                            },
                        );
                        if menu.find_leftovers {
                            self.wizard.open_finder();
                        }
                        if menu.export {
                            self.open_export();
                        }
                        if menu.save_preset {
                            self.open_save_preset();
                        }
                        if menu.load_preset {
                            self.open_load_preset();
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if let Some(action) = ui::chrome::window_controls(ui, maximized) {
                                let command = match action {
                                    WindowAction::Minimize => {
                                        egui::ViewportCommand::Minimized(true)
                                    }
                                    WindowAction::ToggleMaximize => {
                                        egui::ViewportCommand::Maximized(!maximized)
                                    }
                                    WindowAction::Close => egui::ViewportCommand::Close,
                                };
                                ui.ctx().send_viewport_cmd(command);
                            }
                            ui.add_space(2.0);

                            if let Some(update) = &self.update {
                                ui.add_space(if compact { 6.0 } else { 8.0 });
                                let pill = ui
                                    .add_enabled_ui(!self.wizard.open, |ui| {
                                        ui.scope(|ui| {
                                            let widgets = &mut ui.style_mut().visuals.widgets;
                                            widgets.noninteractive.weak_bg_fill =
                                                tokens.accent_soft;
                                            widgets.inactive.weak_bg_fill = tokens.accent_soft;
                                            widgets.hovered.weak_bg_fill = tokens.accent_tint;
                                            widgets.active.weak_bg_fill = tokens.accent_tint;
                                            for state in [
                                                &mut widgets.noninteractive,
                                                &mut widgets.inactive,
                                                &mut widgets.hovered,
                                                &mut widgets.active,
                                            ] {
                                                state.bg_stroke =
                                                    egui::Stroke::new(1.0, tokens.accent_border);
                                                state.corner_radius = egui::CornerRadius::same(9);
                                            }
                                            let label = if compact {
                                                "Update".to_owned()
                                            } else {
                                                format!("Update v{}", update.latest)
                                            };
                                            ui.add(
                                                egui::Button::new(
                                                    theme::semibold(label, 11.5)
                                                        .color(tokens.accent_text),
                                                )
                                                .corner_radius(egui::CornerRadius::same(9))
                                                .min_size(egui::vec2(0.0, 22.0)),
                                            )
                                        })
                                        .inner
                                    })
                                    .inner;
                                let tip = if self.wizard.open {
                                    "Wait for the current uninstall run to finish".to_owned()
                                } else {
                                    format!(
                                        "Update available: v{} → v{} (opens the update window)",
                                        update::current_version(),
                                        update.latest
                                    )
                                };
                                if pill.on_hover_text(tip).clicked() {
                                    let info = update.clone();
                                    self.update_ui.begin(info);
                                }
                            }

                            ui.add_space(if compact { 6.0 } else { 8.0 });
                            self.settings_button(ui);
                            ui.add_space(if compact { 6.0 } else { 8.0 });
                            self.theme_menu(ui);
                            ui.add_space(if compact { 6.0 } else { 8.0 });
                            if self.elevated {
                                self.administrator_pill(ui);
                            } else {
                                let can_elevate = !self.wizard.open && !self.scanning;
                                let label = if compact {
                                    "Elevate"
                                } else {
                                    "Restart as admin"
                                };
                                let elevate = ui
                                    .add_enabled_ui(can_elevate, |ui| admin_button(ui, label))
                                    .inner;
                                if elevate
                                    .on_hover_text(
                                        "Restart with administrator rights for machine-wide apps",
                                    )
                                    .clicked()
                                {
                                    self.restart_elevated();
                                }
                            }
                        });
                    },
                );
                if drag.drag_started() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if drag.double_clicked() {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                }
            });
    }

    /// Compact ghost theme trigger: painted glyph + name + chevron, no combo box.
    /// 28×28 ghost gear that opens the dedicated Settings modal.
    pub(super) fn settings_button(&mut self, ui: &mut egui::Ui) {
        let tokens = *theme::tokens(ui);
        let enabled = !self.wizard.open;
        let (rect, response) =
            ui.allocate_exact_size(egui::Vec2::splat(28.0), egui::Sense::click());
        let hovered = enabled && response.hovered();
        let pressed = enabled && response.is_pointer_button_down_on();
        let (fill, stroke) = if !enabled {
            (egui::Color32::TRANSPARENT, egui::Stroke::NONE)
        } else if pressed {
            (tokens.pressed, egui::Stroke::new(1.0, tokens.border_strong))
        } else if hovered {
            (tokens.hover, egui::Stroke::new(1.0, tokens.border_strong))
        } else {
            (egui::Color32::TRANSPARENT, egui::Stroke::NONE)
        };
        ui.painter().rect(
            rect,
            egui::CornerRadius::same(6),
            fill,
            stroke,
            egui::StrokeKind::Inside,
        );
        let color = if enabled {
            tokens.text_muted
        } else {
            tokens.text_faint
        };
        let center = rect.center();
        let gear_stroke = egui::Stroke::new(1.3, color);
        ui.painter().circle_stroke(center, 5.2, gear_stroke);
        ui.painter().circle_stroke(center, 2.0, gear_stroke);
        for step in 0..8 {
            let angle = std::f32::consts::TAU * step as f32 / 8.0;
            let direction = egui::vec2(angle.cos(), angle.sin());
            ui.painter().line_segment(
                [center + direction * 5.0, center + direction * 6.8],
                gear_stroke,
            );
        }
        ui::focus_ring(ui, &response, 6);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, "Settings")
        });
        let response = if enabled {
            response.on_hover_text("Settings")
        } else {
            response.on_disabled_hover_text("Finish the current uninstall first")
        };
        if enabled && response.clicked() {
            self.settings_modal_open = true;
        }
    }

    pub(super) fn theme_menu(&mut self, ui: &mut egui::Ui) {
        let tokens = *theme::tokens(ui);
        let active = self.pending_theme.unwrap_or(self.theme);
        let name = match active {
            ThemeSetting::System => "System",
            ThemeSetting::Light => "Light",
            ThemeSetting::Dark => "Dark",
        };
        let font = egui::FontId::proportional(12.0);
        let galley = ui
            .painter()
            .layout_no_wrap(name.to_owned(), font, tokens.text_muted);
        let glyph = 14.0;
        let width = 8.0 + glyph + 6.0 + galley.size().x + 6.0 + 6.0 + 8.0;
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::click());
        let hovered = response.hovered();
        if hovered || response.is_pointer_button_down_on() {
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(6),
                if response.is_pointer_button_down_on() {
                    tokens.overlay_pressed
                } else {
                    tokens.overlay_hover
                },
            );
        }
        let center_y = rect.center().y;
        paint_theme_glyph(
            ui,
            egui::pos2(rect.left() + 8.0 + glyph / 2.0, center_y),
            active,
        );
        ui.painter().galley(
            egui::pos2(
                rect.left() + 8.0 + glyph + 6.0,
                center_y - galley.size().y / 2.0,
            ),
            galley,
            tokens.text_muted,
        );
        let chevron_x = rect.right() - 8.0 - 3.0;
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(chevron_x - 3.0, center_y - 1.5),
                egui::pos2(chevron_x + 3.0, center_y - 1.5),
                egui::pos2(chevron_x, center_y + 1.5),
            ],
            tokens.text_faint,
            egui::Stroke::NONE,
        ));
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                egui::CornerRadius::same(5),
                egui::Stroke::new(1.5, tokens.focus),
                egui::StrokeKind::Inside,
            );
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, format!("Theme: {name}"))
        });
        let mut selected = active;
        egui::Popup::menu(&response).show(|ui| {
            ui.set_min_width(150.0);
            ui.selectable_value(&mut selected, ThemeSetting::System, "System");
            ui.selectable_value(&mut selected, ThemeSetting::Light, "Light");
            ui.selectable_value(&mut selected, ThemeSetting::Dark, "Dark");
        });
        if selected != active {
            self.pending_theme = Some(selected);
            self.settings_dirty = true;
            ui.ctx().request_repaint();
        }
        response.on_hover_text("Theme");
    }

    /// Elevated state as a quiet success pill, never a full-height bar block.
    pub(super) fn administrator_pill(&self, ui: &mut egui::Ui) {
        let tokens = *theme::tokens(ui);
        let font = egui::FontId::new(11.5, theme::semibold_family());
        let galley =
            ui.painter()
                .layout_no_wrap("Administrator".to_owned(), font.clone(), tokens.success);
        let dot = 6.0;
        let width = 9.0 + dot + 6.0 + galley.size().x + 9.0;
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::hover());
        let radius = egui::CornerRadius::same(11);
        ui.painter().rect_filled(rect, radius, tokens.success_soft);
        ui.painter().rect_stroke(
            rect,
            radius,
            egui::Stroke::new(1.0, tokens.success_border),
            egui::StrokeKind::Inside,
        );
        let center_y = rect.center().y;
        ui.painter().circle_filled(
            egui::pos2(rect.left() + 9.0 + dot / 2.0, center_y),
            dot / 2.0,
            tokens.success,
        );
        ui.painter().text(
            egui::pos2(rect.left() + 9.0 + dot + 6.0, center_y),
            egui::Align2::LEFT_CENTER,
            "Administrator",
            font,
            tokens.success,
        );
        response.on_hover_text("Running with administrator rights");
    }
}

pub(super) fn admin_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let tokens = *theme::tokens(ui);
    let enabled = ui.is_enabled();
    let color = if enabled {
        tokens.text_muted
    } else {
        tokens.text_faint
    };
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), egui::FontId::proportional(13.0), color);
    let shield = 12.0;
    let width = (10.0 + shield + 6.0 + galley.size().x + 10.0).ceil();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::click());
    if enabled && (response.hovered() || response.is_pointer_button_down_on()) {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(6),
            if response.is_pointer_button_down_on() {
                tokens.overlay_pressed
            } else {
                tokens.overlay_hover
            },
        );
    }
    let center = egui::pos2(rect.left() + 10.0 + shield / 2.0, rect.center().y);
    paint_shield(ui, center, color);
    ui.painter().galley(
        egui::pos2(
            rect.left() + 10.0 + shield + 6.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.shrink(1.0),
            egui::CornerRadius::same(5),
            egui::Stroke::new(1.5, tokens.focus),
            egui::StrokeKind::Inside,
        );
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    response
}

pub(super) fn paint_shield(ui: &egui::Ui, center: egui::Pos2, color: egui::Color32) {
    let width = 4.4;
    let height = 5.4;
    let points = vec![
        center + egui::vec2(0.0, -height),
        center + egui::vec2(width, -height + 1.5),
        center + egui::vec2(width, 1.0),
        center + egui::vec2(0.0, height),
        center + egui::vec2(-width, 1.0),
        center + egui::vec2(-width, -height + 1.5),
    ];
    ui.painter().add(egui::Shape::closed_line(
        points,
        egui::Stroke::new(1.1, color),
    ));
}

/// Painted sun / moon / auto glyph for the theme trigger.
pub(super) fn paint_theme_glyph(ui: &egui::Ui, center: egui::Pos2, theme: ThemeSetting) {
    let tokens = *theme::tokens(ui);
    let color = tokens.text_muted;
    let painter = ui.painter();
    match theme {
        ThemeSetting::Light => {
            painter.circle_stroke(center, 2.9, egui::Stroke::new(1.2, color));
            for ray in 0..8 {
                let angle = ray as f32 * std::f32::consts::TAU / 8.0;
                let direction = egui::vec2(angle.cos(), angle.sin());
                painter.line_segment(
                    [center + direction * 4.1, center + direction * 5.6],
                    egui::Stroke::new(1.0, color),
                );
            }
        }
        ThemeSetting::Dark => {
            painter.circle_filled(center + egui::vec2(-0.7, 0.0), 4.4, color);
            // The bar is canvas-filled, so the cut-out matches the real backdrop.
            painter.circle_filled(center + egui::vec2(1.8, -1.2), 3.9, tokens.canvas);
        }
        ThemeSetting::System => {
            painter.circle_stroke(center, 4.0, egui::Stroke::new(1.1, color));
            let mut half = Vec::with_capacity(14);
            for step in 0..=13 {
                let angle =
                    -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * (step as f32 / 13.0);
                half.push(center + egui::vec2(angle.cos() * 4.0, angle.sin() * 4.0));
            }
            painter.add(egui::Shape::convex_polygon(half, color, egui::Stroke::NONE));
        }
    }
}

/// Width at which the version label fits next to the full product name.
pub(super) const FULL_TOP_BAR_WIDTH: f32 = 1180.0;
/// Width at which the full product name still fits without the version label.
pub(super) const TIGHT_TOP_BAR_WIDTH: f32 = 1080.0;
/// Debounce before a moved or resized window is written to disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TopBarDensity {
    /// Product name, version, and every control.
    Full,
    /// Product name, no version label.
    Compact,
    /// Product monogram, for the 960px minimum window width.
    Tight,
}

/// Startup status line. A filtered view leads with how many rows survived the
/// chips and the search; an unfiltered one keeps the plain totals.
pub(super) fn top_bar_density(width: f32) -> TopBarDensity {
    if width >= FULL_TOP_BAR_WIDTH {
        TopBarDensity::Full
    } else if width >= TIGHT_TOP_BAR_WIDTH {
        TopBarDensity::Compact
    } else {
        TopBarDensity::Tight
    }
}

/// Compact-mode predicate; production reads [`TopBarDensity`] directly, the
/// threshold tests use this name.
#[cfg(test)]
pub(super) fn compact_top_bar(width: f32) -> bool {
    top_bar_density(width) != TopBarDensity::Full
}

/// Approximate width of the title bar at each density, in points, including the
/// worst-case update pill. The tests keep it under the width it claims to fit so a
/// new tab or control cannot silently clip the 960px window.
#[cfg(test)]
pub(super) fn top_bar_budget(density: TopBarDensity) -> f32 {
    let brand = match density {
        TopBarDensity::Tight => 56.0,
        TopBarDensity::Compact => 188.0,
        TopBarDensity::Full => 188.0,
    };
    let version = if density == TopBarDensity::Full {
        44.0
    } else {
        0.0
    };
    let update_pill = if density == TopBarDensity::Full {
        90.0
    } else {
        72.0
    };
    let chrome = 10.0 + 1.0 + 10.0;
    let tabs = 74.0 + 56.0 + 74.0;
    let tools = 58.0;
    // Window controls, update/theme/settings triggers, admin control, plus gaps.
    let right_group = 138.0 + 8.0 + 100.0 + 8.0 + 28.0 + 8.0 + 140.0 + 8.0;
    brand + version + chrome + tabs + tools + right_group + update_pill
}

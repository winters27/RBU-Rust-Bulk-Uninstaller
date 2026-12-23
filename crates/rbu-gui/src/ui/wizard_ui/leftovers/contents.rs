use super::{counted, format_size, theme, WizardState};
use egui::{
    pos2, vec2, Align2, Color32, FontId, Id, Key, Painter, Pos2, Rect, Response, Sense, Stroke,
    StrokeKind, Ui, WidgetInfo, WidgetType,
};
use rbu_core::junk::{FolderSelection, Mark};
use rbu_core::{
    safety::{FolderPreview, PreviewEntry},
    JunkCandidate,
};

const HEIGHT: f32 = 24.0;
const PAD: f32 = 10.0;
const INDENT: f32 = 16.0;
const SIZE_WIDTH: f32 = 91.0;

pub(super) fn show(
    ui: &mut Ui,
    candidate: &JunkCandidate,
    tree: &FolderPreview,
    wizard: &WizardState,
) -> Option<usize> {
    let tokens = *theme::tokens(ui);
    let files = candidate.file_count.unwrap_or_default();
    let counts = format!(
        "{}  ·  {}",
        counted(tree.subfolders + 1, "folder"),
        counted(files, "file")
    );
    let size = format_size(candidate.size_bytes);
    let id = ui.make_persistent_id(("contents", &candidate.id, wizard.tree_generation));
    let (row, button, open) = disclosure(
        ui,
        id,
        &format!("Contents of {}", super::location_text(candidate)),
        28.0,
        wizard.trees_open,
        0.,
    );
    let p = ui.painter();
    if button.hovered() || open {
        p.rect_filled(row, 4.0, tokens.surface_subtle);
    }
    focus_ring(p, &button, &tokens);
    chevron(
        p,
        pos2(row.left() + PAD, row.center().y),
        open,
        tokens.accent_text,
    );
    let label = p.text(
        pos2(row.left() + 22.0, row.center().y),
        Align2::LEFT_CENTER,
        "Contents",
        FontId::new(12.0, theme::semibold_family()),
        tokens.accent_text,
    );
    let size_rect = p.text(
        pos2(row.right() - PAD, row.center().y),
        Align2::RIGHT_CENTER,
        &size,
        FontId::monospace(12.),
        tokens.text,
    );
    let count_text = p.layout_no_wrap(
        counts.clone(),
        FontId::proportional(11.5),
        tokens.text_muted,
    );
    let count_x = label.right() + 14.;
    if count_x + count_text.size().x + PAD <= size_rect.left() {
        p.galley(
            pos2(count_x, row.center().y - count_text.size().y / 2.),
            count_text,
            tokens.text_muted,
        );
    } else {
        ui.label(
            egui::RichText::new(counts)
                .size(11.5)
                .color(tokens.text_muted),
        );
    }
    if !open {
        return None;
    }
    let shown = tree.entries.len() as u64;
    let total = tree.subfolders + files;
    if shown < total {
        ui.label(format!(
            "Showing {} of {} items, including the parent folder. Only complete scans support individual selection.",
            shown + 1,
            total + 1
        ));
    }
    let mut view = TreeView {
        selected: wizard.leftover_selected.contains(&candidate.id),
        partial: wizard.partial.get(&candidate.id),
        enabled: shown == total
            && wizard.leftover_is_selectable(candidate)
            && !wizard.cleanup_pending,
        default_open: wizard.trees_open,
        toggle: None,
        index: 0,
        rows: 0,
    };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
        let cols = Columns::new(head, shown == total);
        let p = ui.painter();
        p.rect_filled(head, 0., tokens.sunken);
        let font = FontId::new(11.5, theme::semibold_family());
        let y = head.center().y;
        p.text(
            pos2(head.left() + PAD + 26., y),
            Align2::LEFT_CENTER,
            "Name",
            font.clone(),
            tokens.text_muted,
        );
        if let Some(x) = cols.kind {
            p.text(
                pos2(x, y),
                Align2::LEFT_CENTER,
                "Type",
                font.clone(),
                tokens.text_muted,
            );
        }
        p.text(
            pos2(cols.right, y),
            Align2::RIGHT_CENTER,
            "Size",
            font,
            tokens.text_muted,
        );
        show_entries(
            ui,
            id,
            &tree.entries,
            &cols,
            &mut view,
            &mut std::path::PathBuf::new(),
        );
    });
    view.toggle
}

struct TreeView<'a> {
    selected: bool,
    partial: Option<&'a FolderSelection>,
    enabled: bool,
    default_open: bool,
    toggle: Option<usize>,
    index: usize,
    rows: usize,
}

struct Columns {
    complete: bool,
    right: f32,
    kind: Option<f32>,
    name_end: f32,
}

impl Columns {
    fn new(rect: Rect, complete: bool) -> Self {
        let right = rect.right() - PAD;
        let kind = (rect.width() >= 440.).then_some(right - SIZE_WIDTH - 96.);
        Self {
            complete,
            right,
            kind,
            name_end: kind.unwrap_or(right - SIZE_WIDTH) - 10.,
        }
    }
}

fn disclosure(
    ui: &mut Ui,
    id: Id,
    label: &str,
    height: f32,
    default_open: bool,
    inset: f32,
) -> (Rect, Response, bool) {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let mut hit = rect;
    hit.min.x += inset;
    let response = ui
        .interact(hit, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let mut open = ui
        .data_mut(|d| d.get_temp::<bool>(id))
        .unwrap_or(default_open);
    let before = open;
    if response.clicked() {
        response.request_focus();
        open = !open;
    }
    if response.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            )
        });
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowRight)) {
            open = true;
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft)) {
            open = false;
        }
    }
    if before != open {
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), open, label));
    (rect, response, open)
}

fn focus_ring(p: &Painter, response: &Response, t: &theme::Tokens) {
    if response.has_focus() {
        p.rect_stroke(
            response.rect,
            3.,
            Stroke::new(1., t.focus),
            StrokeKind::Inside,
        );
    }
}

fn chevron(p: &Painter, c: Pos2, open: bool, color: Color32) {
    let points = if open {
        [vec2(-3.5, -1.75), vec2(0., 1.75), vec2(3.5, -1.75)]
    } else {
        [vec2(-1.75, -3.5), vec2(1.75, 0.), vec2(-1.75, 3.5)]
    };
    p.add(egui::Shape::line(
        points.map(|v| c + v).to_vec(),
        Stroke::new(1.5, color),
    ));
}

fn glyph(p: &Painter, c: Pos2, folder: bool, t: &theme::Tokens) {
    if folder {
        p.rect_filled(
            Rect::from_min_size(c + vec2(-7., -5.5), vec2(6., 4.)),
            1.5,
            t.accent,
        );
        p.rect_filled(
            Rect::from_min_size(c + vec2(-7., -3.5), vec2(14., 9.)),
            1.5,
            t.accent,
        );
        p.rect_filled(
            Rect::from_min_size(c + vec2(-7., -1.5), vec2(14., 7.)),
            1.5,
            t.accent_hover,
        );
    } else {
        let s = Stroke::new(1., t.text_muted);
        let a = c + vec2(1., -6.);
        let b = c + vec2(5., -2.);
        p.add(egui::Shape::closed_line(
            vec![
                c + vec2(-5., -6.),
                a,
                b,
                c + vec2(5., 6.),
                c + vec2(-5., 6.),
            ],
            s,
        ));
        p.add(egui::Shape::line(vec![a, c + vec2(1., -2.), b], s));
    }
}

fn file_type(entry: &PreviewEntry) -> String {
    if entry.bytes.is_none() {
        return "Folder".into();
    }
    let suffix = std::path::Path::new(&entry.name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    match suffix.to_ascii_lowercase().as_str() {
        "exe" => "Application".into(),
        "" => "File".into(),
        ext if ext.len() <= 7 && ext.chars().all(|ch| ch.is_ascii_alphanumeric()) => {
            ext.to_ascii_uppercase()
        }
        _ => "File".into(),
    }
}

fn baseline(galley: &egui::Galley) -> f32 {
    galley
        .rows
        .first()
        .and_then(|row| row.glyphs.first().map(|glyph| row.pos.y + glyph.pos.y))
        .unwrap_or_default()
}

fn show_entries(
    ui: &mut Ui,
    parent: Id,
    mut entries: &[PreviewEntry],
    cols: &Columns,
    view: &mut TreeView<'_>,
    path: &mut std::path::PathBuf,
) {
    let t = *theme::tokens(ui);
    while let Some((entry, rest)) = entries.split_first() {
        let index = view.index;
        view.index += 1;
        let folder = entry.bytes.is_none();
        let end = if folder {
            rest.iter().take_while(|e| e.depth > entry.depth).count()
        } else {
            0
        };
        let (rect, response, open) = if folder {
            disclosure(
                ui,
                parent.with(&entry.name),
                &entry.name,
                HEIGHT,
                view.default_open,
                26.,
            )
        } else {
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), HEIGHT));
            if !ui.is_rect_visible(rect) {
                view.rows += 1;
                entries = rest;
                continue;
            }
            (
                rect,
                ui.interact(
                    Rect::from_min_max(rect.min + vec2(26., 0.), rect.max),
                    parent.with(&entry.name),
                    Sense::hover(),
                ),
                false,
            )
        };
        if ui.is_rect_visible(rect) {
            let p = ui.painter();
            if folder && response.hovered() {
                p.rect_filled(rect, 0., t.hover);
            } else if view.rows % 2 == 1 {
                p.rect_filled(rect, 0., t.stripe);
            }
            focus_ring(p, &response, &t);
            let y = rect.center().y;
            let mark = view
                .partial
                .map_or(if view.selected { Mark::All } else { Mark::None }, |pick| {
                    pick.mark(index)
                });
            let check = Rect::from_center_size(pos2(rect.left() + 12., y), vec2(16., 16.));
            let mut checkbox_ui = ui.new_child(egui::UiBuilder::new().max_rect(check));
            if !view.enabled {
                checkbox_ui.disable();
            }
            let response_check =
                checkbox_ui.interact(check, parent.with((&entry.name, "check")), Sense::click());
            if crate::ui::paint_checkbox(
                &checkbox_ui,
                response_check,
                mark == Mark::All,
                mark == Mark::Mixed,
                &format!("Select {}", path.join(&entry.name).display()),
            )
            .clicked()
            {
                view.toggle = Some(index);
            }
            let p = ui.painter();
            let indent =
                (entry.depth as f32 * INDENT).min((cols.name_end - rect.left() - 156.).max(0.));
            let x = rect.left() + PAD + 26. + indent;
            if folder {
                chevron(p, pos2(x + 2., y), open, t.text_muted);
            }
            if indent > 0. {
                p.vline(x + 2. - INDENT, rect.y_range(), Stroke::new(1., t.border));
            }
            glyph(p, pos2(x + 19., y), folder, &t);
            let name_x = x + 34.;
            let font = if folder {
                FontId::new(12., theme::semibold_family())
            } else {
                FontId::proportional(12.)
            };
            let mut job =
                egui::text::LayoutJob::simple_singleline(entry.name.clone(), font, t.text);
            job.wrap =
                egui::text::TextWrapping::truncate_at_width((cols.name_end - name_x).max(1.));
            let galley = p.layout_job(job);
            if !folder {
                response.widget_info(|| {
                    WidgetInfo::labeled(
                        WidgetType::Label,
                        ui.is_enabled(),
                        format!("{}, {}", entry.name, format_size(entry.bytes)),
                    )
                });
            }
            if galley.elided {
                response.on_hover_text(path.join(&entry.name).display().to_string());
            }
            let top = y - galley.size().y * 0.5;
            let line = top + baseline(&galley);
            p.galley(pos2(name_x, top), galley, t.text);
            if let Some(left) = cols.kind {
                let kind =
                    p.layout_no_wrap(file_type(entry), FontId::proportional(11.5), t.text_muted);
                p.galley(pos2(left, line - baseline(&kind)), kind, t.text_muted);
            }
            let bytes = entry.bytes.or_else(|| {
                cols.complete.then(|| {
                    rest[..end]
                        .iter()
                        .filter_map(|child| child.bytes)
                        .fold(0u64, u64::saturating_add)
                })
            });
            if let Some(bytes) = bytes {
                let size =
                    p.layout_no_wrap(format_size(Some(bytes)), FontId::monospace(11.5), t.text);
                p.galley(
                    pos2(cols.right - size.size().x, line - baseline(&size)),
                    size,
                    t.text,
                );
            }
        }
        view.rows += 1;
        if folder {
            if open {
                if end == 0 {
                    ui.label(
                        egui::RichText::new(if cols.complete {
                            "Empty folder"
                        } else {
                            "No entries shown in this preview"
                        })
                        .size(11.5)
                        .color(t.text_muted),
                    );
                } else {
                    path.push(&entry.name);
                    show_entries(ui, parent.with(&entry.name), &rest[..end], cols, view, path);
                    path.pop();
                }
            }
            view.index = index + 1 + end;
            entries = &rest[end..];
        } else {
            entries = rest;
        }
    }
}

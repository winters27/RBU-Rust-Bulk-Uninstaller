//! Disk Footprint strip: a squarified treemap of the visible apps, painted in
//! one pass. Tiles hit-test manually so the whole strip costs one widget.

use egui::{
    pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Layout, Pos2, Rect, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2,
};
use rbu_core::{AppEntry, AppSource};

use crate::state::settings::TreemapScale;
use crate::state::table_prefs::HoverSync;
use crate::state::view_model::{format_size, source_name, AppListModel};
use crate::theme;
use crate::worker::icons::{IconCache, IconRequest};
use std::sync::mpsc::Sender;

pub const MAX_TILES: usize = 24;
/// Minimum strip height and default layout unit used by tile math and tests.
pub const STRIP_HEIGHT: f32 = 64.0;
/// Stable animation id for expand/collapse height (drag bypasses animation).
pub const HEIGHT_ANIM_ID: &str = "rbu.treemap.height";
pub const TREEMAP_HEADER_HEIGHT: f32 = 44.0;
pub const TREEMAP_MIN_HEIGHT: f32 = crate::state::settings::TREEMAP_HEIGHT_MIN;
pub const TREEMAP_DEFAULT_HEIGHT: f32 = crate::state::settings::TREEMAP_HEIGHT_DEFAULT;
pub const TREEMAP_MAX_HEIGHT: f32 = crate::state::settings::TREEMAP_HEIGHT_MAX;
const HOVER_ANIM_SECONDS: f32 = 0.08;
const HEADER_HINT_WIDTH: f32 = 1180.0;
const INSET: f32 = 1.5;
const RADIUS: f32 = 4.0;
const MIN_PROJECTED_AREA: f64 = 480.0;
const MIN_PROJECTED_WIDTH: f64 = 8.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OtherGroup {
    pub count: usize,
    pub bytes: u64,
    pub samples: Vec<(String, u64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TreemapTile {
    /// `None` only for the aggregate `Other` tile.
    pub app_id: Option<String>,
    pub label: String,
    /// `label` elided to this tile's painted width, cached with the layout.
    pub elided_label: String,
    pub bytes: u64,
    /// Palette index `0..=6`; see [`theme::treemap_tints`].
    pub tone: usize,
    /// Local strip coordinates; translate by the strip origin when painting.
    pub rect: Rect,
    pub other: Option<OtherGroup>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreemapAction {
    Focus(String),
    Toggle(String),
}

#[derive(Default)]
pub struct TreemapOutput {
    pub action: Option<TreemapAction>,
    pub toggled: bool,
    pub set_scale: Option<TreemapScale>,
    pub toggle_games: bool,
}

/// Header figures for the footprint strip, computed once per model revision.
///
/// `is_game` lowercases several strings per call, so recounting it for the
/// header on every frame costs more than the tiles themselves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TreemapSummary {
    /// Visible apps with a positive size, before the games filter.
    pub sized: usize,
    /// Games excluded from the layout, or `0` while the filter is off.
    pub hidden_games: usize,
    /// Sum of the bytes the layout shows.
    pub total_bytes: u64,
}

impl TreemapSummary {
    pub fn shown(&self) -> usize {
        self.sized - self.hidden_games
    }
}

#[derive(Default)]
pub struct TreemapCache {
    revision: u64,
    width: u32,
    height: u32,
    scale: TreemapScale,
    hide_games: bool,
    /// Fonts are laid out in points, but a DPI/zoom change can still alter a
    /// label's measured width, so it joins the layout key.
    font_scale: f32,
    tiles: Vec<TreemapTile>,
    summary_revision: u64,
    summary_hide_games: bool,
    summary_valid: bool,
    summary: TreemapSummary,
    /// Test hook: number of squarified layouts computed.
    recomputes: u32,
    /// Test hook: number of labels measured and elided.
    elide_computations: u32,
}

impl TreemapCache {
    /// Header figures for `hide_games`, cached until the visible set changes.
    pub fn summary(&mut self, model: &AppListModel, hide_games: bool) -> TreemapSummary {
        if self.summary_valid
            && self.summary_revision == model.revision
            && self.summary_hide_games == hide_games
        {
            return self.summary;
        }
        let mut summary = TreemapSummary::default();
        for index in &model.filtered_indices {
            let app = &model.apps[*index];
            let Some(bytes) = app.footprint_bytes().filter(|bytes| *bytes > 0) else {
                continue;
            };
            if hide_games && is_game(app) {
                summary.hidden_games += 1;
                continue;
            }
            summary.sized += 1;
            summary.total_bytes = summary.total_bytes.saturating_add(bytes);
        }
        if hide_games {
            summary.sized += summary.hidden_games;
        }
        self.summary = summary;
        self.summary_revision = model.revision;
        self.summary_hide_games = hide_games;
        self.summary_valid = true;
        summary
    }

    pub fn tiles(
        &mut self,
        ctx: &egui::Context,
        model: &AppListModel,
        size: Vec2,
        scale: TreemapScale,
        hide_games: bool,
    ) -> &[TreemapTile] {
        let width = size.x.max(0.0).round() as u32;
        let height = size.y.max(0.0).round() as u32;
        let font_scale = ctx.pixels_per_point();
        if width == 0 || height == 0 {
            self.tiles.clear();
            self.revision = model.revision;
            self.width = width;
            self.height = height;
            self.scale = scale;
            self.hide_games = hide_games;
            self.font_scale = font_scale;
            return &self.tiles;
        }
        let stale = self.revision != model.revision
            || self.width != width
            || self.height != height
            || self.scale != scale
            || self.hide_games != hide_games
            || self.font_scale != font_scale;
        if stale {
            let bounds = Rect::from_min_size(Pos2::ZERO, vec2(width as f32, height as f32));
            self.tiles = build(model, bounds, scale, hide_games);
            self.elide_labels(ctx);
            self.revision = model.revision;
            self.width = width;
            self.height = height;
            self.scale = scale;
            self.hide_games = hide_games;
            self.font_scale = font_scale;
            self.recomputes += 1;
        }
        &self.tiles
    }

    /// Measure each label once per layout, not once per frame.
    fn elide_labels(&mut self, ctx: &egui::Context) {
        let font = FontId::new(12.0, theme::semibold_family());
        let mut computed = 0;
        for tile in &mut self.tiles {
            let layout = TileLayout::new(tile.rect.shrink(INSET), tile.app_id.is_some());
            if layout.text.width() < 42.0 || layout.text.height() < 16.0 {
                tile.elided_label.clear();
                continue;
            }
            tile.elided_label = elide(ctx, &tile.label, &font, layout.text.width());
            computed += 1;
        }
        self.elide_computations = self.elide_computations.saturating_add(computed);
    }
}

struct Sized<'a> {
    app: &'a AppEntry,
    bytes: u64,
}

fn weight(bytes: u64, scale: TreemapScale) -> f64 {
    match scale {
        TreemapScale::Linear => bytes as f64,
        // Power-law compression; keeps order but gives small installs a readable tile.
        TreemapScale::Balanced => (bytes as f64).powf(0.4),
    }
}

fn build(
    model: &AppListModel,
    bounds: Rect,
    scale: TreemapScale,
    hide_games: bool,
) -> Vec<TreemapTile> {
    let mut apps: Vec<Sized<'_>> = model
        .filtered_indices
        .iter()
        .filter_map(|index| {
            let app = &model.apps[*index];
            if hide_games && is_game(app) {
                return None;
            }
            let bytes = app.footprint_bytes().filter(|bytes| *bytes > 0)?;
            Some(Sized { app, bytes })
        })
        .collect();
    apps.sort_unstable_by_key(|a| std::cmp::Reverse(a.bytes));
    if apps.is_empty() {
        return Vec::new();
    }
    let total_weight: f64 = apps.iter().map(|item| weight(item.bytes, scale)).sum();
    if total_weight <= 0.0 {
        return Vec::new();
    }

    let area = f64::from(bounds.width()) * f64::from(bounds.height());
    let strip_height = f64::from(bounds.height()).max(1.0);
    let mut keep = 0usize;
    for (index, item) in apps.iter().enumerate() {
        let projected = weight(item.bytes, scale) / total_weight * area;
        if index >= MAX_TILES
            || projected < MIN_PROJECTED_AREA
            || projected / strip_height < MIN_PROJECTED_WIDTH
        {
            keep = index;
            break;
        }
        keep = index + 1;
    }

    let remainder = &apps[keep..];
    let mut other = None;
    // A lone remainder reads better as itself than as "Other (1 app)".
    if remainder.len() == 1 {
        keep += 1;
    } else if !remainder.is_empty() {
        other = Some(OtherGroup {
            count: remainder.len(),
            bytes: remainder.iter().map(|item| item.bytes).sum(),
            samples: remainder
                .iter()
                .take(3)
                .map(|item| (item.app.display_name.clone(), item.bytes))
                .collect(),
        });
    }

    let mut weights: Vec<f64> = apps[..keep]
        .iter()
        .map(|item| weight(item.bytes, scale))
        .collect();
    if let Some(group) = &other {
        weights.push(weight(group.bytes, scale));
    }
    let rects = squarify(&weights, bounds);

    let mut tiles = Vec::with_capacity(weights.len());
    for (index, item) in apps[..keep].iter().enumerate() {
        tiles.push(TreemapTile {
            app_id: Some(item.app.id.clone()),
            label: item.app.display_name.clone(),
            elided_label: String::new(),
            bytes: item.bytes,
            tone: tone_index(item.app),
            rect: rects.get(index).copied().unwrap_or(Rect::NOTHING),
            other: None,
        });
    }
    if let Some(group) = other {
        tiles.push(TreemapTile {
            app_id: None,
            label: "Other".to_owned(),
            elided_label: String::new(),
            bytes: group.bytes,
            tone: 6,
            rect: rects.last().copied().unwrap_or(Rect::NOTHING),
            other: Some(group),
        });
    }
    tiles
}

/// Games often land under `Registry`; match launcher sources, commands and
/// install paths instead of trusting the source provider alone.
pub fn is_game(app: &AppEntry) -> bool {
    if app.source.is_game() {
        return true;
    }
    let command = [
        app.uninstall_string.as_deref(),
        app.quiet_uninstall_string.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
    .to_lowercase();
    const COMMAND_MARKERS: [&str; 10] = [
        "steam://uninstall/",
        "com.epicgames.launcher",
        "origin://",
        "eadesktop",
        "uplay://",
        "ubisoftconnect://",
        "goggalaxy://",
        "riotclient",
        "battle.net",
        "xboxgames",
    ];
    if COMMAND_MARKERS
        .iter()
        .any(|marker| command.contains(marker))
    {
        return true;
    }
    if let Some(location) = &app.install_location {
        let path = location.to_string_lossy().to_lowercase();
        const PATH_MARKERS: [&str; 8] = [
            "\\steamapps\\",
            "\\epic games\\",
            "\\ea games\\",
            "\\origin games\\",
            "\\ubisoft game launcher\\games\\",
            "\\riot games\\",
            "\\gog galaxy\\games\\",
            "\\xboxgames\\",
        ];
        if PATH_MARKERS.iter().any(|marker| path.contains(marker)) {
            return true;
        }
    }
    app.id.to_lowercase().contains("steam app ")
}

fn tone_index(app: &AppEntry) -> usize {
    if is_game(app) {
        return 3;
    }
    if app.is_orphaned || app.source == AppSource::Orphaned {
        return 5;
    }
    match app.source {
        AppSource::Registry => 0,
        AppSource::Msi => 1,
        AppSource::AppX => 2,
        AppSource::Steam
        | AppSource::Epic
        | AppSource::Gog
        | AppSource::Ea
        | AppSource::Ubisoft => 3,
        AppSource::Winget | AppSource::Scoop | AppSource::Chocolatey => 4,
        AppSource::Orphaned => 5,
        AppSource::WindowsFeature | AppSource::WindowsUpdate => 6,
    }
}

fn tint(dark: bool, tone: usize) -> theme::TreemapTint {
    theme::treemap_tints(dark)[tone]
}

/// Bruls et al. squarified treemap. Rects are local to `bounds`.
pub fn squarify(weights: &[f64], bounds: Rect) -> Vec<Rect> {
    let mut rects = vec![Rect::NOTHING; weights.len()];
    let total: f64 = weights.iter().filter(|w| w.is_finite() && **w > 0.0).sum();
    let area = f64::from(bounds.width()) * f64::from(bounds.height());
    if weights.is_empty() || total <= 0.0 || !total.is_finite() || area <= 0.0 {
        return rects;
    }
    let scaled: Vec<f64> = weights
        .iter()
        .map(|weight| {
            if weight.is_finite() && *weight > 0.0 {
                weight / total * area
            } else {
                0.0
            }
        })
        .collect();

    let mut free = bounds;
    let mut start = 0;
    while start < scaled.len() {
        let side = f64::from(free.width().min(free.height()));
        if side <= 0.0 {
            break;
        }
        let mut end = start + 1;
        let mut best = worst(&scaled[start..end], side);
        while end < scaled.len() {
            let candidate = worst(&scaled[start..=end], side);
            if candidate > best {
                break;
            }
            best = candidate;
            end += 1;
        }
        let row_sum: f64 = scaled[start..end].iter().sum();
        if row_sum <= 0.0 {
            break;
        }

        if free.width() <= free.height() {
            let row_height = (row_sum / f64::from(free.width())) as f32;
            let mut x = free.left();
            for value in &scaled[start..end] {
                let width = (*value / row_sum * f64::from(free.width())) as f32;
                rects[start] = Rect::from_min_size(pos2(x, free.top()), vec2(width, row_height));
                start += 1;
                x += width;
            }
            free = Rect::from_min_max(pos2(free.left(), free.top() + row_height), free.max);
            start = end;
        } else {
            let row_width = (row_sum / f64::from(free.height())) as f32;
            let mut y = free.top();
            for value in &scaled[start..end] {
                let height = (*value / row_sum * f64::from(free.height())) as f32;
                rects[start] = Rect::from_min_size(pos2(free.left(), y), vec2(row_width, height));
                start += 1;
                y += height;
            }
            free = Rect::from_min_max(pos2(free.left() + row_width, free.top()), free.max);
            start = end;
        }
    }
    rects
}

fn worst(row: &[f64], side: f64) -> f64 {
    let sum: f64 = row.iter().sum();
    let max = row.iter().copied().fold(f64::MIN, f64::max);
    let min = row.iter().copied().fold(f64::MAX, f64::min);
    if sum <= 0.0 || min <= 0.0 {
        return f64::INFINITY;
    }
    let side2 = side * side;
    (side2 * max / (sum * sum)).max(sum * sum / (side2 * min))
}

fn mix_color(from: Color32, to: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let [fr, fg, fb, fa] = from.to_srgba_unmultiplied();
    let [tr, tg, tb, ta] = to.to_srgba_unmultiplied();
    let lerp = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(lerp(fr, tr), lerp(fg, tg), lerp(fb, tb), lerp(fa, ta))
}

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    model: &AppListModel,
    cache: &mut TreemapCache,
    expanded: bool,
    scale: TreemapScale,
    hide_games: bool,
    height: f32,
    hover_sync: &mut HoverSync,
    mut artwork: Option<(&mut IconCache, &Sender<IconRequest>)>,
) -> TreemapOutput {
    let mut output = TreemapOutput::default();
    // The table painted the previous frame is the source of truth for this
    // frame's outgoing highlight; start fresh so leaving all tiles clears it.
    let previous_treemap_hover = hover_sync.treemap.take();
    let summary = cache.summary(model, hide_games);
    if summary.sized == 0 {
        if previous_treemap_hover.is_some() {
            ui.ctx().request_repaint();
        }
        return output;
    }

    let tokens = *theme::tokens(ui);
    // The panel sits on the canvas; the footprint content lives in one card.
    let card = egui::Frame::new()
        .fill(tokens.surface)
        .stroke(Stroke::new(1.0, tokens.border))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 4));
    let output = card
        .show(ui, |ui| {
            let card_top = ui.cursor().top();
            // The hint threshold is a window breakpoint, so it must not be
            // measured against the card, which is already inset twice.
            let window_width = ui.ctx().content_rect().width();
            let hidden = summary.hidden_games;
            let shown_count = summary.shown();
            let total = summary.total_bytes;
            let filtered = !model.search.is_empty()
                || model.filters.active_count() > 0
                || (hide_games && hidden > 0);

            ui.horizontal(|ui| {
                if chevron(ui, expanded) {
                    output.toggled = true;
                }
                let title = if filtered {
                    "Filtered Footprint"
                } else {
                    "Disk Footprint"
                };
                ui.label(theme::semibold(title, 12.5).color(tokens.text));
                let mut summary =
                    format!("· {} across {} apps", format_size(Some(total)), shown_count);
                if hidden > 0 {
                    summary.push_str(&format!(" · {hidden} games hidden"));
                }
                ui.label(
                    egui::RichText::new(summary)
                        .size(11.0)
                        .color(tokens.text_muted),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui::neutral_toggle_chip(
                        ui,
                        hide_games,
                        "Hide games",
                        "Exclude game installs from the footprint; the table is unchanged",
                    )
                    .clicked()
                    {
                        output.toggle_games = true;
                    }
                    if let Some(picked) = crate::ui::segmented_toggle(
                ui,
                scale,
                &[
                    (
                        TreemapScale::Linear,
                        "Linear",
                        "Tile area is proportional to bytes",
                    ),
                    (
                        TreemapScale::Balanced,
                        "Balanced",
                        "Compress tile areas so small installs stay readable; sizes stay exact",
                    ),
                ],
            ) {
                if picked != scale {
                    output.set_scale = Some(picked);
                }
            }
                    if window_width >= HEADER_HINT_WIDTH {
                        ui.label(
                            egui::RichText::new("Click to inspect · Ctrl+Click selects")
                                .size(10.5)
                                .color(tokens.text_faint),
                        );
                    }
                });
            });
            if !expanded || shown_count == 0 {
                return output;
            }

            ui.add_space(4.0);
            // Collapsed panels show only the header; expanded panels derive the
            // strip from the panel height handed in by `views.rs`. Measuring the
            // header row leaves the strip within the panel's outer height at
            // every drag size, so a resizable Panel never inflates to fit
            // content (which would corrupt the persisted splitter height).
            // Chrome kept outside the strip: bottom panel margin 4 + card
            // margins/stroke 10 + well frame (margin 2 + border 1 each side) 6
            // + 1px rounding slack = 21.
            const STRIP_CHROME: f32 = 21.0;
            const STRIP_FLOOR: f32 = 24.0;
            let used_above = ui.cursor().top() - card_top;
            let strip_height = (height - STRIP_CHROME - used_above)
                .clamp(STRIP_FLOOR, TREEMAP_MAX_HEIGHT - TREEMAP_HEADER_HEIGHT);
            egui::Frame::new()
                .fill(tokens.well)
                .stroke(Stroke::new(1.0, tokens.border))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::same(2))
                .show(ui, |ui| {
                    let strip_width = ui.available_width();
                    let (strip, response) =
                        ui.allocate_exact_size(vec2(strip_width, strip_height), Sense::click());
                    let offset = strip.min.to_vec2();
                    let tiles = cache.tiles(ui.ctx(), model, strip.size(), scale, hide_games);
                    let painter = ui.painter().with_clip_rect(strip);

                    let pointer = ui.ctx().pointer_hover_pos();
                    let hovered =
                        response
                            .hovered()
                            .then_some(pointer)
                            .flatten()
                            .and_then(|pointer| {
                                tiles
                                    .iter()
                                    .position(|tile| tile.rect.translate(offset).contains(pointer))
                            });
                    let dark = ui.visuals().dark_mode;
                    // Local tile hover drives the outgoing treemap -> table sync.
                    let local_app_id = hovered
                        .and_then(|index| tiles.get(index))
                        .and_then(|tile| tile.app_id.as_deref());
                    if hover_sync.treemap.as_deref() != local_app_id {
                        hover_sync.treemap = local_app_id.map(str::to_owned);
                        if hover_sync.treemap != previous_treemap_hover {
                            ui.ctx().request_repaint();
                        }
                    }

                    for (index, tile) in tiles.iter().enumerate() {
                        let rect = tile.rect.translate(offset);
                        if !rect.is_positive() {
                            continue;
                        }
                        let tint = tint(dark, tile.tone);
                        let table_hovered = tile
                            .app_id
                            .as_deref()
                            .is_some_and(|id| hover_sync.table.as_deref() == Some(id));
                        let hovered_now = hovered == Some(index) || table_hovered;
                        let hover_progress = match tile.app_id.as_deref() {
                            Some(id) => ui.ctx().animate_bool_with_time(
                                egui::Id::new(("rbu.treemap.hover", id)),
                                hovered_now,
                                HOVER_ANIM_SECONDS,
                            ),
                            None if hovered_now => 1.0,
                            None => 0.0,
                        };
                        let fill = if hover_progress > 0.0 {
                            mix_color(
                                tint.background,
                                theme::treemap_hover(dark, tint.background),
                                hover_progress,
                            )
                        } else {
                            tint.background
                        };
                        let inset = rect.shrink(INSET);
                        painter.rect_filled(inset, RADIUS, fill);
                        painter.rect_stroke(
                            inset,
                            RADIUS,
                            Stroke::new(1.0, tint.border),
                            StrokeKind::Inside,
                        );

                        let focused = tile
                            .app_id
                            .as_deref()
                            .is_some_and(|id| model.focused.as_deref() == Some(id));
                        let selected = tile
                            .app_id
                            .as_deref()
                            .is_some_and(|id| model.selected.contains(id));
                        if focused {
                            painter.rect_stroke(
                                inset.shrink(0.75),
                                RADIUS,
                                Stroke::new(2.0, tokens.focus),
                                StrokeKind::Inside,
                            );
                        } else if selected {
                            // accent_text holds 3:1 against every tile fill in both themes.
                            painter.rect_stroke(
                                inset.shrink(0.5),
                                RADIUS,
                                Stroke::new(1.5, tokens.accent_text),
                                StrokeKind::Inside,
                            );
                        } else if hover_progress > 0.0 {
                            let hover_border = if dark {
                                tokens.border_strong
                            } else {
                                tokens.text_muted
                            };
                            painter.rect_stroke(
                                inset.shrink(0.5),
                                RADIUS,
                                Stroke::new(
                                    1.0,
                                    mix_color(tint.border, hover_border, hover_progress),
                                ),
                                StrokeKind::Inside,
                            );
                        }

                        let layout = TileLayout::new(inset, tile.app_id.is_some());
                        if let (Some(icon), Some(id)) = (layout.icon, tile.app_id.as_deref()) {
                            if let Some((icons, requests)) = artwork.as_mut() {
                                if !icons.is_known(id) {
                                    if let Some(app) = model.app(id) {
                                        icons.request(app, requests);
                                    }
                                }
                                draw_icon(&painter, icon, tile, icons, dark, tint.foreground);
                            }
                        }
                        draw_label(
                            &painter,
                            layout.text,
                            &tile.elided_label,
                            tile.bytes,
                            tint.foreground,
                        );
                    }

                    if hovered.is_some() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }

                    if response.clicked() {
                        if let Some(pointer) = response.interact_pointer_pos() {
                            if let Some(tile) = tiles
                                .iter()
                                .find(|tile| tile.rect.translate(offset).contains(pointer))
                            {
                                if let Some(id) = &tile.app_id {
                                    let toggle = ui.input(|input| input.modifiers.ctrl);
                                    output.action = Some(if toggle {
                                        TreemapAction::Toggle(id.clone())
                                    } else {
                                        TreemapAction::Focus(id.clone())
                                    });
                                }
                            }
                        }
                    }

                    if let Some(index) = hovered {
                        response.on_hover_ui_at_pointer(|ui| {
                            show_tooltip(ui, model, &tiles[index], total, scale);
                        });
                    }
                });
            output
        })
        .inner;
    if hover_sync.treemap.is_none() && previous_treemap_hover.is_some() {
        ui.ctx().request_repaint();
    }
    output
}

fn chevron(ui: &mut Ui, expanded: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
    let tokens = *theme::tokens(ui);
    if response.hovered() {
        ui.painter().rect_filled(rect, 4.0, tokens.overlay_hover);
    }
    // Painted controls are invisible to AccessKit and to Tab users unless they
    // label themselves and draw the shared focus ring.
    let label = if expanded {
        "Collapse disk footprint"
    } else {
        "Expand disk footprint"
    };
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, expanded, label)
    });
    let color = if response.hovered() {
        tokens.text
    } else {
        tokens.text_muted
    };
    let center = rect.center();
    let points = if expanded {
        vec![
            center + vec2(-4.0, -2.0),
            center + vec2(4.0, -2.0),
            center + vec2(0.0, 3.0),
        ]
    } else {
        vec![
            center + vec2(-2.0, -4.0),
            center + vec2(3.0, 0.0),
            center + vec2(-2.0, 4.0),
        ]
    };
    ui.painter()
        .add(Shape::convex_polygon(points, color, Stroke::NONE));
    crate::ui::focus_ring(ui, &response, 4);
    response.on_hover_text(label).clicked()
}

/// Reserve artwork before text measurement so incoming icons never move labels.
struct TileLayout {
    icon: Option<Rect>,
    text: Rect,
}

impl TileLayout {
    fn new(rect: Rect, app: bool) -> Self {
        let mut text = rect.shrink2(vec2(7.0, 3.0));
        let mut icon = None;
        if app && rect.width().min(rect.height()) >= 22.0 {
            if rect.width() >= 110.0 {
                let size =
                    (rect.height() - 8.0).min(if rect.width() >= 175.0 { 36.0 } else { 24.0 });
                let center = pos2(text.left() + size / 2.0, rect.center().y);
                icon = Some(Rect::from_center_size(center, Vec2::splat(size)));
                text.min.x += size + 8.0;
            } else if rect.height() >= 70.0 && rect.width() >= 60.0 {
                let size = (rect.height() - 46.0).min(28.0);
                let top = rect.center().y - (size + 35.0) / 2.0;
                icon = Some(Rect::from_min_size(
                    pos2(text.left(), top),
                    Vec2::splat(size),
                ));
                text.min.y = top + size + 3.0;
                text.max.y = text.min.y + 32.0;
            } else {
                let size = (rect.width().min(rect.height()) - 8.0).min(32.0);
                icon = Some(Rect::from_center_size(rect.center(), Vec2::splat(size)));
                text = Rect::NOTHING;
            }
        }
        Self { icon, text }
    }
}

fn draw_icon(
    painter: &egui::Painter,
    rect: Rect,
    tile: &TreemapTile,
    icons: &IconCache,
    dark: bool,
    color: Color32,
) {
    let Some(id) = tile.app_id.as_deref() else {
        return;
    };
    if let Some(texture) = icons.texture(id) {
        if icons.needs_backdrop(id, dark) {
            painter.rect_filled(rect, 3.0, Color32::from_gray(if dark { 190 } else { 80 }));
        }
        painter.image(
            texture.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else if let Some(initial) = tile.label.trim().chars().next() {
        painter.rect_filled(rect, 5.0, color.gamma_multiply(0.12));
        painter.with_clip_rect(rect).text(
            rect.center(),
            Align2::CENTER_CENTER,
            initial,
            FontId::new((rect.height() * 0.6).min(18.0), theme::semibold_family()),
            color,
        );
    }
}

fn draw_label(painter: &egui::Painter, rect: Rect, label: &str, bytes: u64, foreground: Color32) {
    if label.is_empty() {
        return;
    }
    let clipped = painter.with_clip_rect(rect);
    let size = (rect.height() >= 30.0)
        .then(|| {
            clipped.layout_no_wrap(
                format_size(Some(bytes)),
                FontId::new(10.5, egui::FontFamily::Monospace),
                foreground,
            )
        })
        .filter(|galley| galley.size().x <= rect.width());
    let center = rect.left_center();
    clipped.text(
        center - vec2(0.0, if size.is_some() { 7.0 } else { 0.0 }),
        Align2::LEFT_CENTER,
        label,
        FontId::new(12.0, theme::semibold_family()),
        foreground,
    );
    if let Some(size) = size {
        clipped.galley(
            center + vec2(0.0, 8.0 - size.size().y / 2.0),
            size,
            foreground,
        );
    }
}

/// Character-wise ellipsis. Runs once per layout, when the tile cache is
/// rebuilt, instead of once per tile per frame.
fn elide(ctx: &egui::Context, text: &str, font: &FontId, max_width: f32) -> String {
    let measure = |candidate: &str| {
        ctx.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(candidate.to_owned(), font.clone(), Color32::WHITE)
                .size()
                .x
        })
    };
    if measure(text) <= max_width {
        return text.to_owned();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let mut candidate = out.clone();
        candidate.push(ch);
        candidate.push('…');
        if measure(&candidate) > max_width {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}

fn show_tooltip(
    ui: &mut Ui,
    model: &AppListModel,
    tile: &TreemapTile,
    total: u64,
    scale: TreemapScale,
) {
    let tokens = *theme::tokens(ui);
    let percent = if total == 0 {
        0.0
    } else {
        tile.bytes as f64 / total as f64 * 100.0
    };
    ui.set_max_width(320.0);
    match &tile.other {
        Some(group) => {
            ui.label(theme::semibold("Other", 12.0).color(tokens.text));
            ui.label(
                egui::RichText::new(format!(
                    "{} · {:.1}% of shown footprint",
                    format_size(Some(group.bytes)),
                    percent
                ))
                .size(11.0)
                .color(tokens.text_muted),
            );
            ui.label(
                egui::RichText::new(format!("{} apps", group.count))
                    .size(10.5)
                    .color(tokens.text_faint),
            );
            for (name, bytes) in &group.samples {
                ui.label(
                    egui::RichText::new(format!("{name} — {}", format_size(Some(*bytes))))
                        .size(10.5)
                        .color(tokens.text_faint),
                );
            }
        }
        None => {
            let source = tile
                .app_id
                .as_deref()
                .and_then(|id| model.app(id))
                .map_or("Other", |app| source_name(app.source));
            ui.label(theme::semibold(&tile.label, 12.0).color(tokens.text));
            ui.label(
                egui::RichText::new(format!(
                    "{} · {:.1}% of shown footprint",
                    format_size(Some(tile.bytes)),
                    percent
                ))
                .size(11.0)
                .color(tokens.text_muted),
            );
            ui.label(
                egui::RichText::new(source)
                    .size(10.5)
                    .color(tokens.text_faint),
            );
            ui.label(
                egui::RichText::new("Click to inspect · Ctrl+Click selects")
                    .size(10.5)
                    .color(tokens.text_faint),
            );
            if scale == TreemapScale::Balanced {
                ui.label(
                    egui::RichText::new("Areas scaled for readability · sizes and % are exact")
                        .size(10.5)
                        .color(tokens.text_faint),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds() -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(1000.0, STRIP_HEIGHT))
    }

    /// One context for the whole test binary: label metrics need initialized
    /// fonts, and reusing it preserves the cached galleys across calls.
    fn test_ctx() -> &'static egui::Context {
        static CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();
        CTX.get_or_init(|| {
            let ctx = egui::Context::default();
            theme::install_fonts(&ctx);
            let _ = ctx.run_ui(Default::default(), |_| {});
            ctx
        })
    }

    fn model_with(sizes: &[u64]) -> AppListModel {
        let mut model = AppListModel::default();
        model.set_apps(
            sizes
                .iter()
                .enumerate()
                .map(|(index, size)| {
                    let mut app = AppEntry::new(
                        format!("app-{index}"),
                        format!("App {index}"),
                        AppSource::Registry,
                    );
                    app.estimated_size_bytes = Some(*size);
                    app
                })
                .collect(),
        );
        model
    }

    #[test]
    fn squarify_handles_degenerate_inputs() {
        assert!(squarify(&[], bounds()).is_empty());
        let single = squarify(&[42.0], bounds());
        assert_eq!(single.len(), 1);
        assert!((single[0].width() - 1000.0).abs() < 0.01);
        assert!((single[0].height() - STRIP_HEIGHT).abs() < 0.01);
        let zero = squarify(&[0.0, 0.0], bounds());
        assert_eq!(zero.len(), 2);
        assert!(zero.iter().all(|rect| !rect.is_positive()));
        let nan = squarify(&[f64::NAN, f64::INFINITY], bounds());
        assert!(nan.iter().all(|rect| !rect.is_positive()));
    }

    #[test]
    fn squarify_stays_in_bounds_without_overlap() {
        let weights: Vec<f64> = (1..=30).map(|value| f64::from(value * value)).collect();
        let rects = squarify(&weights, bounds());
        let total_area = f64::from(bounds().width()) * f64::from(bounds().height());
        let mut painted = 0.0;
        for rect in &rects {
            assert!(rect.min.x >= -0.01 && rect.min.y >= -0.01);
            assert!(rect.max.x <= 1000.01 && rect.max.y <= STRIP_HEIGHT + 0.01);
            painted += f64::from(rect.width()) * f64::from(rect.height());
        }
        for (index, first) in rects.iter().enumerate() {
            for second in &rects[index + 1..] {
                let overlap = first.intersect(*second);
                if overlap.is_positive() {
                    assert!(
                        f64::from(overlap.width()) * f64::from(overlap.height()) < 0.01,
                        "tiles overlap"
                    );
                }
            }
        }
        assert!((painted - total_area).abs() / total_area < 0.01);
    }

    #[test]
    fn tail_aggregates_exact_totals() {
        let sizes: Vec<u64> = (0..500).map(|index| 1000 - index as u64).collect();
        let expected: u64 = sizes.iter().sum();
        let model = model_with(&sizes);
        let mut cache = TreemapCache::default();
        let tiles = cache.tiles(
            test_ctx(),
            &model,
            bounds().size(),
            TreemapScale::Linear,
            false,
        );
        assert!(tiles.len() <= MAX_TILES + 1);
        let emitted: u64 = tiles.iter().map(|tile| tile.bytes).sum();
        assert_eq!(emitted, expected);
        let other = tiles
            .iter()
            .find(|tile| tile.other.is_some())
            .expect("tail should aggregate");
        let group = other.other.as_ref().unwrap();
        let individual = tiles.len() - 1;
        assert_eq!(group.count, sizes.len() - individual);
        assert_eq!(
            group.bytes
                + tiles
                    .iter()
                    .filter(|tile| tile.other.is_none())
                    .map(|tile| tile.bytes)
                    .sum::<u64>(),
            expected
        );
    }

    #[test]
    fn single_remainder_is_not_other() {
        let sizes = vec![100; MAX_TILES + 1];
        let model = model_with(&sizes);
        let mut cache = TreemapCache::default();
        let tiles = cache.tiles(
            test_ctx(),
            &model,
            bounds().size(),
            TreemapScale::Linear,
            false,
        );
        assert_eq!(tiles.len(), MAX_TILES + 1);
        assert!(tiles.iter().all(|tile| tile.other.is_none()));
    }

    #[test]
    fn cache_reuses_layout_until_key_changes() {
        let mut model = model_with(&[500, 400, 300, 200, 100]);
        let mut cache = TreemapCache::default();
        cache.tiles(
            test_ctx(),
            &model,
            bounds().size(),
            TreemapScale::Linear,
            false,
        );
        cache.tiles(
            test_ctx(),
            &model,
            bounds().size(),
            TreemapScale::Linear,
            false,
        );
        assert_eq!(cache.recomputes, 1);
        model.set_search("App".into());
        cache.tiles(
            test_ctx(),
            &model,
            bounds().size(),
            TreemapScale::Linear,
            false,
        );
        assert_eq!(cache.recomputes, 2);
        cache.tiles(
            test_ctx(),
            &model,
            vec2(900.0, STRIP_HEIGHT),
            TreemapScale::Linear,
            false,
        );
        assert_eq!(cache.recomputes, 3);
        cache.tiles(
            test_ctx(),
            &model,
            vec2(900.0, STRIP_HEIGHT),
            TreemapScale::Balanced,
            false,
        );
        assert_eq!(cache.recomputes, 4);
        cache.tiles(
            test_ctx(),
            &model,
            vec2(900.0, STRIP_HEIGHT),
            TreemapScale::Balanced,
            true,
        );
        assert_eq!(cache.recomputes, 5);
    }

    #[test]
    fn is_game_matches_launchers_without_false_positives() {
        let steam = AppEntry::new("steam:730", "Counter-Strike 2", AppSource::Steam);
        assert!(is_game(&steam));

        let mut registry_steam =
            AppEntry::new("registry:cs2", "Counter-Strike 2", AppSource::Registry);
        registry_steam.uninstall_string = Some("steam://uninstall/730".into());
        assert!(is_game(&registry_steam));

        let mut epic = AppEntry::new("registry:epic-game", "Alan Wake 2", AppSource::Registry);
        epic.install_location = Some(r"C:\Program Files\Epic Games\AlanWake2".into());
        assert!(is_game(&epic));

        let mut ea = AppEntry::new("registry:ea-game", "Battlefield", AppSource::Registry);
        ea.install_location = Some(r"C:\Program Files\EA Games\Battlefield".into());
        assert!(is_game(&ea));

        let mut xbox = AppEntry::new("registry:xbox-game", "Forza", AppSource::Registry);
        xbox.install_location = Some(r"C:\XboxGames\Forza".into());
        assert!(is_game(&xbox));

        let mut gog = AppEntry::new("registry:gog-game", "Cyberpunk 2077", AppSource::Registry);
        gog.install_location = Some(r"C:\GOG Galaxy\Games\Cyberpunk 2077".into());
        assert!(is_game(&gog));

        for source in [
            AppSource::Epic,
            AppSource::Gog,
            AppSource::Ea,
            AppSource::Ubisoft,
        ] {
            let mut launched = AppEntry::new("game:1", "Launcher Game", source);
            launched.install_location = Some(r"D:\Custom Library\Game".into());
            assert!(is_game(&launched), "{source:?} is a game source");
            assert_eq!(tone_index(&launched), 3, "{source:?} uses the amber tone");
        }

        let mut visual_studio =
            AppEntry::new("msi:vs", "Visual Studio Community 2022", AppSource::Msi);
        visual_studio.install_location =
            Some(r"C:\Program Files\Microsoft Visual Studio\2022\Community".into());
        visual_studio.uninstall_string =
            Some(r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\setup.exe".into());
        assert!(!is_game(&visual_studio));

        let mut steam_client = AppEntry::new("registry:steam", "Steam", AppSource::Registry);
        steam_client.install_location = Some(r"C:\Program Files (x86)\Steam".into());
        steam_client.uninstall_string = Some(r"C:\Program Files (x86)\Steam\uninstall.exe".into());
        assert!(!is_game(&steam_client));

        let mut tool = AppEntry::new("registry:7zip", "7-Zip", AppSource::Registry);
        tool.install_location = Some(r"C:\Program Files\7-Zip".into());
        assert!(!is_game(&tool));
    }

    #[test]
    fn hide_games_removes_launcher_tiles_and_counts_them() {
        let mut tool = AppEntry::new("reg:tool", "Editor", AppSource::Registry);
        tool.estimated_size_bytes = Some(600);

        for source in [
            AppSource::Epic,
            AppSource::Gog,
            AppSource::Ea,
            AppSource::Ubisoft,
        ] {
            let mut game = AppEntry::new("game:1", "Game", source);
            game.estimated_size_bytes = Some(400);

            let mut model = AppListModel::default();
            model.set_apps(vec![tool.clone(), game]);

            let mut cache = TreemapCache::default();
            let hidden = cache.summary(&model, true);
            assert_eq!(hidden.hidden_games, 1, "{source:?}");
            assert_eq!(hidden.total_bytes, 600, "{source:?}");

            let tiles = cache.tiles(
                test_ctx(),
                &model,
                bounds().size(),
                TreemapScale::Linear,
                true,
            );
            assert_eq!(tiles.len(), 1, "{source:?}");
            assert_eq!(tiles[0].label, "Editor", "{source:?}");

            let shown = cache.summary(&model, false);
            assert_eq!(shown.hidden_games, 0, "{source:?}");
            assert_eq!(shown.total_bytes, 1000, "{source:?}");
        }
    }

    #[test]
    fn balanced_scale_enlarges_small_tiles_but_keeps_true_bytes() {
        let mut sizes = vec![1_000_000_000u64; 10];
        sizes.insert(0, 180_000_000_000);
        let model = model_with(&sizes);
        let strip = vec2(1920.0, STRIP_HEIGHT);

        let mut linear_cache = TreemapCache::default();
        let linear = linear_cache
            .tiles(test_ctx(), &model, strip, TreemapScale::Linear, false)
            .to_vec();
        let mut balanced_cache = TreemapCache::default();
        let balanced = balanced_cache
            .tiles(test_ctx(), &model, strip, TreemapScale::Balanced, false)
            .to_vec();

        let area = |tiles: &[TreemapTile]| {
            tiles
                .iter()
                .find(|tile| tile.label == "App 1")
                .map(|tile| tile.rect.width() * tile.rect.height())
                .unwrap()
        };
        assert!(
            area(&balanced) > area(&linear) * 5.0,
            "balanced {} vs linear {}",
            area(&balanced),
            area(&linear)
        );
        for (tiles, expected) in [(&linear, &sizes), (&balanced, &sizes)] {
            for tile in tiles.iter().filter(|tile| tile.other.is_none()) {
                let index: usize = tile.label.trim_start_matches("App ").parse().unwrap();
                assert_eq!(tile.bytes, expected[index], "tile bytes stay linear");
            }
        }
    }

    #[test]
    fn games_use_the_amber_tone() {
        let mut registry_game =
            AppEntry::new("registry:cs2", "Counter-Strike 2", AppSource::Registry);
        registry_game.uninstall_string = Some("steam://uninstall/730".into());
        assert_eq!(tone_index(&registry_game), 3);
        let tool = AppEntry::new("registry:7zip", "7-Zip", AppSource::Registry);
        assert_eq!(tone_index(&tool), 0);
    }

    #[test]
    fn hide_games_removes_games_from_layout() {
        let mut model = model_with(&[10_000_000_000, 500_000_000]);
        model.apps[0].install_location = Some(r"C:\Program Files\Epic Games\BigGame".into());
        model.recompute();
        let mut cache = TreemapCache::default();
        let shown = cache
            .tiles(
                test_ctx(),
                &model,
                bounds().size(),
                TreemapScale::Linear,
                false,
            )
            .to_vec();
        assert_eq!(shown.len(), 2);
        let hidden = cache
            .tiles(
                test_ctx(),
                &model,
                bounds().size(),
                TreemapScale::Linear,
                true,
            )
            .to_vec();
        assert_eq!(hidden.len(), 1);
        assert_eq!(hidden[0].label, "App 1");
    }

    #[test]
    fn elided_labels_are_cached_until_the_layout_or_revision_changes() {
        let ctx = test_ctx();
        let mut model = model_with(&[10_000_000_000]);
        model.apps[0].display_name =
            "A very long application name that cannot fit a narrow tile".to_owned();
        model.recompute();

        let mut cache = TreemapCache::default();
        let small = vec2(140.0, STRIP_HEIGHT);
        let tiles = cache.tiles(ctx, &model, small, TreemapScale::Linear, false);
        let first = tiles[0].elided_label.clone();
        assert!(first.ends_with('…'), "expected an elided label: {first:?}");
        let measured = cache.elide_computations;
        assert!(measured > 0);

        // A repaint with the same layout key must not measure anything again.
        cache.tiles(ctx, &model, small, TreemapScale::Linear, false);
        assert_eq!(cache.elide_computations, measured);

        // A resize rebuilds the layout and its labels.
        cache.tiles(
            ctx,
            &model,
            vec2(700.0, STRIP_HEIGHT),
            TreemapScale::Linear,
            false,
        );
        assert!(cache.elide_computations > measured);

        // A data revision change rebuilds them too.
        let before_revision = cache.elide_computations;
        model.recompute();
        cache.tiles(
            ctx,
            &model,
            vec2(700.0, STRIP_HEIGHT),
            TreemapScale::Linear,
            false,
        );
        assert!(cache.elide_computations > before_revision);
    }

    #[test]
    fn dpi_scale_invalidates_cached_labels() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let _ = ctx.run_ui(Default::default(), |_| {});
        let model = model_with(&[10_000_000_000]);
        let size = vec2(700.0, STRIP_HEIGHT);
        let mut cache = TreemapCache::default();
        cache.tiles(&ctx, &model, size, TreemapScale::Linear, false);
        let computed = cache.elide_computations;

        ctx.set_pixels_per_point(2.0);
        // `set_pixels_per_point` takes effect at the start of the next pass.
        let _ = ctx.run_ui(Default::default(), |_| {});
        cache.tiles(&ctx, &model, size, TreemapScale::Linear, false);
        assert!(
            cache.elide_computations > computed,
            "a DPI change must re-measure labels"
        );
    }

    #[test]
    fn tile_icons_fit_and_never_cover_labels() {
        for w in [12.0, 22.0, 48.0, 60.0, 109.0, 110.0, 176.0, 800.0] {
            for h in [12.0, 22.0, 40.0, 70.0, 96.0, 200.0] {
                let rect = Rect::from_min_size(pos2(3.0, 7.0), vec2(w, h));
                let layout = TileLayout::new(rect, true);
                if let Some(icon) = layout.icon {
                    assert!(rect.contains_rect(icon));
                    assert!(!layout.text.intersects(icon));
                } else {
                    assert!(w.min(h) < 22.0);
                }
                assert!(TileLayout::new(rect, false).icon.is_none());
            }
        }
    }

    #[test]
    fn treemap_uses_the_shared_icon_texture_without_duplicate_requests() {
        use crate::worker::icons::IconResult;
        let mut model = model_with(&[100_000]);
        model.apps[0].display_icon = Some(r"C:\Tools\Example.exe".to_owned());
        let mut cache = TreemapCache::default();
        let mut icons = IconCache::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = sync_ctx();
        let mut hover = HoverSync::default();
        let mut frame = |icons: &mut IconCache| {
            ctx.run_ui(Default::default(), |ui| {
                show(
                    ui,
                    &model,
                    &mut cache,
                    true,
                    TreemapScale::Linear,
                    false,
                    160.0,
                    &mut hover,
                    Some((icons, &tx)),
                );
            })
        };
        let _ = frame(&mut icons);
        let IconRequest::Load { app_id, key, .. } = rx.try_recv().unwrap() else {
            panic!("expected artwork")
        };
        let _ = frame(&mut icons);
        icons.handle_result(
            &ctx,
            IconResult::Loaded {
                app_id: app_id.clone(),
                key,
                image: rbu_win32::IconImage {
                    width: 2,
                    height: 2,
                    rgba: vec![255; 16],
                },
            },
        );
        let texture = icons.texture(&app_id).unwrap().id();
        assert!(frame(&mut icons)
            .shapes
            .iter()
            .any(|shape| matches!(&shape.shape, Shape::Mesh(mesh) if mesh.texture_id == texture)));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn painted_tiles_use_the_cached_elided_label() {
        use crate::state::settings::ThemeSetting;
        use crate::test_support::{paint, texts};

        let mut model = model_with(&[10_000_000_000]);
        model.apps[0].display_name =
            "A very long application name that cannot fit a narrow tile".to_owned();
        model.recompute();
        let mut cache = TreemapCache::default();
        let mut hover_sync = HoverSync::default();
        let shapes = paint(240.0, 180.0, ThemeSetting::Light, |ui| {
            show(
                ui,
                &model,
                &mut cache,
                true,
                TreemapScale::Linear,
                false,
                TREEMAP_DEFAULT_HEIGHT,
                &mut hover_sync,
                None,
            );
        });
        let painted = texts(&shapes);
        assert!(
            painted.iter().any(|(text, _)| text.ends_with('…')),
            "no elided label painted: {painted:?}"
        );
        assert!(!painted
            .iter()
            .any(|(text, _)| text == "A very long application name that cannot fit a narrow tile"));
    }

    fn sync_ctx() -> egui::Context {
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
        // Snap 80ms hover animations so one headless frame reaches the target.
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        ctx
    }

    fn sync_frame(
        ctx: &egui::Context,
        model: &AppListModel,
        cache: &mut TreemapCache,
        hover: &mut HoverSync,
        events: Vec<egui::Event>,
        expanded: bool,
        height: f32,
    ) -> egui::FullOutput {
        let time = ctx.data_mut(|data| {
            let time =
                data.get_temp_mut_or_insert_with(egui::Id::new("treemap-sync-test-time"), || 0.0);
            *time += 0.5;
            *time
        });
        let input = egui::RawInput {
            time: Some(time),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 460.0))),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            let _ = show(
                ui,
                model,
                cache,
                expanded,
                TreemapScale::Linear,
                false,
                height,
                hover,
                None,
            );
        })
    }

    /// Tile fills use the 4px corner radius and live below the card header.
    fn tile_rects(shapes: &[egui::epaint::ClippedShape]) -> Vec<(Rect, Color32)> {
        let mut rects: Vec<(Rect, Color32)> = shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect)
                    if (rect.corner_radius.nw as f32 - RADIUS).abs() < 0.01
                        && rect.rect.top() > TREEMAP_HEADER_HEIGHT
                        && rect.rect.width() > 20.0
                        && rect.rect.height() > 20.0 =>
                {
                    Some((rect.rect, rect.fill))
                }
                _ => None,
            })
            .collect();
        rects.sort_by(|a, b| {
            (b.0.width() * b.0.height())
                .partial_cmp(&(a.0.width() * a.0.height()))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        rects
    }

    #[test]
    fn treemap_hover_sync_is_bidirectional_and_clears_on_leave() {
        let ctx = sync_ctx();
        let model = model_with(&[60_000_000, 40_000_000]);
        let mut cache = TreemapCache::default();
        let mut hover = HoverSync::default();

        let first = sync_frame(
            &ctx,
            &model,
            &mut cache,
            &mut hover,
            Vec::new(),
            true,
            TREEMAP_DEFAULT_HEIGHT,
        );
        let tiles = tile_rects(&first.shapes);
        assert!(tiles.len() >= 2, "both tiles painted: {tiles:?}");
        let (largest, baseline_fill) = tiles[0];

        // Local pointer hover sets the outgoing treemap -> table hand-off.
        let _ = sync_frame(
            &ctx,
            &model,
            &mut cache,
            &mut hover,
            vec![egui::Event::PointerMoved(largest.center())],
            true,
            TREEMAP_DEFAULT_HEIGHT,
        );
        assert_eq!(hover.treemap.as_deref(), Some("app-0"));
        // Stationary tile hover: with 0ms animations snapped, the hand-off is
        // unchanged, so no immediate repaint is requested every frame.
        let mut stationary = None;
        for _ in 0..12 {
            stationary = Some(sync_frame(
                &ctx,
                &model,
                &mut cache,
                &mut hover,
                Vec::new(),
                true,
                TREEMAP_DEFAULT_HEIGHT,
            ));
        }
        let stationary = stationary.expect("stationary frames ran");
        assert_eq!(hover.treemap.as_deref(), Some("app-0"));
        assert!(
            !stationary.viewport_output[&egui::ViewportId::ROOT]
                .repaint_delay
                .is_zero(),
            "stationary tile hover must settle instead of requesting a repaint every frame"
        );
        let _ = sync_frame(
            &ctx,
            &model,
            &mut cache,
            &mut hover,
            vec![egui::Event::PointerMoved(pos2(2.0, 2.0))],
            true,
            TREEMAP_DEFAULT_HEIGHT,
        );
        assert_eq!(hover.treemap, None, "leaving the strip clears the hand-off");

        // Incoming table hover highlights the matching tile even with no local
        // pointer and without writing anything back into `hover.treemap`.
        hover.table = Some("app-0".to_owned());
        let synced = sync_frame(
            &ctx,
            &model,
            &mut cache,
            &mut hover,
            Vec::new(),
            true,
            TREEMAP_DEFAULT_HEIGHT,
        );
        assert_eq!(hover.treemap, None);
        let synced_fill = tile_rects(&synced.shapes)[0].1;
        assert_ne!(
            synced_fill, baseline_fill,
            "hover-synced tile must paint the hover fill"
        );

        // A filtered-out / unknown table hover id paints no highlight.
        hover.table = Some("not-in-the-filtered-set".to_owned());
        let unknown = sync_frame(
            &ctx,
            &model,
            &mut cache,
            &mut hover,
            Vec::new(),
            true,
            TREEMAP_DEFAULT_HEIGHT,
        );
        assert_eq!(tile_rects(&unknown.shapes)[0].1, baseline_fill);
    }

    #[test]
    fn treemap_strip_height_follows_the_panel_height_and_collapses_to_header() {
        let ctx = sync_ctx();
        let model = model_with(&[50_000_000]);
        let mut cache = TreemapCache::default();
        let mut hover = HoverSync::default();

        let short = sync_frame(
            &ctx,
            &model,
            &mut cache,
            &mut hover,
            Vec::new(),
            true,
            TREEMAP_DEFAULT_HEIGHT,
        );
        let tall = sync_frame(
            &ctx,
            &model,
            &mut cache,
            &mut hover,
            Vec::new(),
            true,
            280.0,
        );
        let short_height = tile_rects(&short.shapes)[0].0.height();
        let tall_height = tile_rects(&tall.shapes)[0].0.height();
        assert!(
            tall_height > short_height + 100.0,
            "strip must grow with the panel: {short_height:.1} vs {tall_height:.1}"
        );

        let collapsed = sync_frame(
            &ctx,
            &model,
            &mut cache,
            &mut hover,
            Vec::new(),
            false,
            280.0,
        );
        assert!(
            tile_rects(&collapsed.shapes).is_empty(),
            "collapsed treemap paints header only"
        );
        let painted = crate::test_support::texts(&collapsed.shapes);
        assert!(painted.iter().any(|(text, _)| text == "Disk Footprint"));
        assert_eq!(HEIGHT_ANIM_ID, "rbu.treemap.height");
        assert_eq!(TREEMAP_MIN_HEIGHT, 96.0);
        assert_eq!(TREEMAP_DEFAULT_HEIGHT, 160.0);
        assert_eq!(TREEMAP_MAX_HEIGHT, 360.0);
    }

    #[test]
    fn size_enrichment_revision_invalidates_cached_tiles() {
        let ctx = test_ctx();
        let mut model = model_with(&[50_000_000, 0]);
        model.apps[1].estimated_size_bytes = None;
        model.recompute();
        let mut cache = TreemapCache::default();
        let size = vec2(800.0, STRIP_HEIGHT);
        assert_eq!(
            cache
                .tiles(ctx, &model, size, TreemapScale::Linear, false)
                .len(),
            1
        );
        assert!(model.apply_storage(vec![(
            "app-1".into(),
            rbu_core::model::DiskUsage {
                program: 50_000_000,
                ..Default::default()
            }
        )]));
        assert_eq!(
            cache
                .tiles(ctx, &model, size, TreemapScale::Linear, false)
                .len(),
            2,
            "a background size result bumps the revision and rebuilds tiles"
        );
    }
}

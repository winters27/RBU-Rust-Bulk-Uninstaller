//! Header row: the tri-state select-all box and one sortable button per visible
//! column, sharing the painted 7x4 chevron with the Startup table.

use super::columns::*;
use super::*;

/// Paints the header and returns the y of its bottom edge, so the caller can
/// underline the band without reaching back into the table state.
#[allow(clippy::too_many_arguments)]
pub(super) fn header(
    header: &mut egui_extras::TableRow<'_, '_>,
    columns: TableColumns,
    sorted: SortKey,
    ascending: bool,
    all_selected: bool,
    some_selected: bool,
    actions: &mut Vec<RowAction>,
    widths: &mut Vec<f32>,
) -> (f32, egui::Response) {
    header.col(|ui| {
        widths.push(ui.max_rect().width());
        pad_checkbox(ui);
        let response = fluent_checkbox(
            ui,
            all_selected,
            some_selected,
            if all_selected {
                "Clear selection"
            } else {
                "Select all shown applications"
            },
        );
        if response.clicked() {
            actions.push(if all_selected {
                RowAction::DeselectVisible
            } else {
                RowAction::SelectAllFiltered
            });
        }
    });
    header.col(|ui| {
        widths.push(ui.max_rect().width());
    });
    sortable_header(
        header,
        widths,
        "Name",
        SortKey::Name,
        sorted,
        ascending,
        false,
        actions,
    );
    if columns.publisher {
        sortable_header(
            header,
            widths,
            "Publisher",
            SortKey::Publisher,
            sorted,
            ascending,
            false,
            actions,
        );
    }
    if columns.version {
        sortable_header(
            header,
            widths,
            "Version",
            SortKey::Version,
            sorted,
            ascending,
            false,
            actions,
        );
    }
    sortable_header(
        header,
        widths,
        "Size",
        SortKey::Size,
        sorted,
        ascending,
        true,
        actions,
    );
    if columns.install_date {
        sortable_header(
            header,
            widths,
            "Install date",
            SortKey::InstallDate,
            sorted,
            ascending,
            false,
            actions,
        );
    }
    if columns.source {
        sortable_header(
            header,
            widths,
            "Source",
            SortKey::Source,
            sorted,
            ascending,
            false,
            actions,
        );
    }
    if columns.certificate {
        sortable_header(
            header,
            widths,
            "Certificate",
            SortKey::Certificate,
            sorted,
            ascending,
            false,
            actions,
        );
    }
    if columns.quiet {
        sortable_header(
            header,
            widths,
            "Quiet",
            SortKey::Quiet,
            sorted,
            ascending,
            false,
            actions,
        );
    }
    if columns.boot {
        sortable_header(
            header,
            widths,
            "Boot",
            SortKey::Boot,
            sorted,
            ascending,
            false,
            actions,
        );
    }
    let response = header.response();
    (response.rect.bottom(), response)
}

#[allow(clippy::too_many_arguments)]
fn sortable_header(
    header: &mut egui_extras::TableRow<'_, '_>,
    widths: &mut Vec<f32>,
    text: &str,
    key: SortKey,
    current: SortKey,
    ascending: bool,
    right_aligned: bool,
    actions: &mut Vec<RowAction>,
) {
    header.col(|ui| {
        widths.push(ui.max_rect().width());
        let tokens = theme::tokens(ui);
        let sort_label = text.to_owned();
        let active = current == key;
        let color = if active {
            tokens.text
        } else {
            tokens.text_muted
        };
        let label = RichText::new(text)
            .font(FontId::new(11.0, theme::semibold_family()))
            .color(color);
        let button = egui::Button::new(label).frame(false);
        // The chevron is painted in the same 7x4 triangle the Startup table
        // uses, so both tables share one sort indicator and no font glyph.
        let mut chevron = None;
        let response = if right_aligned {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Gutter and chevron gap are explicit: the automatic 8px item
                // spacing would push the label 16px off the numbers it heads.
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(SIZE_GUTTER);
                if active {
                    chevron = Some(
                        ui.allocate_exact_size(Vec2::new(8.0, 14.0), Sense::hover())
                            .0,
                    );
                    ui.add_space(4.0);
                }
                ui.add(button)
            })
            .inner
        } else {
            let response = ui.add(button);
            if active {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(4.0);
                chevron = Some(
                    ui.allocate_exact_size(Vec2::new(8.0, 14.0), Sense::hover())
                        .0,
                );
            }
            response
        };
        if let Some(rect) = chevron {
            sort_chevron(ui, rect, ascending, color);
        }
        crate::ui::focus_ring(ui, &response, 4);
        if response
            .on_hover_text(if key==SortKey::Size {
                "Sort by private disk use, including matched app data and caches. Shared files are excluded. ~ means estimated and ≥ means incomplete.".to_owned()
            } else {format!("Sort by {sort_label}")})
            .clicked()
        {
            actions.push(RowAction::Sort(key));
        }
    });
}

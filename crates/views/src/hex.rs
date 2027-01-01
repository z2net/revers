mod commands;
mod edit;
mod find;
#[cfg(all(test, feature = "test-support"))]
mod tests;

use std::rc::Rc;

use gpui_kit::base::InteractiveElementExt;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::{ScrollableElement, Scrollbar};
use gpui_kit::component::{ActiveTheme, VirtualListScrollHandle, h_flex, v_flex, v_virtual_list};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_api::{Address, HEX_ROW_BYTES, HexGrid, HexStop, Query, Report, Space};

use crate::{AnalysisPanel, action, navigation::format_address};

const LINE_HEIGHT: f32 = 26.;

pub(super) fn is_hex(kind: &str) -> bool {
    matches!(kind, "hex" | "original")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HexTarget {
    At(Address),
    First(usize),
    Last(usize),
}

pub(super) struct HexView {
    pub(super) selected: Option<Address>,
    commands: commands::Commands,
    edit: edit::InlineEdit,
    find: find::Find,
    focus: FocusHandle,
    scroll: VirtualListScrollHandle,
    horizontal: ScrollHandle,
    viewport: Size<Pixels>,
    row_height: Pixels,
}

impl HexView {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AnalysisPanel>) -> Self {
        Self { selected: None, commands: commands::Commands::new(window, cx), edit: edit::InlineEdit::new(window, cx),
            find: find::Find::new(window, cx), focus: cx.focus_handle(), scroll: VirtualListScrollHandle::new(),
            horizontal: ScrollHandle::new(),
            viewport: size(px(0.), px(0.)), row_height: px(LINE_HEIGHT) }
    }

    pub(super) fn page_size(&self, window: &Window) -> usize {
        let height = if self.viewport.height > px(0.) { self.viewport.height } else { window.viewport_size().height };
        ((height / self.row_height).floor() as usize).max(1)
    }

    pub(super) fn refresh(&mut self) {
        self.selected = None;
        self.scroll = VirtualListScrollHandle::new();
    }
}

fn locate(grid: &HexGrid, address: Address) -> Option<(usize, usize)> {
    let start = grid.rows.first()?.at;
    let offset = usize::try_from(address.offset.checked_sub(start.offset)?).ok()?;
    let (row, column) = (offset / HEX_ROW_BYTES, offset % HEX_ROW_BYTES);
    let item = grid.rows.get(row)?;
    (item.at.space == address.space && column < item.cells.len()).then_some((row, column))
}

pub(super) fn valid_answer(query: &Query, report: &Report) -> bool {
    let Some(grid) = &report.hex_grid else { return !is_hex(&query.kind) };
    if !is_hex(&query.kind) || grid.rows.len() != report.rows.len() || grid.rows.len() > query.count
        || (grid.stop == HexStop::More) != report.next.is_some()
        || report.next.is_some_and(|next| query.skip.checked_add(query.count) != Some(next))
        || (grid.stop == HexStop::More && grid.rows.len() != query.count)
    {
        return false;
    }
    let Some(base) = query.skip.checked_mul(HEX_ROW_BYTES).and_then(|offset| query.at.advance(offset as u64).ok())
    else { return false };
    let rows_valid = grid.rows.iter().zip(&report.rows).enumerate().all(|(i, (row, legacy))| {
        let count = row.cells.len();
        (1..=HEX_ROW_BYTES).contains(&count) && (i + 1 == grid.rows.len() || count == HEX_ROW_BYTES)
            && base.advance((i * HEX_ROW_BYTES) as u64).ok() == Some(row.at) && legacy.at == Some(row.at)
            && row.at.advance((count - 1) as u64).is_ok()
            && row.cells.iter().enumerate().all(|(column, cell)| {
                (row.at.space != Space::File || row.at.offset.checked_add(column as u64) == cell.file_offset)
                    && (query.kind != "original" || cell.file_offset.is_some())
            })
    });
    let past = grid.rows.last().map_or(Some(base), |row| row.at.advance(row.cells.len() as u64).ok());
    let stop_valid = match grid.stop {
        HexStop::More => past.is_some(),
        HexStop::AddressLimit => past.is_none(),
        HexStop::FileEnd(at) => base.space == Space::File && past == Some(at),
        HexStop::Unmapped(at) | HexStop::Unbacked(at) => past == Some(at),
    };
    rows_valid && stop_valid
        && grid.before.is_none_or(|range| range.start.space == base.space && range.last.space == base.space
            && range.start <= range.last && range.last < base)
        && grid.after_gap.is_none_or(|next| next.space == base.space && past.is_some_and(|past| next > past)
            && matches!(grid.stop, HexStop::Unmapped(_) | HexStop::Unbacked(_)))
}

impl AnalysisPanel {
    fn navigate_hex_command(&mut self, at: Address, len: usize, count: usize, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut query = Query { at, count, skip: 0, ..self.query().clone() };
        let target = HexTarget::At(at);
        if at.space != Space::File {
            self.navigate_hex(query, target, window, cx);
            return;
        }
        let Some(document) = &self.document else { return };
        let file_start = document.file_start().offset;
        let align = |offset: u64| (offset - offset % HEX_ROW_BYTES as u64).max(file_start);
        let base = align(at.offset);
        let visible = self.query().at.space == Space::File && self.hex_grid().is_some_and(|grid| {
            let Some(first) = grid.rows.first() else { return false };
            if align(first.at.offset) != first.at.offset
                || (first.at.offset % HEX_ROW_BYTES as u64 != 0 && first.at.offset != base)
            {
                return false;
            }
            let Some((start, _)) = locate(grid, at) else { return false };
            at.advance((len - 1) as u64).ok().and_then(|last| locate(grid, last))
                .is_some_and(|(end, _)| end - start < self.hex.page_size(window))
        });
        if visible {
            query = self.query().clone();
        } else {
            query.at.offset = base;
        }
        self.navigate_hex_to(query, target, Some(at), window, cx);
    }

    fn hex_grid(&self) -> Option<&HexGrid> {
        self.report.as_ref()?.hex_grid.as_ref()
    }

    pub(super) fn focus_hex_grid(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.hex.focus.focus(window, cx);
    }

    pub(super) fn restore_hex_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(grid) = self.hex_grid() else { return };
        let at = match self.navigation.hex_target() {
            HexTarget::At(at) => locate(grid, at).map(|_| at),
            HexTarget::First(column) => grid.rows.first()
                .and_then(|row| row.at.advance(column.min(row.cells.len() - 1) as u64).ok()),
            HexTarget::Last(column) => grid.rows.last()
                .and_then(|row| row.at.advance(column.min(row.cells.len() - 1) as u64).ok()),
        };
        if let Some(at) = at {
            self.select_hex_byte(at, false, window, cx);
        } else {
            self.hex.selected = None;
        }
    }

    fn select_hex_byte(&mut self, at: Address, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, _)) = self.hex_grid().and_then(|grid| locate(grid, at)) else { return };
        let changed = self.hex.selected != Some(at);
        if focus && changed {
            self.cancel_hex_search();
        }
        self.hex.selected = Some(at);
        self.navigation.remember_hex(HexTarget::At(at));
        self.hex.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        if focus {
            self.hex.focus.focus(window, cx);
        }
        if changed {
            if focus && self.navigation.hex_command_address().is_some() {
                self.address.update(cx, |input, cx| input.set_value(format_address(at), window, cx));
            }
            self.sync_inline_hex_target();
            self.sync_annotation(window, cx);
        }
        cx.notify();
    }

    pub(super) fn edit_address(&self) -> Option<Address> {
        if is_hex(&self.query().kind) { self.hex.selected } else { Some(self.query().at) }
    }

    pub(super) fn patch_address(&self) -> Option<Address> {
        if !is_hex(&self.query().kind) {
            return Some(self.query().at);
        }
        let at = self.hex.selected?;
        let grid = self.hex_grid()?;
        let (row, column) = locate(grid, at)?;
        (self.query().kind == "hex" && grid.rows[row].cells[column].file_offset.is_some()).then_some(at)
    }

    pub(super) fn choose_hex_source(&mut self, kind: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.query().kind == kind {
            return;
        }
        let target = self.navigation.hex_target();
        let query = if is_hex(&self.query().kind) {
            Query { kind: kind.into(), ..self.query().clone() }
        } else {
            Query { kind: kind.into(), at: self.query().at, filter: String::new(),
                count: self.hex.page_size(window), skip: 0 }
        };
        let target = if is_hex(&self.query().kind) { target } else { HexTarget::At(query.at) };
        self.navigate_hex_to(query, target, self.navigation.hex_command_address(), window, cx);
    }

    pub(super) fn fit_hex_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query();
        let count = self.hex.page_size(window);
        if !is_hex(&query.kind) || count == query.count {
            return;
        }
        let at = self.hex.selected.or_else(|| self.hex_grid()?.rows.first().map(|row| row.at)).unwrap_or(query.at);
        self.navigate_hex(Query { at, count, skip: 0, ..query.clone() }, HexTarget::At(at), window, cx);
    }

    pub(super) fn page_hex(&mut self, forward: bool, mut target: HexTarget, allow_gap: bool, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(report) = self.report.as_ref() else { return };
        let Some(grid) = report.hex_grid.as_ref() else { return };
        let mut query = self.query().clone();
        if forward {
            if let Some(next) = report.next {
                query.skip = next;
            } else if let Some(next) = grid.after_gap.filter(|_| allow_gap) {
                query.at = next;
                query.skip = 0;
            } else {
                return;
            }
        } else if query.skip > 0 {
            query.skip = query.skip.saturating_sub(query.count);
        } else if let Some(range) = grid.before.filter(|range| allow_gap || range.last.advance(1).ok() == Some(query.at)) {
            let distance = query.count.saturating_mul(HEX_ROW_BYTES).saturating_sub(1) as u64;
            query.at.offset = range.last.offset.saturating_sub(distance).max(range.start.offset);
            let last_index = range.last.offset - query.at.offset;
            let width = HEX_ROW_BYTES as u64;
            let index = match target {
                HexTarget::First(column) => (column as u64).min(last_index),
                HexTarget::Last(column) => last_index / width * width + (column as u64).min(last_index % width),
                HexTarget::At(_) => last_index,
            };
            target = HexTarget::At(Address { offset: query.at.offset + index, ..query.at });
        } else {
            return;
        }
        self.navigate_hex(query, target, window, cx);
    }

    fn move_hex(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(grid) = self.hex_grid() else { return false };
        let selected = self.hex.selected.and_then(|at| locate(grid, at));
        let (row, col) = selected.unwrap_or((0, 0));
        let width = grid.rows.get(row).map_or(0, |row| row.cells.len());
        let last = grid.rows.len().saturating_sub(1);
        let to_page = |panel: &mut Self, forward, target, allow_gap, window: &mut Window, cx: &mut Context<Self>| {
            panel.page_hex(forward, target, allow_gap, window, cx);
            true
        };
        let (row, col) = match key {
            "pageup" => return to_page(self, false, HexTarget::First(col), true, window, cx),
            "pagedown" => return to_page(self, true, HexTarget::First(col), true, window, cx),
            _ if width == 0 => return false,
            "left" if col > 0 => (row, col - 1),
            "left" if row > 0 => (row - 1, HEX_ROW_BYTES - 1),
            "left" => return to_page(self, false, HexTarget::Last(HEX_ROW_BYTES - 1), false, window, cx),
            "right" if col + 1 < width => (row, col + 1),
            "right" if row < last => (row + 1, 0),
            "right" => return to_page(self, true, HexTarget::First(0), false, window, cx),
            "up" if row > 0 => (row - 1, col),
            "up" => return to_page(self, false, HexTarget::Last(col), false, window, cx),
            "down" if row < last => (row + 1, col),
            "down" => return to_page(self, true, HexTarget::First(col), false, window, cx),
            "home" => (row, 0),
            "end" => (row, width - 1),
            _ => return false,
        };
        let item = &grid.rows[row];
        if let Ok(at) = item.at.advance(col.min(item.cells.len() - 1) as u64) {
            self.select_hex_byte(at, true, window, cx);
        }
        true
    }
}

#[derive(Clone, Copy)]
struct Geometry {
    glyph: Pixels,
    digits: usize,
    address: Pixels,
    line: Pixels,
    height: Pixels,
    width: Pixels,
    narrow: bool,
}

impl Geometry {
    fn new(glyph: Pixels, largest: Address, viewport: Pixels) -> Self {
        let line = px(LINE_HEIGHT);
        let digits = if largest.space == Space::File && largest.offset <= u32::MAX.into() { 8 } else { 16 };
        let columns = match largest.space { Space::Other(id) => digits.max(id.to_string().len() + 7), _ => digits };
        let address = glyph * columns as f32;
        let full = address + glyph * 73. + Scrollbar::width();
        let narrow = viewport > px(0.) && viewport < full;
        let width = if narrow { (glyph * 28.4).max(address + glyph) + Scrollbar::width() } else { full };
        Self { glyph, digits, address, line, height: if narrow { line * 3. } else { line }, width, narrow }
    }

    fn pair(self) -> Pixels {
        if self.narrow { self.glyph * 2.4 } else { self.glyph * 3. }
    }

    fn inset(self) -> Pixels {
        if self.narrow { self.glyph * 0.2 } else { self.glyph }
    }

    fn group_gap(self, column: usize) -> Pixels {
        if self.narrow && column % 8 == 4 { self.glyph * 0.45 } else { px(0.) }
    }

    fn row_width(self) -> Pixels {
        self.width - Scrollbar::width()
    }
}

impl AnalysisPanel {
    pub(super) fn hex_view(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let weak = view.downgrade();
        let family = cx.theme().mono_font_family.clone();
        let font_size = cx.theme().mono_font_size;
        let text = window.text_system();
        let font = text.resolve_font(&font(family.clone()));
        let glyph = text.advance(font, font_size, '0').map_or(font_size, |width| width.width).ceil();
        let viewport = self.hex.viewport.width;
        let largest = self.hex_grid().and_then(|grid| grid.rows.last())
            .and_then(|row| row.at.advance((row.cells.len() - 1) as u64).ok()).unwrap_or(self.query().at);
        let geometry = Geometry::new(glyph, largest, viewport);
        let rows = self.hex_grid().map_or(0, |grid| grid.rows.len());
        let column = self.hex.selected.and_then(|at| self.hex_grid().and_then(|grid| locate(grid, at)))
            .map(|(_, column)| column);
        let sizes = Rc::new(vec![size(geometry.row_width(), geometry.height); rows]);
        let scroll = self.hex.scroll.clone();
        let table = v_flex().id("hex-grid").w(geometry.width).h_full().flex_shrink_0().min_h_0()
            .role(Role::Grid).aria_label("Image bytes").aria_column_count(HEX_ROW_BYTES)
            .aria_row_count(rows).test_support().track_focus(&self.hex.focus).tab_index(0).key_context("Hex")
            .on_key_down(move |event, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let used = weak.update(cx, |panel, cx| panel.move_hex(&event.keystroke.key, window, cx)).unwrap_or(false);
                if used {
                    cx.stop_propagation();
                }
            })
            .font_family(family).text_size(font_size).line_height(geometry.line)
            .child(v_flex().flex_shrink_0().text_color(cx.theme().muted_foreground)
                .border_b_1().border_color(cx.theme().border)
                .child(hex_header(geometry, self.query().at.space, column, cx.theme().accent_foreground,
                    cx.theme().muted_foreground.opacity(0.38))))
            .child(div().relative().flex_1().min_h_0().w_full().child(v_virtual_list(view.clone(), "hex-rows", sizes,
                move |panel, indices, window, cx| {
                let Some(grid) = panel.hex_grid() else { return Vec::new() };
                indices.filter_map(|index| {
                    let row = grid.rows.get(index)?;
                    Some(panel.render_hex_row(row, index, geometry, window, cx))
                }).collect()
            }).track_scroll(&scroll).with_sizing_behavior(ListSizingBehavior::Auto).w(geometry.row_width()).h_full())
                .child(Scrollbar::vertical(&scroll).viewport_from_layout()));
        let weak = view.downgrade();
        let viewport = div().flex_1().min_h_0().w_full().on_children_prepainted(move |bounds, window, cx| {
            let Some(size) = bounds.first().map(|bounds| bounds.size) else { return };
            let Some(view) = weak.upgrade() else { return };
            if view.read(cx).hex.viewport == size && view.read(cx).hex.row_height == geometry.height {
                return;
            }
            window.defer(cx, move |_, cx| view.update(cx, |panel, cx| {
                let height_changed = panel.hex.row_height != geometry.height;
                let top = panel.hex.scroll.logical_scroll_top().0;
                panel.hex.viewport = size;
                panel.hex.row_height = geometry.height;
                if height_changed {
                    let selected = panel.hex.selected.and_then(|at| panel.hex_grid().and_then(|grid| locate(grid, at)));
                    panel.hex.scroll.scroll_to_item(selected.map_or(top, |(row, _)| row), ScrollStrategy::Top);
                }
                cx.notify();
            }));
        });
        self.hex_command_scope(cx).flex_1().min_h_0().min_w_0().w_full()
            .child(self.hex_commands(cx))
            .child(viewport.child(div().id("hex-horizontal").size_full().flex().overflow_x_scroll()
                .lock_scroll_axis().track_scroll(&self.hex.horizontal)
                .child(table).horizontal_scrollbar(&self.hex.horizontal)))
            .child(self.hex_status(cx))
    }

    fn render_hex_row(&self, row: &revers_api::HexRow, index: usize, geometry: Geometry, window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.hex.selected.is_some_and(|at| at.space == row.at.space && at.offset >= row.at.offset
            && at.offset - row.at.offset < row.cells.len() as u64);
        let fg = if active { cx.theme().accent_foreground } else { cx.theme().accent_foreground.opacity(0.72) };
        let address_label = div().w(geometry.address).flex_shrink_0().text_color(fg)
            .child(format!("{:0width$X}", row.at.offset, width = geometry.digits));
        let band = |first: usize, last: usize, ascii: bool| {
            let weak = cx.entity().downgrade();
            h_flex().h(geometry.line).flex_shrink_0().gap_0().children((first..last).map(move |column| {
                let el = h_flex().justify_center().w(if ascii { geometry.glyph } else { geometry.pair() })
                    .ml(if ascii { px(0.) } else { geometry.group_gap(column) })
                    .h(geometry.line).flex_shrink_0();
                let Some(cell) = row.cells.get(column) else { return el.into_any_element() };
                let Ok(at) = row.at.advance(column as u64) else { return el.into_any_element() };
                let character = ascii_char(cell.value);
                let selected = self.hex.selected == Some(at);
                let matched = self.hex_match_contains(at);
                let focus_color = if self.hex.focus.is_focused(window) { cx.theme().ring } else { cx.theme().list_active_border };
                let color = if selected || matched { cx.theme().foreground }
                    else if ascii && cell.value.is_ascii_graphic() { cx.theme().success }
                    else if ascii || cell.value == 0 { cx.theme().muted_foreground.opacity(0.65) }
                    else { cx.theme().foreground };
                let key = index * HEX_ROW_BYTES + column;
                let weak = weak.clone();
                let el = el.id((if ascii { "hex-ascii" } else { "hex-byte" }, key)).cursor_pointer().text_color(color)
                    .when(matched, |el| el.bg(cx.theme().selection.opacity(0.65)))
                    .when(selected, |el| el.bg(cx.theme().selection).border_b_1().border_color(focus_color))
                    .when(!ascii, |el| {
                        let ascii_name = match cell.value {
                            b' ' => "space".to_owned(),
                            b'!'..=b'~' => format!("ASCII {character}"),
                            _ => "non-printing".to_owned(),
                        };
                        el.role(Role::GridCell).aria_column_index(column + 1).aria_selected(selected)
                            .aria_label(format!("{} {:02X}, {ascii_name}, {}", format_address(at), cell.value,
                                if cell.file_offset.is_some() { "file-backed" } else { "mapped zero" }))
                            .when(selected && self.hex.focus.is_focused(window), |el| el.aria_active_descendant())
                    }).test_support().on_click(move |event, window, cx| {
                        let _ = weak.update(cx, |panel, cx| {
                            panel.select_hex_byte(at, true, window, cx);
                            if event.click_count() == 2 && panel.patch_address() == Some(at) {
                                panel.open_hex_edit(window, cx);
                            }
                        });
                    });
                el.child(if ascii { character.to_string() } else { format!("{:02X}", cell.value) }).into_any_element()
            }))
        };
        let el = v_flex().id(("hex-row", index)).role(Role::Row).aria_row_index(index + 1)
            .h(geometry.height).w(geometry.row_width()).px(geometry.inset())
            .when(active, |el| el.bg(cx.theme().selection.opacity(0.22)));
        let guide = cx.theme().muted_foreground.opacity(0.38);
        if geometry.narrow {
            el.child(h_flex().h(geometry.line).child(address_label))
                .child(h_flex().gap(geometry.glyph * 0.3).child(band(0, 8, false))
                    .child(hex_divider(geometry, guide, band(0, 8, true))))
                .child(h_flex().gap(geometry.glyph * 0.3).child(band(8, 16, false))
                    .child(hex_divider(geometry, guide, band(8, 16, true))))
        } else {
            el.child(h_flex().h(geometry.line).gap(geometry.glyph).child(address_label)
                .child(hex_divider(geometry, guide, band(0, 8, false)))
                .child(hex_divider(geometry, guide, band(8, 16, false)))
                .child(hex_divider(geometry, guide, band(0, 16, true))))
        }
    }

    fn hex_status(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let grid = self.hex_grid();
        let previous = grid.is_some_and(|grid| self.query().skip > 0 || grid.before.is_some());
        let next = self.report.as_ref().is_some_and(|report| report.next.is_some())
            || grid.is_some_and(|grid| grid.after_gap.is_some());
        let previous_gap = self.query().skip == 0 && grid.and_then(|grid| grid.before)
            .is_some_and(|range| range.last.advance(1).ok() != Some(self.query().at));
        let next_gap = grid.is_some_and(|grid| grid.after_gap.is_some());
        let previous_label = if previous_gap { "Previous mapped range" } else { "Previous" };
        let next_label = if next_gap { "Next mapped range" } else { "Next" };
        let status = grid.and_then(|grid| match grid.stop {
            HexStop::More => None,
            HexStop::FileEnd(at) => Some(format!("End of image · {}", format_address(at))),
            HexStop::Unmapped(at) => Some(format!("Unmapped · {}", format_address(at))),
            HexStop::Unbacked(at) => Some(format!("No original byte · {}", format_address(at))),
            HexStop::AddressLimit => Some("End of address space".into()),
        });
        h_flex().flex_wrap().justify_between().gap_1().flex_shrink_0()
            .child(h_flex().gap_1()
                .child(action(&view, "page-previous", previous_label, previous && self.ready(), |panel, window, cx| {
                    panel.page_hex(false, HexTarget::First(0), true, window, cx);
                }).ghost())
                .child(action(&view, "page-next", next_label, next && self.ready(), |panel, window, cx| {
                    panel.page_hex(true, HexTarget::First(0), true, window, cx);
                }).ghost()))
            .when_some(self.hex.selected.and_then(|at| {
                let grid = grid?;
                let (row, column) = locate(grid, at)?;
                Some((at, grid.rows[row].cells[column].value))
            }), |el, (at, value)| el.child(Label::new(format!(
                "Selected {} · {:02X} · {} decimal", format_address(at), value, value)).text_sm()))
            .when_some(status, |el, status| el.child(div().text_sm().text_color(cx.theme().muted_foreground).child(status)))
    }
}

fn ascii_char(byte: u8) -> char {
    if (b' '..=b'~').contains(&byte) { char::from(byte) } else { '.' }
}

fn hex_divider(geometry: Geometry, color: Hsla, content: impl IntoElement) -> impl IntoElement {
    let padding = geometry.glyph * if geometry.narrow { 0.15 } else { 0.5 };
    div().h(geometry.line).flex_shrink_0().border_l_1().border_color(color).pl(padding).child(content)
}

fn hex_header(geometry: Geometry, space: Space, selected: Option<usize>, foreground: Hsla, guide: Hsla) -> impl IntoElement {
    let columns = |first: usize, last: usize| {
        h_flex().h(geometry.line).children((first..last).map(|column| {
            h_flex().w(geometry.pair()).ml(geometry.group_gap(column)).justify_center()
                .when(selected == Some(column), |el| el.text_color(foreground).font_weight(FontWeight::SEMIBOLD))
                .child(format!("{column:02X}"))
        }))
    };
    let space = match space { Space::File => "File".into(), Space::Virtual => "VA".into(),
        Space::Other(id) => format!("Space({id})") };
    let address = div().w(geometry.address).flex_shrink_0().child(space);
    let header = v_flex().id("hex-header").px(geometry.inset()).test_support();
    if geometry.narrow {
        header.child(h_flex().h(geometry.line).child(address))
            .child(h_flex().gap(geometry.glyph * 0.3).child(columns(0, 8)).child(hex_divider(geometry, guide, "ASCII")))
            .child(h_flex().gap(geometry.glyph * 0.3).child(columns(8, 16)).child(hex_divider(geometry, guide, "ASCII")))
    } else {
        header.child(h_flex().h(geometry.line).gap(geometry.glyph).child(address)
            .child(hex_divider(geometry, guide, columns(0, 8)))
            .child(hex_divider(geometry, guide, columns(8, 16)))
            .child(hex_divider(geometry, guide, "ASCII")))
    }
}

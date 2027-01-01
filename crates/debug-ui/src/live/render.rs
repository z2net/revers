use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;

use super::*;

impl DebugPanel {
    pub(crate) fn live_controls(&self, cx: &mut Context<Self>) -> Div {
        v_flex().gap_1()
            .child(h_flex().child(Button::new("live-memory").ghost().xsmall().label("Live Memory")
                .selected(self.live.expanded).track_focus(&self.live.toggle_focus)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.live.expanded = !this.live.expanded;
                    if !this.live.expanded {
                        this.live.toggle_focus.focus(window, cx);
                    }
                    cx.notify();
                }))))
            .when(self.live.expanded, |panel| {
                let stop = self.current_live_stop();
                let job = self.live.job.as_ref();
                let busy = job.is_some();
                let ready = stop.is_ok() && !busy;
                let pc = stop.is_ok() && self.session.as_ref().and_then(Session::active_stop).and_then(|stop| stop.active_frame())
                    .and_then(|frame| frame.instruction_pointer_reference.as_ref()).is_some();
                panel.child(h_flex().gap_1().flex_wrap()
                    .child(v_flex().min_w(px(174.)).child(div().text_sm().child("Runtime address"))
                        .child(Input::new(&self.live.address).id("live-memory-address").small()
                            .aria_label("Live runtime address").disabled(busy)))
                    .child(v_flex().w(px(112.)).child(div().text_sm().child("Length in bytes"))
                        .child(Input::new(&self.live.length).id("live-memory-length").small()
                            .aria_label("Live range length").disabled(busy)))
                    .child(h_flex().self_end().gap_1().flex_wrap()
                        .child(Button::new("live-memory-pc").ghost().xsmall().label("Use Current PC").disabled(!pc || busy)
                            .on_click(cx.listener(|this, _, window, cx| this.use_live_pc(window, cx))))
                        .child(Button::new("live-memory-browse").ghost().xsmall().label("Browse").disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| this.browse_live(cx))))))
                    .when_some(self.live.view.as_ref(), |panel, (view, block, _)| panel.child(self.live_page(*view, block, ready, cx)))
                    .child(self.search_controls(ready, cx))
                    .when_some(job, |panel, job| panel.child(h_flex().gap_1().flex_wrap()
                        .child(div().text_sm().child(job.progress.map_or("Reading memory…".into(), progress_text)))
                        .child(Button::new("cancel-live-memory").ghost().xsmall().label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_live("Live memory operation canceled", cx))))))
                    .when_some(self.live.results.as_ref(), |panel, set| {
                        panel.child(self.live_result_view(set, stop.as_ref().ok().copied(), ready, cx))
                    })
                    .when_some(stop.err(), |panel, error| panel.child(
                        div().text_sm().text_color(cx.theme().muted_foreground).child(error.to_string())))
                    .when(!self.live.status.is_empty(), |panel| {
                        panel.child(div().id("live-memory-status").role(Role::Status).test_support()
                            .aria_label(self.live.status.clone()).text_sm().child(self.live.status.clone()))
                    })
            })
    }

    fn live_page(&self, view: View, block: &LiveBlock, ready: bool, cx: &mut Context<Self>) -> Div {
        let summary = format!("{:#x} · {} bytes read · {} unreadable · {} not returned",
            block.range.start(), block.bytes.len(), block.unreadable_in_range(), block.omitted());
        let panel = v_flex().gap_1()
            .child(h_flex().gap_1().flex_wrap()
                .children([("live-previous-page", "Previous", false), ("live-next-page", "Next", true)]
                    .into_iter().map(|(id, label, forward)| {
                        let destination = view.adjacent(forward);
                        Button::new(id).ghost().xsmall().label(label).disabled(!ready || destination.is_none())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(view) = destination { this.show_live_view(view, cx); }
                            }))
                    }))
                .child(div().id("live-memory-page-summary").role(Role::Status).test_support()
                    .aria_label(summary.clone()).text_sm().child(summary)));
        let mono = cx.theme().mono_font_family.clone();
        let muted = cx.theme().muted_foreground;
        panel.child(div().id("live-memory-page").test_support().w_full().min_w_0().child(
            div().w_full().min_w_0().overflow_x_scrollbar()
                .child(v_flex().font_family(mono).whitespace_nowrap().text_size(cx.theme().mono_font_size)
                    .children((0..block.range.length() as usize).step_by(LIVE_ROW_BYTES).map(|row| {
                        h_flex().gap_1().h(px(ROW_HEIGHT))
                            .child(div().text_color(muted).child(format!("{:#018x}", block.range.start() + row as u64)))
                            .children((row..(row + LIVE_ROW_BYTES).min(block.range.length() as usize)).map(|column| {
                                let address = block.range.start() + column as u64;
                                let value = block.bytes.get(column);
                                let hit = view.highlight.is_some_and(|range| address >= range.start()
                                    && u128::from(address) < range.end_exclusive());
                                div().when(value.is_none(), |el| el.text_color(muted))
                                    .when(hit, |el| el.bg(cx.theme().selection))
                                    .child(value.map_or("??".into(), |byte| format!("{byte:02X}")))
                            }))
                    })))))
    }

    fn search_controls(&self, ready: bool, cx: &mut Context<Self>) -> Div {
        v_flex().gap_1()
            .child(h_flex().gap_1().flex_wrap()
                .children([LiveFormat::Hex, LiveFormat::Utf8, LiveFormat::U8, LiveFormat::U16, LiveFormat::U32, LiveFormat::U64]
                    .into_iter().enumerate().map(|(index, format)| {
                        Button::new(("live-search-format", index)).ghost().xsmall().label(format.label())
                            .selected(self.live.format == format).disabled(self.live.job.is_some())
                            .on_click(cx.listener(move |this, _, _, cx| { this.live.format = format; cx.notify(); }))
                    })))
            .child(h_flex().gap_1().flex_wrap()
                .child(div().flex_1().min_w(px(160.)).child(Input::new(&self.live.query).id("live-search-value").small()
                    .aria_label("Memory search value").disabled(self.live.job.is_some())))
                .child(Button::new("find-live-memory").ghost().xsmall().label("Find").disabled(!ready)
                    .on_click(cx.listener(|this, _, _, cx| this.find_live(cx)))))
            .child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Many matches can use significant temporary disk space."))
    }

    fn live_result_view(&self, results: &Results, stop: Option<LiveStop>, ready: bool, cx: &mut Context<Self>) -> Div {
        let set = &results.set;
        let refine = ready && stop.is_some_and(|stop| stop.can_refine(set.stop));
        let can_open = ready && stop.is_some_and(|stop| stop.same_session(set.stop));
        let page_rows = self.live.rows_per_page() as u64;
        let next = results.first + results.rows.len() as u64;
        let prior = results.first.saturating_sub(page_rows);
        v_flex().gap_1()
            .child(h_flex().gap_1().flex_wrap()
                .children([(Compare::Equal, "Equal to Value"), (Compare::Changed, "Changed"), (Compare::Unchanged, "Unchanged")]
                    .into_iter().enumerate().map(|(index, (compare, label))| {
                        Button::new(("live-refine-mode", index)).ghost().xsmall().label(label).selected(self.live.compare == compare)
                            .on_click(cx.listener(move |this, _, _, cx| { this.live.compare = compare; cx.notify(); }))
                    }))
                .child(Button::new("refine-live-memory").ghost().xsmall().label("Refine").disabled(!refine)
                    .on_click(cx.listener(|this, _, _, cx| this.refine_live(cx)))))
            .when(!refine && stop.is_some_and(|stop| stop.number == set.stop.number), |panel| panel
                .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Continue and stop again to refine.")))
            .child(div().id("live-memory-results").role(Role::Status).test_support()
                .aria_label(progress_text(set.progress)).text_sm()
                .child(format!("{} · Stop {} · {:#x} · {} bytes · {}",
                    set.format.label(), set.stop.number, set.range.start(), set.range.length(), progress_text(set.progress))))
            .child(div().w_full().min_w_0().overflow_x_scrollbar().child(v_flex().whitespace_nowrap()
                .children(results.rows.iter().enumerate().map(|(index, row)| {
                let address = row.address;
                let current = set.format.display(&row.current, set.width);
                let values = row.previous.as_ref().map_or_else(|| current.clone(), |previous|
                    format!("{} → {current}", set.format.display(previous, set.width)));
                let record = results.first + index as u64;
                h_flex().gap_1()
                    .child(Button::new(("live-memory-hit", index)).ghost().xsmall()
                        .label(format!("{address:#x}    {values}")).justify_start().disabled(!can_open)
                        .on_click(cx.listener(move |this, _, _, cx| this.goto_live_match(address, cx))))
                    .when(set.width > LIVE_ROW_BYTES, |row| row
                        .child(Button::new(("live-memory-value", index)).ghost().xsmall().label("Value Bytes")
                            .disabled(results.pending)
                            .on_click(cx.listener(move |this, _, _, cx| this.result_value_page(record, 0, cx)))))
            }))))
            .when_some(results.detail.as_ref(), |panel, detail| panel
                .child(self.live_value_view(results, detail, cx)))
            .when(results.first != 0 || next < set.progress.matches, |panel| panel
                .child(h_flex().gap_1()
                    .child(Button::new("live-results-previous").ghost().xsmall().label("Previous Results")
                        .disabled(results.pending || results.first == 0).on_click(cx.listener(move |this, _, _, cx| {
                            this.result_page(prior, cx);
                        })))
                    .child(Button::new("live-results-next").ghost().xsmall().label("Next Results")
                        .disabled(results.pending || next >= set.progress.matches).on_click(cx.listener(move |this, _, _, cx| {
                            this.result_page(next, cx);
                        })))))
    }

    fn live_value_view(&self, results: &Results, detail: &LiveValuePage, cx: &mut Context<Self>) -> Div {
        let index = detail.index;
        let offset = detail.offset;
        let next = offset + detail.value.current.len();
        let byte_text = |bytes: &[u8]| LiveFormat::Hex.display(bytes, bytes.len());
        v_flex().gap_1()
            .child(div().text_sm().child(format!("{:#x} · Value bytes {}–{} of {}",
                detail.value.address, offset + 1, next, results.set.width)))
            .child(div().w_full().min_w_0().overflow_x_scrollbar().child(v_flex().whitespace_nowrap()
                .when_some(detail.value.previous.as_deref(), |panel, value| panel
                    .child(div().text_sm().child(format!("Previous: {}", byte_text(value)))))
                .child(div().text_sm().child(format!("Current: {}", byte_text(&detail.value.current))))))
            .child(h_flex().gap_1()
                .child(Button::new("live-value-previous").ghost().xsmall().label("Previous Value Bytes")
                    .disabled(results.pending || offset == 0).on_click(cx.listener(move |this, _, _, cx| {
                        this.result_value_page(index, offset.saturating_sub(LIVE_ROW_BYTES), cx);
                    })))
                .child(Button::new("live-value-next").ghost().xsmall().label("Next Value Bytes")
                    .disabled(results.pending || next == results.set.width).on_click(cx.listener(move |this, _, _, cx| {
                        this.result_value_page(index, next, cx);
                    }))))
    }
}

fn progress_text(progress: LiveProgress) -> String {
    if progress.refining {
        format!("{} of {} candidates checked · {} matches · {} unavailable",
            progress.examined, progress.total, progress.matches, progress.unavailable)
    } else {
        format!("{} of {} bytes examined · {} read · {} unreadable · {} not returned · {} matches",
            progress.examined, progress.total, progress.read, progress.unreadable, progress.omitted, progress.matches)
    }
}

use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_api::{Address, BytePattern, ByteSearchDirection, ByteSearchHit, ByteSearchLayer, Space, Version};

use crate::{AnalysisPanel, action, navigation::format_address};

use super::commands::Mode;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Scope {
    version: Version,
    space: Space,
    original: bool,
}

struct SearchTask {
    cancel: Arc<AtomicBool>,
    _delivery: Task<()>,
}

impl Drop for SearchTask {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(super) struct Find {
    field: Entity<InputState>,
    text: bool,
    scope: Option<Scope>,
    hit: Option<ByteSearchHit>,
    task: Option<SearchTask>,
}

impl Find {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AnalysisPanel>) -> Self {
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("Hex pairs or UTF-8 text"));
        cx.subscribe_in(&field, window, |panel, _, event, window, cx| {
            match event {
                InputEvent::Change => panel.invalidate_hex_find(cx),
                InputEvent::PressEnter { secondary: false, shift } if panel.hex.commands.mode == Some(Mode::Find) => {
                    let direction = if *shift { ByteSearchDirection::Previous } else { ByteSearchDirection::Next };
                    panel.start_hex_find(direction, window, cx);
                }
                _ => {}
            }
        }).detach();
        Self { field, text: false, scope: None, hit: None, task: None }
    }
}

impl AnalysisPanel {
    fn hex_find_scope(&self) -> Option<Scope> {
        let original = match self.query().kind.as_str() {
            "hex" => false,
            "original" => true,
            _ => return None,
        };
        Some(Scope { version: self.version()?, space: self.query().at.space, original })
    }

    pub(crate) fn sync_hex_context(&mut self) {
        let scope = self.hex_find_scope();
        if scope.is_none() {
            self.hex.commands.mode = None;
            self.hex.commands.message = None;
        }
        if scope != self.hex.find.scope {
            self.hex.find.hit = None;
            self.invalidate_inline_hex_preview();
            self.cancel_hex_search();
            if self.hex.commands.mode == Some(Mode::Find) {
                self.hex.commands.message = None;
            }
        }
        self.hex.find.scope = scope;
    }

    pub(crate) fn cancel_hex_search(&mut self) {
        self.hex.find.task = None;
    }

    pub(in crate::hex) fn reset_hex_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.invalidate_hex_find(cx);
        self.hex.find.scope = None;
        self.hex.find.text = false;
        self.hex.find.field.update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn invalidate_hex_find(&mut self, cx: &mut Context<Self>) {
        self.cancel_hex_search();
        self.hex.find.hit = None;
        if self.hex.commands.mode == Some(Mode::Find) {
            self.hex.commands.message = None;
        }
        cx.notify();
    }

    pub(in crate::hex) fn select_hex_find_format(&mut self, text: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.hex.find.text != text {
            self.hex.find.text = text;
            self.invalidate_hex_find(cx);
        }
        self.open_hex_find(window, cx);
    }

    pub(in crate::hex) fn open_hex_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ready() {
            self.show_hex_mode(Mode::Find, cx);
            self.hex.find.field.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    pub(in crate::hex) fn repeat_hex_find(&mut self, direction: ByteSearchDirection, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.hex.find.field.read(cx).value().is_empty() {
            self.open_hex_find(window, cx);
        } else {
            self.show_hex_mode(Mode::Find, cx);
            self.start_hex_find(direction, window, cx);
        }
    }

    fn start_hex_find(&mut self, direction: ByteSearchDirection, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() || self.hex.find.task.is_some() {
            return;
        }
        self.sync_hex_context();
        let Some(scope) = self.hex.find.scope else { return };
        let Some(document) = &self.document else { return };
        let input = self.hex.find.field.read(cx).value();
        let pattern = if self.hex.find.text { BytePattern::utf8(input.as_str()) } else { BytePattern::hex(input.as_str()) };
        let pattern = match pattern {
            Ok(pattern) => pattern,
            Err(error) => {
                self.hex.commands.message = Some(format!("{error:#}"));
                cx.notify();
                return;
            }
        };
        let layer = if scope.original { ByteSearchLayer::Original } else { ByteSearchLayer::Working };
        let snapshot = document.byte_search_snapshot(scope.space, layer);
        let from = self.hex.find.hit.as_ref().map(|hit| hit.address.offset);
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        let worker_cancel = cancel.clone();
        let work = cx.background_spawn(async move { snapshot.find(&pattern, from, direction, &worker_cancel) });
        let delivery = cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.ready() || this.hex_find_scope() != Some(scope) || this.hex.commands.mode != Some(Mode::Find)
                    || this.hex.find.task.as_ref().is_none_or(|task| !Arc::ptr_eq(&task.cancel, &token))
                {
                    return;
                }
                this.hex.find.task = None;
                match result {
                    Ok(Some(hit)) => {
                        let at = hit.address;
                        this.hex.find.hit = Some(hit);
                        let count = this.hex.page_size(window);
                        this.navigate_hex_command(at, hit.len, count, window, cx);
                    }
                    Ok(None) => {
                        this.hex.find.hit = None;
                        this.hex.commands.message = Some("No matches".into());
                    }
                    Err(error) => this.hex.commands.message = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        });
        self.hex.commands.message = None;
        self.hex.find.task = Some(SearchTask { cancel, _delivery: delivery });
        cx.notify();
    }

    pub(in crate::hex) fn hex_match_contains(&self, at: Address) -> bool {
        self.hex.commands.mode == Some(Mode::Find) && self.hex.find.hit.as_ref().is_some_and(|hit| {
            at.space == hit.address.space && at.offset.checked_sub(hit.address.offset)
                .is_some_and(|delta| delta < hit.len as u64)
        })
    }

    pub(in crate::hex) fn hex_find_form(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let find = &self.hex.find;
        let enabled = self.ready();
        let searching = find.task.is_some();
        let layer = if self.query().kind == "original" { "Original" } else { "Working" };
        let space = match self.query().at.space {
            Space::File => "File".into(),
            Space::Virtual => "VA".into(),
            Space::Other(id) => format!("Space({id})"),
        };
        let status = if searching {
            Some("Searching…".into())
        } else {
            find.hit.as_ref().map(|hit| format!("Match at {} · {} bytes{}",
                format_address(hit.address), hit.len, if hit.wrapped { " · Wrapped" } else { "" }))
        };
        v_flex().gap_1().min_w_0()
            .child(div().key_context("HexFindInput").child(Input::new(&find.field).id("hex-find-input").small()
                .aria_label(if find.text { "Find UTF-8 text" } else { "Find hex bytes" })))
            .child(h_flex().gap_1().flex_wrap()
                .child(action(&view, "hex-find-format-hex", "Hex", enabled,
                    |panel, window, cx| panel.select_hex_find_format(false, window, cx)).ghost().selected(!find.text))
                .child(action(&view, "hex-find-format-text", "Text", enabled,
                    |panel, window, cx| panel.select_hex_find_format(true, window, cx)).ghost().selected(find.text))
                .child(action(&view, "hex-find-previous", "Previous match", enabled && !searching,
                    |panel, window, cx| panel.start_hex_find(ByteSearchDirection::Previous, window, cx)).ghost())
                .child(action(&view, "hex-find-next", "Next match", enabled && !searching,
                    |panel, window, cx| panel.start_hex_find(ByteSearchDirection::Next, window, cx)).ghost()))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(format!("{layer} · {space}{}",
                if find.text { "" } else { " · ?? matches any byte" })))
            .when_some(status, |el, status| el.child(div().text_sm().child(status)))
    }
}

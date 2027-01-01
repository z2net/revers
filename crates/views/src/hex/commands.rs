use anyhow::{Context as _, Result, ensure};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, Search};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_api::{Address, ByteSearchDirection};

use crate::{AnalysisPanel, action};

use super::{is_hex, locate};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Find,
    Offset,
    Edit,
}

pub(super) struct Commands {
    pub(super) mode: Option<Mode>,
    pub(super) message: Option<String>,
    offset: Entity<InputState>,
}

impl Commands {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AnalysisPanel>) -> Self {
        let offset = cx.new(|cx| InputState::new(window, cx).placeholder("Decimal or 0x hex"));
        cx.subscribe_in(&offset, window, |panel, _, event, window, cx| {
            if panel.hex.commands.mode == Some(Mode::Offset) {
                match event {
                    InputEvent::PressEnter { secondary: false, shift: false } => panel.go_hex_offset(window, cx),
                    InputEvent::Change => {
                        panel.hex.commands.message = None;
                        cx.notify();
                    }
                    _ => {}
                }
            }
        }).detach();
        Self { mode: None, message: None, offset }
    }
}

fn offset(text: &str, base: Option<u64>) -> Result<u64> {
    let text = text.trim();
    let sign = text.chars().next().filter(|c| matches!(c, '+' | '-'));
    let digits = if sign.is_some() { &text[1..] } else { text };
    let hex = digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X"));
    let valid = hex.map_or_else(|| !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit()),
        |hex| !hex.is_empty() && hex.bytes().all(|c| c.is_ascii_hexdigit()));
    ensure!(valid, "Enter a decimal number or 0x hex. Use + or - for a relative offset.");
    let magnitude = u64::from_str_radix(hex.unwrap_or(digits), if hex.is_some() { 16 } else { 10 })
        .context("File offset exceeds the 64-bit range")?;
    let Some(sign) = sign else { return Ok(magnitude) };
    let base = base.context("Select a file-backed byte for relative offsets")?;
    let target = if sign == '+' { base.checked_add(magnitude) } else { base.checked_sub(magnitude) };
    target.context("Relative file offset is out of range")
}

impl AnalysisPanel {
    pub(in crate::hex) fn show_hex_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.hex.commands.mode != Some(mode) {
            self.cancel_hex_search();
            self.hex.commands.mode = Some(mode);
            self.hex.commands.message = None;
        }
        cx.notify();
    }

    fn open_hex_offset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ready() {
            self.show_hex_mode(Mode::Offset, cx);
            self.hex.commands.offset.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn close_hex_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_hex_search();
        self.hex.commands.mode = None;
        self.hex.commands.message = None;
        self.hex.focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn reset_hex_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hex.commands.mode = None;
        self.hex.commands.message = None;
        self.hex.commands.offset.update(cx, |input, cx| input.set_value("", window, cx));
        self.reset_hex_find(window, cx);
        self.clear_inline_hex_edit(window, cx);
    }

    fn selected_hex_file_offset(&self) -> Option<u64> {
        let grid = self.hex_grid()?;
        let (row, column) = locate(grid, self.hex.selected?)?;
        grid.rows[row].cells[column].file_offset
    }

    fn go_hex_offset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() || !is_hex(&self.query().kind) {
            return;
        }
        let input = self.hex.commands.offset.read(cx).value();
        let result = offset(input.as_str(), self.selected_hex_file_offset()).map(Address::file).and_then(|at| {
            ensure!(self.document.as_ref().is_some_and(|doc| doc.contains_mapped(at)),
                "File offset is outside the current image");
            Ok(at)
        });
        match result {
            Ok(at) => {
                self.close_hex_mode(window, cx);
                self.navigate_hex_command(at, 1, self.query().count, window, cx);
            }
            Err(error) => {
                self.hex.commands.message = Some(format!("{error:#}"));
                cx.notify();
            }
        }
    }

    pub(in crate::hex) fn hex_command_scope(&self, cx: &Context<Self>) -> Div {
        let escape = cx.entity().downgrade();
        let search = escape.clone();
        let keys = escape.clone();
        v_flex()
            .capture_action(move |_: &Escape, window, cx| {
                let used = escape.update(cx, |panel, cx| {
                    if panel.hex.commands.mode.is_some() {
                        panel.close_hex_mode(window, cx);
                        return true;
                    }
                    false
                }).unwrap_or(false);
                if used {
                    cx.stop_propagation();
                }
            })
            .capture_action(move |_: &Search, window, cx| {
                let used = search.update(cx, |panel, cx| {
                    if panel.ready() {
                        panel.open_hex_find(window, cx);
                        return true;
                    }
                    false
                }).unwrap_or(false);
                if used {
                    cx.stop_propagation();
                }
            })
            .on_key_down(move |event, window, cx| {
                let key = &event.keystroke;
                let mods = key.modifiers;
                if mods.alt || mods.platform || mods.function {
                    return;
                }
                let used = keys.update(cx, |panel, cx| {
                    match (key.key.as_str(), mods.control, mods.shift) {
                        ("f", true, false) if panel.ready() => panel.open_hex_find(window, cx),
                        ("g", true, false) if panel.ready() => panel.open_hex_offset(window, cx),
                        ("f2", false, false) if panel.hex.focus.is_focused(window) && panel.can_open_hex_edit() =>
                            panel.open_hex_edit(window, cx),
                        ("f3", false, shift) if panel.ready() && (panel.hex.focus.is_focused(window)
                            || panel.hex.commands.mode == Some(Mode::Find)) =>
                        {
                            let direction = if shift { ByteSearchDirection::Previous } else { ByteSearchDirection::Next };
                            panel.repeat_hex_find(direction, window, cx);
                        }
                        ("escape", false, false) if panel.hex.commands.mode.is_some() => panel.close_hex_mode(window, cx),
                        _ => return false,
                    }
                    true
                }).unwrap_or(false);
                if used {
                    cx.stop_propagation();
                }
            })
    }

    pub(in crate::hex) fn hex_commands(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let mode = self.hex.commands.mode;
        v_flex().flex_shrink_0().min_w_0().gap_1().pb_1().border_b_1().border_color(cx.theme().border)
            .child(h_flex().flex_wrap().gap_1()
                .child(action(&view, "hex-find", "Find", self.ready(), Self::open_hex_find).ghost())
                .child(action(&view, "hex-offset", "Go to offset", self.ready(), Self::open_hex_offset).ghost())
                .child(action(&view, "hex-edit", "Edit", self.can_open_hex_edit(), Self::open_hex_edit).ghost())
                .when(mode.is_some(), |row| row.child(
                    action(&view, "hex-close-command", "Close", true, Self::close_hex_mode).ghost())))
            .when(mode == Some(Mode::Find), |el| el.child(self.hex_find_form(cx)))
            .when(mode == Some(Mode::Offset), |el| el.child(self.hex_offset_form(cx)))
            .when(mode == Some(Mode::Edit), |el| el.child(self.hex_edit_form(cx)))
            .when_some(self.hex.commands.message.clone(), |el, message| {
                el.child(div().text_sm().text_color(cx.theme().muted_foreground).child(message))
            })
    }

    fn hex_offset_form(&self, cx: &Context<Self>) -> impl IntoElement {
        let help = self.selected_hex_file_offset().map_or_else(
            || "Use + or - from a selected file-backed byte".to_owned(),
            |base| format!("Use + or - from File:{base:#x}"));
        v_flex().gap_1().min_w_0()
            .child(h_flex().gap_1().min_w_0().child(div().flex_1().min_w_0().child(
                Input::new(&self.hex.commands.offset).id("hex-offset-input").small().aria_label("File offset")))
                .child(action(&cx.entity(), "hex-go-offset", "Go", self.ready(), Self::go_hex_offset).ghost()))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(help))
    }
}

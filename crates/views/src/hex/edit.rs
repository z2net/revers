use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_api::{Address, Change, HEX_ROW_BYTES};

use crate::{AnalysisPanel, action, edits::{PatchDraft, PatchEditor, hex}, navigation::format_address};

use super::{commands::Mode, locate};

pub(super) struct InlineEdit {
    field: Entity<InputState>,
    target: Option<Address>,
    preview: Option<PatchDraft>,
    dirty: bool,
}

impl InlineEdit {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AnalysisPanel>) -> Self {
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("Replacement bytes (hex)"));
        cx.subscribe_in(&field, window, |panel, input, event, window, cx| {
            match event {
                InputEvent::Change => {
                    panel.hex.edit.dirty = !input.read(cx).value().trim().is_empty();
                    panel.invalidate_inline_hex_preview();
                    if panel.hex.commands.mode == Some(Mode::Edit) {
                        panel.hex.commands.message = None;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { secondary: false, shift: false }
                    if panel.hex.commands.mode == Some(Mode::Edit) =>
                {
                    panel.preview_inline_hex(window, cx);
                }
                _ => {}
            }
        }).detach();
        Self { field, target: None, preview: None, dirty: false }
    }
}

impl AnalysisPanel {
    pub(crate) fn hex_edit_dirty(&self) -> bool {
        self.hex.edit.dirty
    }

    pub(crate) fn invalidate_inline_hex_preview(&mut self) {
        self.hex.edit.preview = None;
    }

    pub(in crate::hex) fn sync_inline_hex_target(&mut self) {
        let target = self.patch_address();
        if self.hex.edit.target != target {
            self.invalidate_inline_hex_preview();
            if self.hex.commands.mode == Some(Mode::Edit) {
                self.hex.commands.message = None;
                if !self.hex.edit.dirty {
                    self.hex.edit.target = target;
                }
            }
        }
    }

    pub(in crate::hex) fn can_open_hex_edit(&self) -> bool {
        self.ready() && (self.hex.edit.dirty || self.patch_address().is_some())
    }

    pub(in crate::hex) fn open_hex_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_open_hex_edit() {
            return;
        }
        if !self.hex.edit.dirty {
            self.hex.edit.target = self.patch_address();
        }
        self.show_hex_mode(Mode::Edit, cx);
        self.hex.edit.field.update(cx, |input, cx| input.focus(window, cx));
    }

    pub(crate) fn clear_inline_hex_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.invalidate_inline_hex_preview();
        self.hex.edit.dirty = false;
        self.hex.edit.field.update(cx, |input, cx| input.set_value("", window, cx));
        self.hex.edit.target = self.patch_address().filter(|_| self.hex.commands.mode == Some(Mode::Edit));
        if self.hex.commands.mode == Some(Mode::Edit) {
            self.hex.commands.message = None;
        }
        cx.notify();
    }

    pub(in crate::hex) fn preview_inline_hex(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        self.invalidate_inline_hex_preview();
        let Some(document) = &self.document else { return };
        let Some(at) = self.hex.edit.target.filter(|&target| self.patch_address() == Some(target)) else {
            self.hex.commands.message = Some("Select the draft's file-backed byte in Working Bytes".into());
            cx.notify();
            return;
        };
        let replacement = self.hex.edit.field.read(cx).value();
        match PatchDraft::new(document, at, replacement.as_str()) {
            Ok(draft) => {
                self.hex.edit.preview = Some(draft);
                self.hex.commands.message = None;
            }
            Err(error) => self.hex.commands.message = Some(format!("{error:#}")),
        }
        cx.notify();
    }

    fn apply_inline_hex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let (Some(draft), Some(version), Some(at)) = (&self.hex.edit.preview, self.version(), self.patch_address())
        else { return };
        let input = self.hex.edit.field.read(cx).value();
        match draft.change(version, at, input.as_str()) {
            Ok(change) => self.write(version, change, PatchEditor::Hex, window, cx),
            Err(error) => {
                self.hex.commands.message = Some(format!("{error:#}"));
                cx.notify();
            }
        }
    }

    pub(in crate::hex) fn hex_edit_form(&self, cx: &Context<Self>) -> impl IntoElement {
        let edit = &self.hex.edit;
        let ready = self.ready();
        let patchable = ready && edit.target.is_some() && edit.target == self.patch_address();
        let view = cx.entity();
        let target = edit.target.map(|at| {
            let value = self.hex_grid().and_then(|grid| {
                let (row, column) = locate(grid, at)?;
                Some(grid.rows[row].cells[column].value)
            }).filter(|_| self.query().kind == "hex");
            let address = format_address(at);
            value.map_or_else(|| format!("Edit at {address}"), |byte| format!("Edit at {address} · {byte:02X}"))
        });
        let preview = edit.preview.as_ref().map(|draft| {
            let length = draft.prior.len();
            let visible = length.min(HEX_ROW_BYTES);
            let suffix = if length > visible { " …" } else { "" };
            format!("{length} bytes · {}{suffix} → {}{suffix}",
                hex(&draft.prior[..visible]), hex(&draft.replacement[..visible]))
        });
        v_flex().gap_1().min_w_0()
            .when_some(target, |el, target| {
                el.child(div().text_sm().text_color(cx.theme().muted_foreground).child(target))
            })
            .when(ready && edit.dirty && !patchable, |el| {
                el.child(div().text_sm().text_color(cx.theme().muted_foreground)
                    .child("Select the draft's byte in Working Bytes or clear the draft to edit another byte."))
            })
            .child(div().key_context("HexEditInput").child(Input::new(&edit.field).id("hex-edit-input").small()
                .aria_label("Replacement bytes (hex)").disabled(!ready)))
            .child(h_flex().flex_wrap().gap_1()
                .child(action(&view, "hex-preview", "Preview", patchable && edit.dirty, Self::preview_inline_hex).ghost())
                .child(action(&view, "hex-apply", "Apply", patchable && preview.is_some(), Self::apply_inline_hex))
                .child(action(&view, "hex-clear", "Clear", ready && edit.dirty, Self::clear_inline_hex_edit).ghost())
                .child(action(&view, "hex-undo", "Undo", ready, |p, w, cx| p.change(Change::Undo, w, cx)).ghost())
                .child(action(&view, "hex-redo", "Redo", ready, |p, w, cx| p.change(Change::Redo, w, cx)).ghost())
                .child(action(&view, "hex-export-working", "Export working bytes", self.can_export_working(),
                    Self::export_working).ghost()))
            .when_some(preview, |el, preview| el.child(div().text_sm().child(preview)))
    }
}

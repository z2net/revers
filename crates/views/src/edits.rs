use anyhow::{Result, ensure};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::label::Label;
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_api::{Address, Change, Document, Note, PROJECTION_REPORT, Space, Version, parse_bytes};
use uuid::Uuid;

use crate::{AnalysisPanel, action, navigation::format_address};

struct Annotation {
    version: Version,
    at: u64,
    original: Note,
}

pub(crate) struct PatchDraft {
    version: Version,
    at: Address,
    pub(crate) prior: Vec<u8>,
    pub(crate) replacement: Vec<u8>,
}

impl PatchDraft {
    pub(crate) fn new(document: &Document, at: Address, input: &str) -> Result<Self> {
        let replacement = parse_bytes(input)?;
        let prior = document.working_bytes_for_patch(at, replacement.len())?;
        Ok(Self { version: document.version(), at, prior, replacement })
    }

    pub(crate) fn change(&self, version: Version, at: Address, input: &str) -> Result<Change> {
        ensure!(self.version == version, "Revision conflict. Preview the patch again.");
        ensure!(self.at == at, "The selected address changed. Preview the patch again.");
        ensure!(parse_bytes(input)? == self.replacement, "The replacement changed. Preview the patch again.");
        Ok(Change::Patch(self.at, self.replacement.clone()))
    }
}

#[derive(Clone, Copy)]
pub(crate) enum PatchEditor {
    Edits,
    Hex,
}

pub(super) struct EditState {
    annotation: Option<Annotation>,
    name: Entity<InputState>,
    comment: Entity<TextareaState>,
    type_name: Entity<InputState>,
    bookmark: bool,
    patch: Entity<InputState>,
    preview: Option<PatchDraft>,
    pub drafts: bool,
}

impl EditState {
    pub fn new(window: &mut Window, cx: &mut Context<AnalysisPanel>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        let comment = cx.new(|cx| TextareaState::new(window, cx).placeholder("Notes").auto_grow(2, 6));
        let type_name = cx.new(|cx| InputState::new(window, cx).placeholder("Type"));
        let patch = cx.new(|cx| InputState::new(window, cx).placeholder("Replacement bytes (hex)"));
        for field in [&name, &type_name, &patch] {
            cx.subscribe(field, |panel, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    panel.update_drafts(cx);
                }
            }).detach();
        }
        cx.subscribe(&comment, |panel, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                panel.update_drafts(cx);
            }
        }).detach();
        Self { annotation: None, name, comment, type_name, bookmark: false, patch, preview: None, drafts: false }
    }

    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<AnalysisPanel>) {
        self.annotation = None;
        self.preview = None;
        self.drafts = false;
        self.set_note(&Note::default(), window, cx);
        self.patch.update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn set_note(&mut self, note: &Note, window: &mut Window, cx: &mut Context<AnalysisPanel>) {
        self.name.update(cx, |input, cx| input.set_value(note.name.clone(), window, cx));
        self.comment.update(cx, |input, cx| input.set_value(note.comment.clone(), window, cx));
        self.type_name.update(cx, |input, cx| input.set_value(note.type_name.clone(), window, cx));
        self.bookmark = note.bookmark;
    }

    fn note(&self, cx: &App) -> Note {
        Note {
            name: self.name.read(cx).value().to_string(),
            comment: self.comment.read(cx).value().to_string(),
            type_name: self.type_name.read(cx).value().to_string(),
            bookmark: self.bookmark,
        }
    }
}

impl AnalysisPanel {
    fn update_drafts(&mut self, cx: &mut Context<Self>) {
        self.edits.drafts = !self.edits.patch.read(cx).value().trim().is_empty()
            || self.edits.annotation.as_ref().is_some_and(|draft| draft.original != self.edits.note(cx));
        cx.notify();
    }

    pub(super) fn load_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = &self.document else { return };
        let Some(at) = self.edit_address() else { return };
        if at.space != Space::Virtual {
            return;
        }
        let note = document.note(at.offset);
        self.edits.set_note(&note, window, cx);
        self.edits.annotation = Some(Annotation { version: document.version(), at: at.offset, original: note });
        self.update_drafts(cx);
    }

    pub(super) fn sync_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.edits.annotation.as_ref().is_some_and(|draft| draft.original != self.edits.note(cx)) {
            return;
        }
        if self.edit_address().is_some_and(|at| at.space == Space::Virtual) {
            self.load_annotation(window, cx);
        } else {
            self.edits.annotation = None;
            self.edits.set_note(&Note::default(), window, cx);
            self.update_drafts(cx);
        }
    }

    fn apply_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.edits.annotation else { return };
        self.write(draft.version, Change::Annotate(draft.at, self.edits.note(cx)), PatchEditor::Edits, window, cx);
    }

    pub(super) fn preview_patch(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let Some(document) = &self.document else { return };
        let Some(at) = self.patch_address() else {
            self.fail("Select a file-backed byte in Working Bytes to preview a patch", cx);
            return;
        };
        let input = self.edits.patch.read(cx).value();
        match PatchDraft::new(document, at, input.as_str()) {
            Ok(draft) => {
                self.edits.preview = Some(draft);
                self.error = None;
                cx.notify();
            }
            Err(error) => self.fail(format!("{error:#}"), cx),
        }
    }

    fn apply_patch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(draft), Some(version)) = (&self.edits.preview, self.version()) else { return };
        let Some(at) = self.patch_address() else {
            self.fail("Select the file-backed working byte again before applying the patch", cx);
            return;
        };
        let input = self.edits.patch.read(cx).value();
        match draft.change(version, at, input.as_str()) {
            Ok(change) => self.write(version, change, PatchEditor::Edits, window, cx),
            Err(error) => self.fail(format!("{error:#}"), cx),
        }
    }

    fn clear_patch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edits.preview = None;
        self.edits.patch.update(cx, |input, cx| input.set_value("", window, cx));
        self.update_drafts(cx);
    }

    pub(crate) fn change(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(version) = self.version() {
            self.write(version, change, PatchEditor::Edits, window, cx);
        }
    }

    pub(super) fn save_and_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_open.is_some() && !self.has_edit_drafts() {
            self.change(Change::Save, window, cx);
        }
    }

    pub(crate) fn write(&mut self, base: Version, change: Change, editor: PatchEditor, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.opening.is_some() || (self.pending_open.is_some() && change != Change::Save) {
            return;
        }
        let Some(mut document) = self.document.take() else { return };
        let path = document.path().to_path_buf();
        let pending_report = self.request.take().is_some();
        self.cancel_hex_search();
        self.generation = self.generation.wrapping_add(1);
        self.status = if change == Change::Save { "Saving…" } else { "Applying edit…" }.into();
        self.error = None;
        let task = cx.background_spawn(async move {
            let result = document.apply(Uuid::new_v4(), base, change.clone());
            (document, change, result)
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let (document, change, result) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.writing = None;
                this.document = Some(document);
                this.status.clear();
                match result {
                    Ok(version) => {
                        match change {
                            Change::Annotate(_, ref note) => {
                                if let Some(draft) = this.edits.annotation.as_mut() {
                                    draft.original = note.clone();
                                    draft.version = version;
                                }
                                this.update_drafts(cx);
                            }
                            Change::Patch(_, _) => match editor {
                                PatchEditor::Edits => this.clear_patch(window, cx),
                                PatchEditor::Hex => this.clear_inline_hex_edit(window, cx),
                            },
                            Change::Save if this.pending_open.is_some() => {
                                this.discard_and_open(window, cx);
                                return;
                            }
                            _ => {}
                        }
                        if version != base {
                            this.invalidate_inline_hex_preview();
                            this.sync_hex_context();
                            this.sync_annotation(window, cx);
                        }
                        if pending_report || version != base {
                            this.refresh(window, cx);
                        }
                        this.status = if change == Change::Save { "Saved" } else { "Edit applied" }.into();
                    }
                    Err(error) => {
                        if pending_report {
                            this.refresh(window, cx);
                        }
                        this.fail(format!("{error:#}"), cx);
                    }
                }
                cx.notify();
            });
        });
        self.writing = Some((path, task));
        cx.notify();
    }
}

pub struct AnalysisEdits {
    analysis: Entity<AnalysisPanel>,
    observation: Option<Subscription>,
}

impl AnalysisEdits {
    pub fn new(analysis: Entity<AnalysisPanel>) -> Self {
        Self { analysis, observation: None }
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(" ")
}

impl Render for AnalysisEdits {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.observation.is_none() {
            self.observation = Some(cx.observe(&self.analysis, |_, _, cx| cx.notify()));
        }
        let view = &self.analysis;
        let weak = view.downgrade();
        let panel = view.read(cx);
        let ready = panel.ready();
        let patchable = ready && panel.query().kind != PROJECTION_REPORT && panel.patch_address().is_some();
        let edits = &panel.edits;
        let editable = ready && edits.annotation.is_some();
        v_flex().id("analysis-edits").size_full().p_2().gap_2().overflow_y_scroll()
            .child(h_flex().gap_1().flex_wrap()
                .child(action(view, "undo-edit", "Undo", ready, |p, w, cx| p.change(Change::Undo, w, cx)))
                .child(action(view, "redo-edit", "Redo", ready, |p, w, cx| p.change(Change::Redo, w, cx)))
                .child(action(view, "save-edits", "Save", ready, |p, w, cx| p.change(Change::Save, w, cx))))
            .child(action(view, "read-annotation", "Load Annotation at Address",
                ready && panel.edit_address().is_some_and(|at| at.space == Space::Virtual), AnalysisPanel::load_annotation))
            .when_some(edits.annotation.as_ref(), |el, draft| {
                el.child(Label::new(format!("Annotation at {}", format_address(Address::va(draft.at)))))
            })
            .child(Input::new(&edits.name).small().disabled(!editable).aria_label("Rename"))
            .child(Textarea::new(&edits.comment).small().disabled(!editable).aria_label("Notes"))
            .child(Input::new(&edits.type_name).small().disabled(!editable).aria_label("Type"))
            .child(Checkbox::new("annotation-bookmark").label("Bookmark").checked(edits.bookmark)
                .disabled(!editable).on_click(move |checked, _, cx| {
                    let _ = weak.update(cx, |panel, cx| {
                        panel.edits.bookmark = *checked;
                        panel.update_drafts(cx);
                    });
                }))
            .child(action(view, "apply-annotation", "Apply Annotation", editable, AnalysisPanel::apply_annotation))
            .when_some(panel.patch_address(), |el, at| el.child(Label::new(format!("Patch at {}", format_address(at)))))
            .child(Input::new(&edits.patch).small().disabled(!patchable).aria_label("Replacement bytes"))
            .child(h_flex().gap_1().flex_wrap()
                .child(action(view, "preview-patch", "Preview Patch", patchable, AnalysisPanel::preview_patch))
                .child(action(view, "clear-patch", "Clear Patch", ready, AnalysisPanel::clear_patch)))
            .when_some(edits.preview.as_ref(), |el, draft| {
                el.child(Label::new(format!("{} · Revision {}", format_address(draft.at), draft.version.revision)))
                    .child(Label::new(format!("Working  {}", hex(&draft.prior))))
                    .child(Label::new(format!("Replace  {}", hex(&draft.replacement))))
                    .child(action(view, "apply-patch", "Apply Patch", patchable, AnalysisPanel::apply_patch))
            })
            .when_some(panel.error.clone(), |el, error| el.child(Alert::error("edit-error", error)))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use revers_api::Source;

    use super::*;

    #[::core::prelude::v1::test]
    fn patch_preview_rejects_moved_input_and_revision_after_undo() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("original.bin");
        fs::write(&path, [0x90, 0xc3]).unwrap();
        let mut document = Document::open(&path,
            Some(Source::Raw { language: "x86:LE:64:default".into(), base: 0x1000 })).unwrap();
        let at = Address::va(0x1000);
        let draft = PatchDraft::new(&document, at, "CC").unwrap();
        assert_eq!(draft.prior, [0x90]);
        assert!(PatchDraft::new(&document, Address::file(1), "90 90").is_err());
        assert!(draft.change(document.version(), Address::file(at.offset), "CC").is_err());
        assert!(draft.change(document.version(), at, "90").is_err());
        let change = draft.change(document.version(), at, "CC").unwrap();
        document.apply(Uuid::new_v4(), document.version(), change).unwrap();
        let replacement = PatchDraft::new(&document, at, "90").unwrap();
        assert_eq!(replacement.prior, [0xcc]);
        document.apply(Uuid::new_v4(), document.version(), Change::Undo).unwrap();
        assert!(draft.change(document.version(), at, "CC").is_err());
        document.apply(Uuid::new_v4(), document.version(), Change::Redo).unwrap();
        document.apply(Uuid::new_v4(), document.version(), Change::Save).unwrap();
        assert!(!document.dirty());
        assert_eq!(fs::read(&path).unwrap(), [0x90, 0xc3]);
        let reopened = Document::open(&path, None).unwrap();
        assert_eq!(reopened.working_bytes_for_patch(at, 1).unwrap(), [0xcc]);
        fs::write(&path, [0x90, 0x90]).unwrap();
        assert!(document.apply(Uuid::new_v4(), document.version(), Change::Save).is_err());
    }
}

use std::cell::Cell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use anyhow::{Context as _, Result, ensure};
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{EditorState, Input, InputState, Rope, RopeExt};
use gpui_kit::component::{Sizable, WindowExt, v_flex};
use gpui_kit::*;
use lsp_types::{
    CompletionItem, CompletionResponse, CompletionTextEdit, DocumentChangeOperation, DocumentChanges, InsertTextFormat,
    InsertTextMode,
    OneOf, PrepareRenameResponse, TextEdit, WorkspaceEdit,
};
use serde_json::{Value, json};

use super::super::Sources;
use super::documents::{self, Encoding};
use super::results::{ApplyResults, Row, location_label, show_rows};
use super::{Operation, Target};

struct RenameFile {
    uri: String,
    version: Option<i32>,
    edits: Vec<TextEdit>,
}

impl Sources {
    pub(super) fn show_completion(
        &mut self, target: Target, value: Value, window: &mut Window, cx: &mut Context<Self>,
    ) -> serde_json::Result<()> {
        let defaults = value.get("itemDefaults").is_some_and(|defaults| !defaults.is_null());
        let items = match serde_json::from_value::<Option<CompletionResponse>>(value)? {
            Some(CompletionResponse::Array(items)) => items,
            Some(CompletionResponse::List(list)) if !defaults => list.items,
            _ => Vec::new(),
        };
        let count = items.len();
        let items: Vec<_> = items.into_iter().filter(supported_completion).collect();
        if items.is_empty() {
            self.language_status(if count == 0 && !defaults { "No symbol completions at this position." }
                else { "The language server only offered unsupported completions." }, cx);
            return Ok(());
        }
        let detail = (count != items.len()).then(|| format!("{} unsupported suggestions were omitted.", count - items.len()));
        let rows = items.iter().map(|item| Row { label: item.label.clone(), detail: item.detail.clone() }).collect();
        let source = cx.weak_entity();
        show_rows("Complete Symbol", detail, rows, Some(Rc::new(move |index, dialog, window, cx| {
            let Some(item) = items.get(index) else { return };
            let _ = source.update(cx, |this, cx| {
                window.close_dialog_by_id(dialog, cx);
                if let Err(error) = this.apply_completion(&target, item, window, cx) {
                    this.language_status(error.to_string(), cx);
                }
            });
        })), None, window, cx);
        Ok(())
    }

    fn apply_completion(
        &mut self, target: &Target, item: &CompletionItem, window: &mut Window, cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(self.language_target_matches(target, cx), "The source changed. Request completion again.");
        let active = self.language_server.active.as_ref().context("Language server is disconnected")?;
        let tab = &self.tabs[self.active];
        let code = tab.code.clone();
        let text = code.read(cx).text();
        let caret = text.position_to_offset(&target.position);
        let (range, new_text) = match &item.text_edit {
            Some(CompletionTextEdit::Edit(edit)) => (active.encoding.range(text, edit.range)?, edit.new_text.clone()),
            Some(CompletionTextEdit::InsertAndReplace(edit)) => {
                let insert = active.encoding.range(text, edit.insert)?;
                let replace = active.encoding.range(text, edit.replace)?;
                ensure!(insert.start == replace.start && insert.end <= replace.end,
                    "The language server sent an invalid completion range");
                (insert, edit.new_text.clone())
            }
            None => {
                let span = if target.selection.is_empty() {
                    let start = text.word_range(caret).filter(|range| range.contains(&caret) || range.end == caret)
                        .map_or(caret, |range| range.start);
                    start..caret
                } else {
                    target.selection.clone()
                };
                (span, item.insert_text.as_ref().unwrap_or(&item.label).clone())
            }
        };
        let start = text.offset_to_position(range.start);
        let end = text.offset_to_position(range.end);
        ensure!(range.start <= caret && caret <= range.end && start.line == end.line,
            "The completion must edit the active source line at the caret");
        let edit = TextEdit::new(lsp_types::Range::new(start, end), new_text);
        code.update(cx, |state, cx| {
            state.apply_lsp_edits(&vec![edit], window, cx);
            state.focus(window, cx);
        });
        self.update_after_language_edit(&code, cx);
        Ok(())
    }

    pub(super) fn open_rename(
        &mut self, target: Target, prepare: Option<PrepareRenameResponse>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(active) = self.language_server.active.as_ref().filter(|active| !active.stopping) else { return };
        let Some(tab) = self.tabs.get(self.active) else { return };
        let text = tab.code.read(cx).text();
        let word = || text.word_at(text.position_to_offset(&target.position)).to_string();
        let old_name = match prepare {
            Some(PrepareRenameResponse::Range(range)) => active.encoding.range(text, range).ok()
                .map(|range| text.slice(range).to_string()),
            Some(PrepareRenameResponse::RangeWithPlaceholder { range, placeholder }) => {
                active.encoding.range(text, range).ok().map(|_| placeholder)
            }
            Some(PrepareRenameResponse::DefaultBehavior { default_behavior: false }) => None,
            _ => Some(word()),
        };
        let Some(old_name) = old_name else {
            self.language_status("The language server supplied an invalid rename range.", cx);
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("New symbol name").default_value(old_name));
        let source = cx.weak_entity();
        let dialog_id = Rc::new(Cell::new(None));
        let id = dialog_id.clone();
        let field = input.clone();
        let dialog = window.open_dialog(cx, move |dialog, _, _| {
            let field = field.clone();
            let read = field.clone();
            let source = source.clone();
            let target = target.clone();
            let id = id.clone();
            dialog.title("Rename Symbol").child(v_flex().gap_3()
                .child(Input::new(&field).aria_label("New symbol name"))
                .child(Button::new("source-rename-preview").small().label("Preview Rename")
                    .on_click(move |_, window, cx| {
                        let Some(id) = id.get().filter(|&id| window.active_dialog(cx) == Some(id)) else { return };
                        let value = read.read(cx).value();
                        let _ = source.update(cx, |this, cx| {
                            window.close_dialog_by_id(id, cx);
                            this.focus_handle(cx).focus(window, cx);
                            this.request_rename(target.clone(), value.as_ref(), cx);
                        });
                    })))
        });
        dialog_id.set(Some(dialog));
        window.on_next_frame(move |window, cx| {
            if window.active_dialog(cx) == Some(dialog) {
                input.read(cx).focus_handle(cx).focus(window, cx);
            }
        });
    }

    fn request_rename(&mut self, target: Target, name: &str, cx: &mut Context<Self>) {
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            self.language_status("Enter a new symbol name.", cx);
            return;
        }
        self.send_language_request(target, Operation::Rename, "textDocument/rename", json!({"newName": name}), cx);
    }

    pub(super) fn show_rename_preview(
        &mut self, target: Target, versions: BTreeMap<String, i32>, value: Value, window: &mut Window, cx: &mut Context<Self>,
    ) -> serde_json::Result<()> {
        let Some(edit) = serde_json::from_value::<Option<WorkspaceEdit>>(value)? else {
            self.language_status("The language server returned no rename edits.", cx);
            return Ok(());
        };
        if let Err(error) = self.preview_workspace_edit(target, versions, edit, window, cx) {
            self.language_status(error.to_string(), cx);
        }
        Ok(())
    }

    fn preview_workspace_edit(
        &mut self, target: Target, versions: BTreeMap<String, i32>, edit: WorkspaceEdit,
        window: &mut Window, cx: &mut Context<Self>,
    ) -> Result<()> {
        let active = self.language_server.active.as_ref().context("Language server is disconnected")?;
        let root = documents::path(&documents::uri(&active.root)?)?;
        let files = workspace_edits(edit)?;
        ensure!(!files.is_empty(), "The language server returned no rename edits");
        let mut rows = Vec::new();
        let mut all_open = true;
        {
            let current = active.session.documents.borrow();
            for file in &files {
                ensure!(documents::path(&file.uri)?.starts_with(&root), "Rename includes a file outside the selected folder");
                let doc = current.get(&file.uri);
                if let Some(doc) = doc {
                    ensure!(versions.get(&file.uri) == Some(&doc.version)
                        && file.version.is_none_or(|version| version == doc.version), "A rename target changed");
                    checked_spans(&file.edits, active.encoding, &doc.text)?;
                } else {
                    all_open = false;
                }
                for edit in &file.edits {
                    let detail = if let Some(doc) = doc {
                        let range = active.encoding.range(&doc.text, edit.range)?;
                        format!("{} → {}", doc.text.slice(range), edit.new_text)
                    } else {
                        format!("Closed file · Replace with {}", edit.new_text)
                    };
                    rows.push(Row { label: format!("{} · columns {}–{}", location_label(&file.uri, edit.range),
                        u64::from(edit.range.start.character) + 1, u64::from(edit.range.end.character) + 1),
                        detail: Some(detail) });
                }
            }
        }
        ensure!(!rows.is_empty(), "The language server returned no rename edits");
        let all_ready = all_open && self.prepare_rename_edits(&files, &versions, cx).is_ok();
        let source = cx.weak_entity();
        let apply: Option<ApplyResults> = all_ready.then(|| Rc::new(move |dialog: DialogId, window: &mut Window, cx: &mut App| {
            let _ = source.update(cx, |this, cx| {
                window.close_dialog_by_id(dialog, cx);
                match this.apply_rename(&target, &files, &versions, window, cx) {
                    Ok(()) => this.language_status("Rename was applied to Source buffers. Save to write the files.", cx),
                    Err(error) => this.language_status(error.to_string(), cx),
                }
            });
        }) as ApplyResults);
        let detail = if all_ready {
            "Review the proposed changes before applying them to Source buffers."
        } else if all_open {
            "One or more Source buffers cannot be edited. Resolve their state and request rename again."
        } else {
            "Open all listed files in Source and request rename again to apply the entire change."
        };
        show_rows("Preview Rename", Some(detail.into()), rows, None, apply, window, cx);
        Ok(())
    }

    fn prepare_rename_edits(
        &self, files: &[RenameFile], versions: &BTreeMap<String, i32>, cx: &App,
    ) -> Result<Vec<(Entity<EditorState>, TextEdit)>> {
        let active = self.language_server.active.as_ref().filter(|active| !active.stopping)
            .context("Language server is disconnected")?;
        let current = active.session.documents.borrow();
        let mut edits = Vec::new();
        for file in files.iter().filter(|file| !file.edits.is_empty()) {
            let doc = current.get(&file.uri).context("A rename target is closed")?;
            ensure!(versions.get(&file.uri) == Some(&doc.version)
                && file.version.is_none_or(|version| version == doc.version), "A rename target changed");
            let tab = self.tabs.iter().find(|tab| tab.code.entity_id().as_u64() == doc.identity)
                .context("A rename target is closed")?;
            ensure!(tab.conflict.is_none() && tab.saving.is_none(), "A rename target is unavailable for editing");
            let text = tab.code.read(cx).text();
            ensure!(*text == doc.text, "A rename target changed");
            let spans = checked_spans(&file.edits, active.encoding, text)?;
            let first = spans.first().unwrap().0.start;
            let mut end = first;
            let mut replacement = String::new();
            for (range, edit) in spans {
                replacement.push_str(&text.slice(end..range.start).to_string());
                replacement.push_str(&edit.new_text);
                end = range.end;
            }
            let start = text.offset_to_position(first);
            let end = text.offset_to_position(end);
            edits.push((tab.code.clone(), TextEdit::new(lsp_types::Range::new(start, end), replacement)));
        }
        Ok(edits)
    }

    fn apply_rename(
        &mut self, target: &Target, files: &[RenameFile], versions: &BTreeMap<String, i32>,
        window: &mut Window, cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(self.language_target_matches(target, cx), "The original Source buffer changed. Request rename again.");
        let edits = self.prepare_rename_edits(files, versions, cx)?;
        for (code, edit) in edits {
            code.update(cx, |state, cx| state.apply_lsp_edits(&vec![edit], window, cx));
            self.update_after_language_edit(&code, cx);
        }
        Ok(())
    }

    fn update_after_language_edit(&mut self, code: &Entity<EditorState>, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.code == *code) {
            let base = tab.base.as_ref().map_or("", |file| file.text.as_ref());
            tab.dirty = code.read(cx).text() != base;
        }
        self.sync_language_document(code, None, cx);
        cx.notify();
    }
}

fn supported_completion(item: &CompletionItem) -> bool {
    item.insert_text_format.is_none_or(|format| format == InsertTextFormat::PLAIN_TEXT)
        && item.insert_text_mode.is_none_or(|mode| mode == InsertTextMode::AS_IS)
        && item.command.is_none() && item.additional_text_edits.as_ref().is_none_or(Vec::is_empty)
}

fn workspace_edits(edit: WorkspaceEdit) -> Result<Vec<RenameFile>> {
    ensure!(edit.changes.is_none() || edit.document_changes.is_none(), "The rename contains an ambiguous set of edits");
    let mut files = BTreeMap::new();
    if let Some(changes) = edit.changes {
        for (uri, edits) in changes {
            let uri = documents::uri(&documents::path(uri.as_str())?)?;
            ensure!(files.insert(uri.clone(), RenameFile { uri, version: None, edits }).is_none(),
                "The rename repeats a file");
        }
    } else if let Some(changes) = edit.document_changes {
        let entries = match changes {
            DocumentChanges::Edits(edits) => edits,
            DocumentChanges::Operations(ops) => ops.into_iter().map(|op| match op {
                DocumentChangeOperation::Edit(edit) => Ok(edit),
                DocumentChangeOperation::Op(_) => anyhow::bail!("Rename requires creating, renaming or deleting files"),
            }).collect::<Result<Vec<_>>>()?,
        };
        for entry in entries {
            let mut edits = Vec::new();
            for edit_item in entry.edits {
                match edit_item {
                    OneOf::Left(edit) => edits.push(edit),
                    OneOf::Right(edit_item) => {
                        ensure!(edit.change_annotations.as_ref().and_then(|annotations| annotations.get(&edit_item.annotation_id))
                            .is_some_and(|annotation| annotation.needs_confirmation != Some(true)),
                            "Rename requires an unsupported change confirmation");
                        edits.push(edit_item.text_edit);
                    }
                }
            }
            let uri = documents::uri(&documents::path(entry.text_document.uri.as_str())?)?;
            let file = RenameFile { uri: uri.clone(), version: entry.text_document.version, edits };
            ensure!(files.insert(uri, file).is_none(), "The rename repeats a file");
        }
    }
    Ok(files.into_values().filter(|file| !file.edits.is_empty()).collect())
}

fn checked_spans<'a>(
    edits: &'a [TextEdit], encoding: Encoding, text: &Rope,
) -> Result<Vec<(Range<usize>, &'a TextEdit)>> {
    let mut spans = edits.iter().map(|edit| Ok((encoding.range(text, edit.range)?, edit)))
        .collect::<Result<Vec<_>>>()?;
    spans.sort_unstable_by_key(|(range, _)| (range.start, range.end));
    ensure!(spans.windows(2).all(|pair| pair[0].0.end <= pair[1].0.start && pair[0].0.start != pair[1].0.start),
        "Rename edits overlap");
    Ok(spans)
}

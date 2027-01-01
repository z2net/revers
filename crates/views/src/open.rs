use std::path::PathBuf;

use anyhow::{Result, ensure};
use gpui_kit::*;
use revers_api::{Address, Document, OpenSelection, Query, Registry, SelectionRequired, Source, Space};

use crate::{AnalysisAction, AnalysisPanel, display_path, navigation::Navigation, providers::PendingSelection};
use crate::hex::{HexTarget, is_hex};

#[derive(Clone)]
pub(super) struct OpenRequest {
    pub path: PathBuf,
    source: Option<Source>,
    selection: Option<OpenSelection>,
    intent: OpenIntent,
}

#[derive(Clone)]
enum OpenIntent {
    Overview,
    Hex(Option<Address>),
    Debug(u64, String),
}

fn debug_address(document: &Document, offset: u64, digest: &str) -> Result<Address> {
    ensure!(document.original_digest() == digest, "The debugger module refers to different binary content");
    ensure!(!document.has_patches(), "The debugger address requires an unpatched analysis document");
    let address = Address::va(offset);
    ensure!(document.contains_mapped(address), "The debugger address is outside the static memory map");
    Ok(address)
}

impl AnalysisPanel {
    pub fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.request_open(OpenRequest { path, source: None, selection: None, intent: OpenIntent::Overview }, window, cx);
    }

    pub fn open_hex(&mut self, path: PathBuf, at: Option<Address>, window: &mut Window, cx: &mut Context<Self>) {
        self.request_open(OpenRequest { path, source: None, selection: None, intent: OpenIntent::Hex(at) }, window, cx);
    }

    pub fn show_address(&mut self, path: PathBuf, address: u64, digest: String, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_open(OpenRequest { path, source: None, selection: None, intent: OpenIntent::Debug(address, digest) },
            window, cx);
    }

    pub fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pick_with_result(window, cx, |_, _, _| {});
    }

    pub fn pick_with_result(
        &mut self, window: &mut Window, cx: &mut Context<Self>,
        done: impl FnOnce(std::result::Result<bool, String>, &mut Window, &mut App) + 'static,
    ) {
        if self.picker.is_some() || self.writing.is_some() {
            done(Err("Wait for the current picker or edit to finish.".into()), window, cx);
            return;
        }
        let source = if self.raw {
            match self.raw_open.read(cx).source(cx) {
                Ok(source) => Some(source),
                Err(error) => {
                    let error = format!("{error:#}");
                    self.fail(error.clone(), cx);
                    done(Err(error), window, cx);
                    return;
                }
            }
        } else {
            None
        };
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false, prompt: Some("Open a binary".into()),
        });
        self.picker = Some(cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.picker = None;
                let result = match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            if this.writing.is_some() {
                                Err("Wait for the current edit operation to finish.".into())
                            } else {
                                this.request_open(OpenRequest { path, source, selection: None, intent: OpenIntent::Overview },
                                    window, cx);
                                Ok(true)
                            }
                        } else {
                            Ok(false)
                        }
                    }
                    Ok(Err(error)) => {
                        let error = error.to_string();
                        this.fail(error.clone(), cx);
                        Err(error)
                    }
                    _ => Ok(false),
                };
                cx.notify();
                done(result, window, cx);
            });
        }));
        cx.notify();
    }

    fn request_open(&mut self, request: OpenRequest, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            self.fail("Wait for the current binary picker to finish", cx);
            return;
        }
        if self.writing.is_some() {
            self.fail("Wait for the current edit operation to finish", cx);
            return;
        }
        self.opening = None;
        self.pending_open = None;
        self.raw_retry = None;
        self.image_selection = None;
        self.load(request, false, window, cx);
    }

    pub(super) fn discard_and_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(request) = self.pending_open.take() {
            self.load(request, true, window, cx);
        }
    }

    pub(super) fn cancel_open(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.pending_open = None;
        self.raw_retry = None;
        self.image_selection = None;
        self.error = None;
        self.status.clear();
        cx.notify();
    }

    pub(super) fn select_image(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut pending) = self.image_selection.take() else { return };
        let Some(selection) = pending.selection(index) else { return };
        pending.request.selection = Some(selection);
        self.load(pending.request, pending.replace, window, cx);
    }

    pub(super) fn show_raw_retry(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, expanded)) = self.raw_retry.as_mut() {
            *expanded = true;
            cx.notify();
        }
    }

    pub(super) fn retry_raw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((request, true)) = self.raw_retry.as_ref() else { return };
        let mut request = request.clone();
        match self.raw_open.read(cx).source(cx) {
            Ok(source) => request.source = Some(source),
            Err(error) => return self.fail(format!("{error:#}"), cx),
        }
        self.load(request, false, window, cx);
    }

    fn load(&mut self, request: OpenRequest, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_hex_search();
        self.error = None;
        self.status = format!("Opening {}", display_path(&request.path));
        let path = request.path.clone();
        let source = request.source.clone();
        let selection = request.selection.clone();
        let auto_hex = source.is_none() && selection.is_none()
            && matches!(&request.intent, OpenIntent::Hex(at) if at.is_none_or(|at| at.space == Space::File));
        let hex_focus = (matches!(&request.intent, OpenIntent::Hex(_)) && !replace && !self.dirty()
            && window.is_window_active()).then(|| window.focused(cx));
        let current = if matches!(request.intent, OpenIntent::Hex(_)) && source.is_none() && selection.is_none() {
            self.path()
        } else {
            None
        };
        let task = cx.background_spawn(async move {
            if current.is_some_and(|current| path.canonicalize().is_ok_and(|path| path == current)) {
                return Ok(None);
            }
            let registry = Registry::default();
            if auto_hex {
                Document::open_hex(&path, &registry).map(Some)
            } else {
                Document::open_with(&path, source, selection, &registry).map(Some)
            }
        });
        self.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.opening = None;
                this.status.clear();
                let focus_hex = hex_focus.is_some_and(|origin| window.is_window_active() && window.focused(cx) == origin);
                match result {
                    Ok(Some(document)) => {
                        this.finish_open(request, document, replace, window, cx);
                        if focus_hex && this.pending_open.is_none() {
                            this.focus_hex_grid(window, cx);
                        }
                    }
                    Ok(None) => {
                        if let (OpenIntent::Hex(at), Some(document)) = (&request.intent, &this.document) {
                            if focus_hex {
                                this.focus_hex_grid(window, cx);
                            }
                            if at.is_none() && is_hex(&this.query().kind) {
                                if this.request.is_none()
                                    && this.report.as_ref().and_then(|report| report.hex_grid.as_ref()).is_none()
                                {
                                    this.refresh(window, cx);
                                } else {
                                    cx.notify();
                                }
                                return;
                            }
                            let at = at.or(this.hex.selected)
                                .or_else(|| (this.query().kind != "overview").then_some(this.query().at))
                                .unwrap_or_else(|| document.file_start());
                            let query = Query { kind: "hex".into(), at, filter: String::new(),
                                count: this.hex.page_size(window), skip: 0 };
                            this.navigate_hex(query, HexTarget::At(at), window, cx);
                        }
                    }
                    Err(error) => match error.downcast::<SelectionRequired>() {
                        Ok(offer) => {
                            this.image_selection = Some(PendingSelection::new(request, offer, replace));
                            cx.notify();
                        }
                        Err(error) => {
                            let message = format!("Cannot open {}: {error:#}", display_path(&request.path));
                            if !auto_hex && request.source.is_none() && request.selection.is_none()
                                && matches!(request.intent, OpenIntent::Hex(_)) && Document::format_error(&error)
                            {
                                this.raw_retry = Some((request, false));
                            }
                            this.fail(message, cx);
                        }
                    },
                }
            });
        }));
        cx.notify();
    }

    fn finish_open(&mut self, request: OpenRequest, document: Document, replace: bool, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.raw_retry = None;
        let mut start = match &request.intent {
            OpenIntent::Hex(at) => at.unwrap_or_else(|| document.file_start()),
            _ => document.entry(),
        };
        if let OpenIntent::Debug(offset, digest) = &request.intent {
            let current = self.document.as_ref().filter(|current| current.path() == document.path());
            match debug_address(&document, *offset, digest)
                .and_then(|at| current.map_or(Ok(at), |current| debug_address(current, *offset, digest)))
            {
                Ok(at) if current.is_some() => {
                    self.follow(at, window, cx);
                    return;
                }
                Ok(at) => start = at,
                Err(error) => {
                    self.fail(error.to_string(), cx);
                    return;
                }
            }
        }
        if self.dirty() && !replace {
            self.pending_open = Some(request);
            cx.notify();
            return;
        }
        let path = document.path().to_path_buf();
        self.close_projection(window, cx);
        self.projections = Default::default();
        self.pdb_task = None;
        self.document = Some(document);
        let kind = if matches!(request.intent, OpenIntent::Hex(_)) { "hex" } else { "overview" };
        let count = if kind == "hex" { self.hex.page_size(window) } else { self.initial_page_size };
        self.navigation = Navigation::with_kind(start, count, kind);
        if kind == "hex" {
            self.navigation.remember_hex(HexTarget::At(start));
        }
        self.edits.reset(window, cx);
        self.reset_hex_commands(window, cx);
        if matches!(request.intent, OpenIntent::Debug(..)) {
            self.follow(start, window, cx);
        } else {
            self.present_query(window, cx);
        }
        cx.emit(AnalysisAction::Opened(path));
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use revers_api::{Change, Source};
    use uuid::Uuid;

    use super::*;

    fn raw(path: &Path) -> Document {
        fs::write(path, [0x90, 0xc3]).unwrap();
        Document::open(path, Some(Source::Raw { language: "x86:LE:64:default".into(), base: 0x1000 })).unwrap()
    }

    #[::core::prelude::v1::test]
    fn debugger_requires_original_digest_mapping_and_unpatched_document() {
        let directory = tempfile::tempdir().unwrap();
        let mut document = raw(&directory.path().join("sample.bin"));
        let digest = document.original_digest().to_owned();
        assert_eq!(debug_address(&document, 0x1001, &digest).unwrap(), Address::va(0x1001));
        assert!(debug_address(&document, 1, &digest).is_err());
        assert!(debug_address(&document, 0x1000, &digest.to_ascii_uppercase()).is_err());
        document.apply(Uuid::new_v4(), document.version(), Change::Patch(Address::file(0), vec![0xcc])).unwrap();
        assert!(debug_address(&document, 0x1000, &digest).is_err());
    }
}

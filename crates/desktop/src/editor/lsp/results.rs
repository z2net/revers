use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::rc::Rc;

use anyhow::{Context as _, Result, ensure};
use cap_std::fs::Dir;
use gpui_kit::base::actions::{Confirm, SelectDown, SelectFirst, SelectLast, SelectUp};
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::highlighter::Diagnostic;
use gpui_kit::component::input::{Rope, RopeExt};
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::{ActiveTheme, IndexPath, Sizable, WindowExt, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use lsp_types::{
    DiagnosticSeverity, GotoDefinitionResponse, Hover, HoverContents, Location, MarkedString, PrepareRenameResponse,
    PublishDiagnosticsParams,
};
use serde_json::Value;

use crate::source::SourceFile;
use crate::workspace::keymap_actions::MenuCommand;

use super::super::{SourceAction, Sources};
use super::{Operation, Pending, Target, documents, transport::MAX_FRAME_BYTES};

pub(super) struct Row {
    pub(super) label: String,
    pub(super) detail: Option<String>,
}

type SelectRow = Rc<dyn Fn(usize, DialogId, &mut Window, &mut App)>;
pub(super) type ApplyResults = Rc<dyn Fn(DialogId, &mut Window, &mut App)>;
type ResultList = ListState<Rows>;

struct Rows {
    rows: Vec<Row>,
    selected: Option<IndexPath>,
    dialog: Option<DialogId>,
    choose: Option<SelectRow>,
}

impl ListDelegate for Rows {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.rows.len()
    }

    fn render_item(&mut self, index: IndexPath, _: &mut Window, cx: &mut Context<ResultList>) -> Option<ListItem> {
        let row = self.rows.get(index.row)?;
        Some(ListItem::new(index.row).accessibility_label(row.label.clone()).child(
            v_flex().flex_1().min_w_0().child(div().truncate().child(row.label.clone()))
                .when_some(row.detail.clone(), |item, detail| {
                    item.child(div().truncate().text_xs().text_color(cx.theme().muted_foreground).child(detail))
                }),
        ))
    }

    fn set_selected_index(&mut self, index: Option<IndexPath>, _: &mut Window, _: &mut Context<ResultList>) {
        self.selected = index;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ResultList>) {
        if let (Some(choose), Some(index), Some(dialog)) = (&self.choose, self.selected, self.dialog) {
            if window.active_dialog(cx) == Some(dialog) {
                choose(index.row, dialog, window, cx);
            }
        }
    }
}

pub(super) fn show_rows(
    title: &'static str, detail: Option<String>, rows: Vec<Row>, choose: Option<SelectRow>, apply: Option<ApplyResults>,
    window: &mut Window, cx: &mut App,
) -> DialogId {
    let selectable = choose.is_some() && !rows.is_empty();
    let list = cx.new(|cx| ListState::new(Rows { rows, selected: None, dialog: None, choose }, window, cx)
        .searchable(false));
    let state = list.clone();
    let id = Rc::new(std::cell::Cell::new(None));
    let dialog_id = id.clone();
    let dialog = window.open_dialog(cx, move |dialog, window, _| {
        let width = px(720.).min((window.viewport_size().width - px(24.)).max(px(0.)));
        let height = px(440.).min((window.viewport_size().height / 2.).max(px(64.)));
        dialog.width(width).title(title).child(v_flex().gap_3()
            .when_some(detail.clone(), |body, detail| body.child(div().text_sm().child(detail)))
            .child(div().h(height).child(List::new(&state).small()).when(selectable, |list| {
                let mut context = KeyContext::default();
                context.add("LspResults");
                for command in [MenuCommand::Confirm, MenuCommand::Cancel, MenuCommand::SelectNext,
                    MenuCommand::SelectPrevious, MenuCommand::SelectFirst, MenuCommand::SelectLast]
                {
                    context.add(command.context());
                }
                let id = dialog_id.clone();
                let state = state.clone();
                list.key_context(context).on_action(move |command: &MenuCommand, window, cx| {
                    let Some(id) = id.get().filter(|&id| window.active_dialog(cx) == Some(id)) else {
                        cx.propagate();
                        return;
                    };
                    let focus = state.read(cx).focus_handle(cx);
                    if !focus.contains_focused(window, cx) {
                        cx.propagate();
                        return;
                    }
                    let action: &dyn Action = match command {
                        MenuCommand::Confirm => &Confirm { secondary: false },
                        MenuCommand::SelectNext => &SelectDown,
                        MenuCommand::SelectPrevious => &SelectUp,
                        MenuCommand::SelectFirst => &SelectFirst,
                        MenuCommand::SelectLast => &SelectLast,
                        MenuCommand::Cancel => {
                            window.close_dialog_by_id(id, cx);
                            return;
                        }
                        _ => {
                            cx.propagate();
                            return;
                        }
                    };
                    focus.dispatch_action(action, window, cx);
                })
            }))
            .when_some(apply.clone(), |body, apply| {
                let id = dialog_id.clone();
                body.child(Button::new("apply-rename").small().label("Apply to Open Buffers")
                    .on_click(move |_, window, cx| {
                        if let Some(id) = id.get().filter(|&id| window.active_dialog(cx) == Some(id)) {
                            apply(id, window, cx);
                        }
                    }))
            }))
    });
    id.set(Some(dialog));
    list.update(cx, |list, _| list.delegate_mut().dialog = Some(dialog));
    if selectable {
        window.on_next_frame(move |window, cx| {
            if window.active_dialog(cx) == Some(dialog) {
                list.read(cx).focus_handle(cx).focus(window, cx);
            }
        });
    }
    dialog
}

#[derive(Clone)]
struct Destination {
    uri: String,
    range: lsp_types::Range,
    version: Option<i32>,
    clean_required: bool,
}

impl Sources {
    pub(super) fn language_result(&mut self, pending: Pending, value: Value, window: &mut Window, cx: &mut Context<Self>) {
        let target = pending.target;
        if !self.focus.contains_focused(window, cx) {
            return;
        }
        let result = match pending.operation {
            Operation::Definition => serde_json::from_value::<Option<GotoDefinitionResponse>>(value).map(|result| {
                let links: Vec<_> = match result {
                    Some(GotoDefinitionResponse::Scalar(location)) => vec![location],
                    Some(GotoDefinitionResponse::Array(locations)) => locations,
                    Some(GotoDefinitionResponse::Link(links)) => links.into_iter().map(|link| Location {
                        uri: link.target_uri, range: link.target_selection_range,
                    }).collect(),
                    None => Vec::new(),
                };
                self.show_locations("Go to Definition", links, target, pending.versions, true, window, cx);
            }),
            Operation::References => serde_json::from_value::<Option<Vec<Location>>>(value).map(|result| {
                self.show_locations("Find References", result.unwrap_or_default(), target, pending.versions, false, window, cx);
            }),
            Operation::Hover => serde_json::from_value::<Option<Hover>>(value).map(|result| {
                if let Some(hover) = result {
                    let marked = |value| match value {
                        MarkedString::String(text) => text,
                        MarkedString::LanguageString(marked) => marked.value,
                    };
                    let text = match hover.contents {
                        HoverContents::Scalar(value) => marked(value),
                        HoverContents::Array(values) => values.into_iter().map(marked).collect::<Vec<_>>().join("\n\n"),
                        HoverContents::Markup(markup) => markup.value,
                    };
                    window.open_dialog(cx, move |dialog, window, _| {
                        let width = px(680.).min((window.viewport_size().width - px(24.)).max(px(0.)));
                        dialog.width(width).title("Symbol Hover").child(div().id("source-lsp-hover")
                            .max_h(window.viewport_size().height / 2.).overflow_y_scroll().text_sm().child(text.clone()))
                    });
                } else {
                    self.language_status("No language server documentation for this position.", cx);
                }
            }),
            Operation::Complete => {
                #[cfg(all(test, windows))]
                super::tests::record_reply("completion", &target.uri, &value);
                self.show_completion(target, value, window, cx)
            }
            Operation::PrepareRename => serde_json::from_value::<Option<PrepareRenameResponse>>(value).map(|prepare| {
                if let Some(prepare) = prepare {
                    self.open_rename(target, Some(prepare), window, cx);
                } else {
                    self.language_status("The language server cannot rename this symbol.", cx);
                }
            }),
            Operation::Rename => {
                #[cfg(all(test, windows))]
                super::tests::record_reply("rename", &target.uri, &value);
                self.show_rename_preview(target, pending.versions, value, window, cx)
            }
        };
        if result.is_err() {
            self.language_status("The language server returned an invalid response.", cx);
        }
    }

    pub(super) fn language_diagnostics(&mut self, params: PublishDiagnosticsParams, cx: &mut Context<Self>) {
        let Some(active) = self.language_server.active.as_mut() else { return };
        let wire_uri = params.uri.as_str();
        let Ok(path) = documents::path(wire_uri) else { return };
        let Ok(uri) = documents::uri(&path) else { return };
        let current = active.session.documents.borrow();
        let Some(doc) = current.get(&uri) else { return };
        if params.version.is_some_and(|version| version != doc.version) {
            return;
        }
        let Some(tab) = self.tabs.iter().find(|tab| tab.code.entity_id().as_u64() == doc.identity) else { return };
        let versioned = params.version.is_some();
        let text = tab.code.read(cx).text();
        if *text != doc.text {
            return;
        }
        let marks: Vec<_> = if versioned {
            params.diagnostics.iter().filter_map(|diagnostic| {
                let span = active.encoding.range(text, diagnostic.range).ok()?;
                let start = text.offset_to_position(span.start);
                let end = text.offset_to_position(span.end);
                Some(Diagnostic::new(start..end, diagnostic.message.clone())
                    .with_severity(diagnostic.severity.unwrap_or(DiagnosticSeverity::INFORMATION)))
            }).collect()
        } else {
            Vec::new()
        };
        drop(current);
        #[cfg(all(test, windows))]
        super::tests::record_reply("diagnostics", &uri, &serde_json::json!(&params));
        if params.diagnostics.is_empty() {
            active.diagnostics.remove(&uri);
        } else {
            active.diagnostics.insert(uri, params);
        }
        tab.code.update(cx, |state, cx| {
            if let Some(set) = state.diagnostics_mut() {
                set.clear();
                set.extend(marks);
                cx.notify();
            }
        });
        cx.notify();
    }

    pub(super) fn show_language_diagnostics(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.language_server.active.as_ref() else { return };
        let mut rows = Vec::new();
        let mut destinations = Vec::new();
        let documents = active.session.documents.borrow();
        for (uri, params) in &active.diagnostics {
            let Some(document) = documents.get(uri) else { continue };
            for diagnostic in &params.diagnostics {
                let severity = match diagnostic.severity {
                    Some(DiagnosticSeverity::ERROR) => "Error",
                    Some(DiagnosticSeverity::WARNING) => "Warning",
                    Some(DiagnosticSeverity::HINT) => "Hint",
                    _ => "Information",
                };
                let version = if params.version.is_none() { " · version unreported" } else { "" };
                rows.push(Row { label: format!("{severity}{version} · {}", location_label(uri, diagnostic.range)),
                    detail: Some(diagnostic.message.clone()) });
                destinations.push(Destination { uri: uri.clone(), range: diagnostic.range,
                    version: Some(document.version), clean_required: params.version.is_none() });
            }
        }
        drop(documents);
        if rows.is_empty() {
            self.language_status("No diagnostics have been reported for open Source files.", cx);
        } else {
            self.pick_destinations("Language Server Diagnostics", None, rows, destinations, None, window, cx);
        }
    }

    fn show_locations(
        &mut self, title: &'static str, locations: Vec<Location>, target: Target, versions: BTreeMap<String, i32>, jump_one: bool,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(active) = self.language_server.active.as_ref() else { return };
        let root = documents::uri(&active.root).ok().and_then(|uri| documents::path(&uri).ok());
        let count = locations.len();
        let mut destinations: Vec<_> = locations.into_iter().filter_map(|location| {
            let path = documents::path(location.uri.as_str()).ok()?;
            let uri = documents::uri(&path).ok()?;
            if !documents::path(&uri).ok()?.starts_with(root.as_ref()?) {
                return None;
            }
            Some(Destination { version: versions.get(&uri).copied(), uri,
                range: location.range, clean_required: false })
        }).collect();
        let hidden = count - destinations.len();
        if destinations.is_empty() {
            self.language_status(if hidden == 0 { "The language server found no locations."
                } else { "The language server returned locations outside the selected folder." }, cx);
        } else if jump_one && destinations.len() == 1 && hidden == 0 {
            self.jump_to_language_location(destinations.remove(0), Some(target), None, window, cx);
        } else {
            let rows = destinations.iter().map(|dest| Row {
                label: location_label(&dest.uri, dest.range), detail: None,
            }).collect();
            let detail = (hidden != 0).then(|| format!("{hidden} locations outside the selected folder were omitted."));
            self.pick_destinations(title, detail, rows, destinations, Some(target), window, cx);
        }
    }

    fn pick_destinations(
        &self, title: &'static str, detail: Option<String>, rows: Vec<Row>, destinations: Vec<Destination>,
        target: Option<Target>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let source = cx.weak_entity();
        let generation = self.language_server.generation;
        show_rows(title, detail, rows, Some(Rc::new(move |index, dialog, window, cx| {
            let Some(dest) = destinations.get(index) else { return };
            let _ = source.update(cx, |this, cx| {
                if this.language_server.generation == generation {
                    this.jump_to_language_location(dest.clone(), target.clone(), Some(dialog), window, cx);
                }
            });
        })), None, window, cx);
    }

    fn jump_to_language_location(
        &mut self, dest: Destination, target: Option<Target>, dialog: Option<DialogId>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(active) = self.language_server.active.as_mut().filter(|active| {
            !active.stopping && active.navigation.is_none()
        }) else { return };
        let generation = self.language_server.generation;
        let root = active.root.clone();
        let encoding = active.encoding;
        let wire_uri = dest.uri.clone();
        let open = self.tabs.iter().filter_map(|tab| tab.base.as_ref().map(|file| file.path.clone())).collect::<Vec<_>>();
        let read = cx.background_spawn(async move {
            let path = documents::project_file(&root, &wire_uri)?;
            let loaded = if open.contains(&path) { None } else { Some(read_local_source(&root, &path)?) };
            Ok::<_, anyhow::Error>((path, loaded))
        });
        active.navigation = Some(cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(active) = this.language_server.active.as_mut().filter(|active| !active.stopping) else { return };
                active.navigation = None;
                if this.language_server.generation != generation || window.active_dialog(cx) != dialog {
                    return;
                }
                if this.opening.is_some() || target.as_ref().is_some_and(|target| !this.language_target_matches(target, cx)) {
                    this.language_status("The source changed. Request language server results again.", cx);
                    return;
                }
                let active = this.language_server.active.as_ref().unwrap();
                let (path, file) = match result {
                    Ok(result) => result,
                    Err(error) => return this.language_status(error.to_string(), cx),
                };
                if this.analysis_path.as_ref() == Some(&path) {
                    this.language_status("The language server target is open in Analysis.", cx);
                    return;
                }
                let index = this.tabs.iter().position(|tab| tab.base.as_ref().is_some_and(|base| base.path == path));
                let position = (|| {
                    if let Some(index) = index {
                        let tab = &this.tabs[index];
                        ensure!(tab.saving.is_none() && tab.conflict.is_none() && (!dest.clean_required || !tab.dirty),
                            "The target file changed. Refresh language server results.");
                        let docs = active.session.documents.borrow();
                        ensure!(dest.version.is_none_or(|version| docs.get(&dest.uri).is_some_and(|doc| doc.version == version)),
                            "The target version changed. Refresh language server results.");
                        let text = tab.code.read(cx).text();
                        let range = encoding.range(text, dest.range)?;
                        Ok(text.offset_to_position(range.start))
                    } else {
                        ensure!(dest.version.is_none() && !dest.clean_required, "The target Source tab was closed");
                        let text = Rope::from(file.as_ref().context("The target Source tab was closed")?.text.as_ref());
                        let range = encoding.range(&text, dest.range)?;
                        Ok(text.offset_to_position(range.start))
                    }
                })();
                let position = match position {
                    Ok(position) => position,
                    Err(error) => return this.language_status(error.to_string(), cx),
                };
                if let Some(index) = index {
                    this.select(index, None, false, window, cx);
                } else if let Some(file) = file {
                    if this.tabs.iter().any(|tab| tab.saving.as_ref() == Some(&file.path)) {
                        this.language_status("Wait for the language server target to finish saving.", cx);
                        return;
                    }
                    this.insert(Some(file), None, false, window, cx);
                }
                if let Some(dialog) = dialog {
                    window.close_dialog_by_id(dialog, cx);
                }
                let tab = &this.tabs[this.active];
                tab.code.update(cx, |state, cx| state.set_cursor_position(position, window, cx));
                cx.emit(SourceAction::ShowSource);
            });
        }));
    }
}

pub(super) fn location_label(uri: &str, range: lsp_types::Range) -> String {
    let path = documents::path(uri).map_or_else(|_| uri.to_owned(), |path| revers_views::display_path(&path));
    format!("{path}:{}", u64::from(range.start.line) + 1)
}

fn read_local_source(root: &Path, path: &Path) -> Result<SourceFile> {
    let dir = Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
    let mut read = dir.open(path.strip_prefix(root)?)?.take(MAX_FRAME_BYTES as u64 + 1);
    let mut bytes = Vec::new();
    read.read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_FRAME_BYTES && path.canonicalize()? == path, "The language server target changed");
    SourceFile::decode(path.to_owned(), bytes)
}

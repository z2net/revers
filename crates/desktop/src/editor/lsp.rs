mod documents;
mod edits;
mod results;
mod session;
mod transport;
#[cfg(all(test, windows))]
mod tests;

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{EditorState, Position, RopeExt};
use gpui_kit::component::{Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use lsp_types::{HoverProviderCapability, OneOf, PublishDiagnosticsParams, ServerCapabilities};
use serde_json::{Value, json};

use super::Sources;
use crate::settings::BuiltinLanguage;

use documents::{Document, Encoding};
use session::{Config, Event, Request, Session};

#[derive(Clone, Copy)]
pub(crate) enum LanguageServerCommand {
    Connect,
    Stop,
    Diagnostics,
    Definition,
    References,
    Hover,
    Complete,
    Rename,
}

use LanguageServerCommand::*;

impl LanguageServerCommand {
    pub(super) const ALL: [Self; 8] = [Connect, Stop, Diagnostics, Definition, References, Hover, Complete, Rename];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Connect => "Connect Language Server…",
            Stop => "Stop Language Server",
            Diagnostics => "Language Server Diagnostics",
            Definition => "Go to Definition",
            References => "Find References",
            Hover => "Show Symbol Hover",
            Complete => "Complete Symbol",
            Rename => "Rename Symbol…",
        }
    }

    fn supported(self, capabilities: &ServerCapabilities) -> bool {
        match self {
            Connect | Stop | Diagnostics => true,
            Definition => supported(capabilities.definition_provider.as_ref()),
            References => supported(capabilities.references_provider.as_ref()),
            Hover => capabilities.hover_provider.as_ref().is_some_and(|provider| {
                !matches!(provider, HoverProviderCapability::Simple(false))
            }),
            Complete => capabilities.completion_provider.is_some(),
            Rename => supported(capabilities.rename_provider.as_ref()),
        }
    }
}

fn supported<T>(capability: Option<&OneOf<bool, T>>) -> bool {
    capability.is_some_and(|value| !matches!(value, OneOf::Left(false)))
}

#[derive(Default)]
pub(super) struct LanguageServer {
    active: Option<Active>,
    generation: u64,
    picking: bool,
    pub(super) status: Option<String>,
}

struct Active {
    session: Session,
    language: BuiltinLanguage,
    root: PathBuf,
    capabilities: Option<Box<ServerCapabilities>>,
    encoding: Encoding,
    version: i32,
    saved_at: u64,
    diagnostics: BTreeMap<String, PublishDiagnosticsParams>,
    rejected: BTreeMap<String, i32>,
    pending: Option<Pending>,
    navigation: Option<Task<()>>,
    stopping: bool,
}

#[derive(Clone)]
struct Target {
    generation: u64,
    code: EntityId,
    uri: String,
    version: i32,
    position: Position,
    selection: Range<usize>,
}

enum Operation {
    Definition,
    References,
    Hover,
    Complete,
    PrepareRename,
    Rename,
}

struct Pending {
    target: Target,
    operation: Operation,
    versions: BTreeMap<String, i32>,
}

impl Sources {
    pub(crate) fn language_server_command_enabled(&self, command: LanguageServerCommand, cx: &App) -> bool {
        let active = self.language_server.active.as_ref();
        match command {
            Connect => active.is_none() && !self.language_server.picking,
            Stop => active.is_some_and(|active| !active.stopping),
            Diagnostics => active.is_some_and(|active| active.capabilities.is_some() && !active.stopping),
            _ => active.is_some_and(|active| {
                !active.stopping && active.pending.is_none()
                    && active.capabilities.as_ref().is_some_and(|caps| command.supported(caps))
                    && self.language_target(cx).is_some()
            }),
        }
    }

    pub(crate) fn language_server_command(
        &mut self, command: LanguageServerCommand, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if !self.language_server_command_enabled(command, cx) {
            return;
        }
        match command {
            Connect => self.choose_language_server(window, cx),
            Stop => self.stop_language_server(cx),
            Diagnostics => self.show_language_diagnostics(window, cx),
            Definition => self.request_at_caret(Operation::Definition, "textDocument/definition", window, cx),
            References => self.request_at_caret(Operation::References, "textDocument/references", window, cx),
            Hover => self.request_at_caret(Operation::Hover, "textDocument/hover", window, cx),
            Complete => self.request_at_caret(Operation::Complete, "textDocument/completion", window, cx),
            Rename => {
                let active = self.language_server.active.as_ref().unwrap();
                if matches!(active.capabilities.as_ref().and_then(|caps| caps.rename_provider.as_ref()),
                    Some(OneOf::Right(options)) if options.prepare_provider == Some(true))
                {
                    self.request_at_caret(Operation::PrepareRename, "textDocument/prepareRename", window, cx);
                } else if let Some(target) = self.language_target(cx) {
                    self.open_rename(target, None, window, cx);
                }
            }
        }
    }

    fn choose_language_server(&self, window: &mut Window, cx: &mut Context<Self>) {
        let source = cx.weak_entity();
        let languages: Vec<_> = BuiltinLanguage::ALL.into_iter()
            .filter(|&lang| self.languages.is_builtin_enabled(lang)).collect();
        let generation = self.language_server.generation;
        window.open_dialog(cx, move |dialog, _, _| {
            let buttons = languages.iter().map(|&language| {
                let source = source.clone();
                Button::new(language.id()).small().label(language.label()).on_click(move |_, window, cx| {
                    if let Some(id) = window.active_dialog(cx) {
                        window.close_dialog_by_id(id, cx);
                    }
                    let _ = source.update(cx, |this, cx| {
                        if this.language_server.generation == generation {
                            this.pick_language_paths(language, window, cx);
                        }
                    });
                })
            });
            dialog.title("Connect Language Server").child(v_flex().gap_3()
                .child("Choose the language for this session.")
                .child(h_flex().flex_wrap().gap_2().children(buttons)))
        });
    }

    fn pick_language_paths(&mut self, language: BuiltinLanguage, window: &mut Window, cx: &mut Context<Self>) {
        if !self.language_server_command_enabled(Connect, cx) {
            return;
        }
        self.language_server.generation += 1;
        let generation = self.language_server.generation;
        self.language_server.picking = true;
        cx.notify();
        let binary = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false, prompt: Some("Select language server executable".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = async {
                let mut paths = binary.await.ok()?.ok()??;
                let binary = paths.pop()?;
                let root = this.update_in(cx, |owner, _, cx| {
                    (owner.language_server.generation == generation).then(|| cx.prompt_for_paths(PathPromptOptions {
                        files: false, directories: true, multiple: false, prompt: Some("Select language server folder".into()),
                    }))
                }).ok()??;
                let mut paths = root.await.ok()?.ok()??;
                let root = paths.pop()?;
                let validation = this.update_in(cx, |owner, _, cx| {
                    (owner.language_server.generation == generation).then(|| cx.background_spawn(async move {
                        Config::validate(&binary, &root, language.id())
                    }))
                }).ok()??;
                Some(validation.await)
            }.await;
            let prompt = this.update_in(cx, |this, window, cx| {
                if this.language_server.generation != generation {
                    return None;
                }
                let config = match picked {
                    Some(Ok(config)) => config,
                    failed => {
                        this.language_server.picking = false;
                        if let Some(Err(error)) = failed {
                            this.language_status(format!("{error:#}"), cx);
                        }
                        cx.notify();
                        return None;
                    }
                };
                let detail = format!(
                    "{}\nExecutable: {}\nFolder: {}\n\nThis server runs on your computer with your permissions. \
                    It receives unsaved text and may read files or start other programs. Start only if you trust both.",
                    language.label(), revers_views::display_path(&config.server), revers_views::display_path(&config.root),
                );
                let prompt = window.prompt(PromptLevel::Warning, "Trust this language server and folder?",
                    Some(&detail), &["Cancel", "Trust and Start"], cx);
                Some((prompt, config))
            }).ok().flatten();
            if let Some((prompt, config)) = prompt {
                let decision = prompt.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.language_server.generation == generation {
                        this.language_server.picking = false;
                        if matches!(decision, Ok(1)) {
                            this.start_language_server(config, language, window, cx);
                        }
                        cx.notify();
                    }
                });
            }
        }).detach();
    }

    fn start_language_server(
        &mut self, config: Config, language: BuiltinLanguage, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let root = config.root.clone();
        let generation = self.language_server.generation;
        match Session::start(config) {
            Ok((session, events)) => {
                self.language_server.active = Some(Active {
                    session, root, language, capabilities: None, encoding: Encoding::Utf16, version: 0, saved_at: 0,
                    diagnostics: BTreeMap::new(), rejected: BTreeMap::new(), pending: None,
                    navigation: None, stopping: false,
                });
                self.language_status("Starting language server…", cx);
                cx.spawn_in(window, async move |this, cx| {
                    while let Ok(event) = events.recv().await {
                        let done = this.update_in(cx, |this, window, cx| {
                            if this.language_server.generation != generation {
                                return true;
                            }
                            this.language_event(event, window, cx)
                        }).unwrap_or(true);
                        if done {
                            break;
                        }
                    }
                }).detach();
            }
            Err(error) => self.language_status(format!("{error:#}"), cx),
        }
    }

    pub(crate) fn stop_language_server(&mut self, cx: &mut Context<Self>) {
        if self.language_server.picking {
            self.language_server.picking = false;
            self.language_server.generation += 1;
        }
        let Some(active) = self.language_server.active.as_mut() else { return };
        if !active.stopping {
            active.stopping = true;
            active.pending = None;
            active.navigation = None;
            active.diagnostics.clear();
            active.session.stop();
            self.clear_language_marks(cx);
            self.language_status("Stopping language server…", cx);
        }
    }

    fn clear_language_marks(&self, cx: &mut App) {
        for tab in &self.tabs {
            reset_marks(&tab.code, cx);
        }
    }

    fn language_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(active) = self.language_server.active.as_mut() else { return true };
        if let Event::Finished(result) = event {
            let stopping = active.stopping;
            self.language_server.active = None;
            self.clear_language_marks(cx);
            self.language_server.status = match result {
                Ok(()) => None,
                Err(error) if stopping && error == "Stopped before language server initialization" => None,
                Err(error) => Some(format!("Language server: {error}")),
            };
            cx.notify();
            return true;
        }
        if active.stopping {
            return false;
        }
        match event {
            Event::Ready(capabilities, encoding) => {
                active.capabilities = Some(capabilities);
                active.encoding = encoding;
                let text = format!("{} language server · {}", active.language.label(), revers_views::display_path(&active.root));
                self.sync_language_buffers(cx);
                self.language_status(text, cx);
            }
            Event::Diagnostics(params) => self.language_diagnostics(params, cx),
            Event::DocumentRejected(uri, version) => {
                if active.session.documents.borrow().get(&uri).is_some_and(|doc| doc.version == version) {
                    active.rejected.insert(uri, version);
                    self.language_status("Language server cannot synchronize this file size or line ending.", cx);
                }
            }
            Event::Reply(result) => {
                if let Some(pending) = active.pending.take() {
                    cx.notify();
                    if self.language_target_matches(&pending.target, cx) && window.active_dialog(cx).is_none() {
                        match result {
                            Ok(value) => self.language_result(pending, value, window, cx),
                            Err(error) => self.language_status(error, cx),
                        }
                    }
                }
            }
            Event::Finished(_) => unreachable!(),
        }
        false
    }

    fn language_status(&mut self, status: impl Into<String>, cx: &mut Context<Self>) {
        self.language_server.status = Some(status.into());
        cx.notify();
    }

    pub(super) fn sync_language_buffers(&mut self, cx: &mut Context<Self>) {
        let Some(_) = self.language_server.active.as_ref().filter(|active| {
            !active.stopping && active.capabilities.is_some()
        }) else { return };
        let codes: Vec<_> = self.tabs.iter().map(|tab| tab.code.clone()).collect();
        for code in codes {
            self.sync_language_document(&code, None, cx);
        }
    }

    pub(super) fn sync_language_document(
        &mut self, code: &Entity<EditorState>, saved: Option<Arc<str>>, cx: &mut Context<Self>,
    ) {
        let Some(active) = self.language_server.active.as_mut().filter(|active| {
            !active.stopping && active.capabilities.is_some()
        }) else { return };
        let identity = code.entity_id().as_u64();
        let current_uri = self.tabs.iter().find(|tab| tab.code == *code).and_then(|tab| tab.base.as_ref())
            .filter(|file| file.path.starts_with(&active.root) && self.languages.builtin_for(&file.path) == Some(active.language))
            .and_then(|file| documents::uri(&file.path).ok());
        let text = code.read(cx).text();
        let mut clear = false;
        active.session.documents.send_if_modified(|documents| {
            let old = documents.iter().find(|(_, doc)| doc.identity == identity).map(|(uri, _)| uri.clone());
            if let Some(old) = old.filter(|old| Some(old) != current_uri.as_ref()) {
                documents.remove(&old);
                active.diagnostics.remove(&old);
                active.rejected.remove(&old);
                clear = true;
            }
            let Some(uri) = current_uri else { return clear };
            let before = documents.get(&uri);
            let changed = before.is_none_or(|doc| doc.identity != identity || doc.text != *text);
            if !changed && saved.is_none() {
                return clear;
            }
            if changed {
                active.version += 1;
                active.diagnostics.remove(&uri);
                active.rejected.remove(&uri);
                clear = true;
            }
            let version = if changed { active.version } else { before.unwrap().version };
            let save = if let Some(saved) = saved {
                active.saved_at += 1;
                Some((active.saved_at, saved))
            } else {
                before.filter(|doc| doc.identity == identity).and_then(|doc| doc.save.clone())
            };
            documents.insert(uri, Document { identity, version, text: text.clone(), save });
            true
        });
        if clear {
            reset_marks(code, cx);
        }
    }

    pub(super) fn close_language_document(&mut self, code: &Entity<EditorState>) {
        let Some(active) = self.language_server.active.as_mut() else { return };
        active.session.documents.send_if_modified(|documents| {
            let identity = code.entity_id().as_u64();
            let uri = documents.iter().find(|(_, doc)| doc.identity == identity).map(|(uri, _)| uri.clone());
            if let Some(uri) = uri {
                active.diagnostics.remove(&uri);
                active.rejected.remove(&uri);
                documents.remove(&uri);
                true
            } else {
                false
            }
        });
    }

    fn language_target(&self, cx: &App) -> Option<Target> {
        let tab = self.tabs.get(self.active)?;
        let active = self.language_server.active.as_ref().filter(|active| !active.stopping)?;
        let base = tab.base.as_ref()?;
        if self.opening.is_some() || self.closing || self.picking_save || tab.saving.is_some() || tab.conflict.is_some() {
            return None;
        }
        let uri = documents::uri(&base.path).ok()?;
        let snapshot = active.session.documents.borrow();
        let doc = snapshot.get(&uri)?;
        let state = tab.code.read(cx);
        if active.rejected.get(&uri) == Some(&doc.version) || doc.identity != tab.code.entity_id().as_u64()
            || doc.text != *state.text()
        {
            return None;
        }
        Some(Target {
            generation: self.language_server.generation, code: tab.code.entity_id(), uri, version: doc.version,
            position: state.cursor_position(), selection: state.selected_range(),
        })
    }

    fn language_target_matches(&self, expected: &Target, cx: &App) -> bool {
        self.language_target(cx).is_some_and(|target| {
            target.generation == expected.generation && target.code == expected.code && target.uri == expected.uri
                && target.version == expected.version && target.position == expected.position
                && target.selection == expected.selection
        })
    }

    fn request_at_caret(&mut self, operation: Operation, method: &'static str, _: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.language_target(cx) else { return };
        let extra = match operation {
            Operation::References => json!({"context": {"includeDeclaration": true}}),
            Operation::Complete => json!({"context": {"triggerKind": 1}}),
            _ => json!({}),
        };
        self.send_language_request(target, operation, method, extra, cx);
    }

    fn send_language_request(
        &mut self, target: Target, operation: Operation, method: &'static str, mut params: Value, cx: &mut Context<Self>,
    ) {
        if !self.language_target_matches(&target, cx) {
            self.language_status("The source changed. Request language server results again.", cx);
            return;
        }
        let Some(active) = self.language_server.active.as_mut().filter(|active| active.pending.is_none()) else { return };
        let tab = &self.tabs[self.active];
        let text = tab.code.read(cx).text();
        let position = match active.encoding.position(text, text.position_to_offset(&target.position)) {
            Ok(position) => position,
            Err(error) => return self.language_status(error.to_string(), cx),
        };
        params["textDocument"] = json!({"uri": target.uri});
        params["position"] = json!(position);
        let request = Request { method, uri: target.uri.clone(), version: target.version, params };
        if active.session.requests.try_send(request).is_ok() {
            let versions = active.session.documents.borrow().iter().map(|(uri, doc)| (uri.clone(), doc.version)).collect();
            active.pending = Some(Pending { target, operation, versions });
            cx.notify();
        } else {
            self.language_status("Language server is busy or has disconnected.", cx);
        }
    }
}

fn reset_marks(code: &Entity<EditorState>, cx: &mut App) {
    code.update(cx, |state, cx| {
        if let Some(set) = state.diagnostics_mut() {
            set.clear();
            cx.notify();
        }
    });
}

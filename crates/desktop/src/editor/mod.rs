mod editing;
mod files;
pub(crate) mod keymap;
mod lsp;
mod navigation;
mod recent_tabs;
mod render;
mod save;
mod search;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

pub(crate) use editing::EditorCommand;
pub use files::{FileAction, Files};
pub(crate) use lsp::LanguageServerCommand;
pub(crate) use recent_tabs::{RecentTabsAction, RecentTabsLastAction, action as recent_tabs_action};
pub(crate) use render::file_tabs;
pub(crate) use search::ProjectSearchMode;
use gpui_kit::component::input::{EditorState, InputEditsEvent, InputEvent, Position, TabSize};
use gpui_kit::*;

use crate::settings::{EditorPreferences, LanguagePolicy};
use crate::source::{NonTextSource, SourceFile, is_runnable_bash_path};

use keymap::{ActiveEditorProfile, BufferKeymap, EditorModeProfile, EditorRegisters, EditorSurface, active_profile};

fn editor_state(
    preferences: EditorPreferences, language: &'static str, text: String, window: &mut Window,
    cx: &mut Context<EditorState>,
) -> EditorState {
    EditorState::new(window, cx).language(language).line_number(preferences.line_numbers)
        .soft_wrap(preferences.soft_wrap).tab_size(TabSize { tab_size: preferences.tab_columns, hard_tabs: false })
        .default_value(text)
}

gpui_kit::actions!(editor, [SaveSource, OpenSource, NewSource, CloseSource]);

pub enum SourceAction {
    Attach(String),
    ShowSource,
    ShowAnalysis,
    OpenHex(PathBuf),
    Run(SourceFile),
}

pub struct EditorStatus {
    pub line: u32,
    pub column: u32,
    pub language: &'static str,
}

struct Buffer {
    base: Option<SourceFile>,
    code: Entity<EditorState>,
    dirty: bool,
    saving: Option<PathBuf>,
    conflict: Option<(SourceFile, Entity<EditorState>)>,
    position: Position,
    wrap_override: Option<bool>,
    keymap: BufferKeymap,
    keymap_surface: EditorSurface,
    block_platform_input: std::rc::Rc<std::cell::Cell<bool>>,
    _changes: Subscription,
    _keymap_edits: Subscription,
    _position: Subscription,
}

impl Buffer {
    fn title(&self) -> String {
        self.base.as_ref().and_then(|file| file.path.file_name())
            .unwrap_or("untitled".as_ref()).to_string_lossy().into_owned()
    }
}

pub struct Sources {
    pub root: PathBuf,
    tabs: Vec<Buffer>,
    recent_tabs: Vec<EntityId>,
    active: usize,
    preferences: EditorPreferences,
    languages: LanguagePolicy,
    tab_scroll: ScrollHandle,
    tab_reveal: std::rc::Rc<std::cell::RefCell<Option<render::TabReveal>>>,
    status: String,
    opening: Option<Task<()>>,
    project_search: Option<WeakEntity<search::SearchList>>,
    language_server: lsp::LanguageServer,
    open_failed: bool,
    blocked_run: Option<&'static str>,
    hex_path: Option<PathBuf>,
    closing: bool,
    picking_save: bool,
    script_running: bool,
    focus: FocusHandle,
    analysis_path: Option<PathBuf>,
    keymap_profile: EditorModeProfile,
    editor_registers: EditorRegisters,
    allow_native_source_mutation: std::rc::Rc<std::cell::Cell<bool>>,
    _keymap_profile: Subscription,
}

impl EventEmitter<SourceAction> for Sources {}

impl Focusable for Sources {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tabs.get(self.active).map_or_else(|| self.focus.clone(), |tab| tab.code.read(cx).focus_handle(cx))
    }
}

impl Sources {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let profile = active_profile(cx);
        let keymap_subscription = cx.observe_global::<ActiveEditorProfile>(|this, cx| {
            let profile = active_profile(cx);
            this.keymap_profile = profile.mode;
            this.editor_registers = EditorRegisters::new(profile.clipboard);
            for tab in &mut this.tabs {
                if tab.keymap.take_undo_group() {
                    tab.code.update(cx, |editor, _| editor.end_undo_group());
                }
                tab.keymap = BufferKeymap::new(this.keymap_profile);
                tab.block_platform_input.set(tab.keymap.blocks_native_mutations());
            }
            cx.notify();
        });
        let mut sources = Self {
            root, tabs: Vec::new(), recent_tabs: Vec::new(), active: 0,
            tab_scroll: ScrollHandle::new(), tab_reveal: Default::default(),
            preferences: Default::default(), languages: Default::default(), status: String::new(), opening: None,
            project_search: None,
            language_server: Default::default(),
            closing: false,
            picking_save: false, focus: cx.focus_handle(), analysis_path: None, hex_path: None, script_running: false,
            open_failed: false, blocked_run: None,
            keymap_profile: profile.mode, editor_registers: EditorRegisters::new(profile.clipboard),
            allow_native_source_mutation: Default::default(),
            _keymap_profile: keymap_subscription,
        };
        sources.insert(None, None, false, window, cx);
        sources
    }

    pub(crate) fn new_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.insert(None, None, true, window, cx);
    }

    pub fn editor_status(&self, cx: &App) -> Option<EditorStatus> {
        let tab = self.tabs.get(self.active)?;
        let position = tab.code.read(cx).cursor_position();
        let language = tab.base.as_ref().and_then(|file| self.languages.builtin_for(&file.path))
            .map_or("Plain text", |language| language.label());
        Some(EditorStatus {
            line: position.line.saturating_add(1), column: position.character.saturating_add(1), language,
        })
    }

    pub(crate) fn apply_settings(
        &mut self, preferences: &EditorPreferences, languages: &LanguagePolicy, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.preferences;
        let changed_languages = &self.languages != languages;
        if before == *preferences && !changed_languages {
            return;
        }
        let update = |code: &Entity<EditorState>, file: Option<&SourceFile>, local_wrap: Option<bool>,
            window: &mut Window, cx: &mut App| {
            let language = file.filter(|_| changed_languages).and_then(|file| {
                let new = languages.language_for(&file.path);
                (self.languages.language_for(&file.path) != new).then_some(new)
            });
            code.update(cx, |state, cx| {
                if before.tab_columns != preferences.tab_columns {
                    state.set_tab_size(TabSize { tab_size: preferences.tab_columns, hard_tabs: false }, cx);
                }
                if before.soft_wrap != preferences.soft_wrap && local_wrap.is_none() {
                    state.set_soft_wrap(preferences.soft_wrap, window, cx);
                }
                if before.line_numbers != preferences.line_numbers {
                    state.set_line_number(preferences.line_numbers, window, cx);
                }
                if let Some(new) = language {
                    state.set_highlighter(new, cx);
                }
            });
        };
        for tab in &self.tabs {
            update(&tab.code, tab.base.as_ref(), tab.wrap_override, window, cx);
            if let Some((file, code)) = &tab.conflict {
                update(code, Some(file), None, window, cx);
            }
        }
        self.preferences = *preferences;
        if changed_languages {
            self.languages.clone_from(languages);
            self.sync_language_buffers(cx);
        }
        cx.notify();
    }

    pub fn set_script_running(&mut self, running: bool, cx: &mut Context<Self>) {
        if self.script_running != running {
            self.script_running = running;
            cx.notify();
        }
    }

    pub fn dirty(&self) -> bool {
        self.tabs.iter().any(|buffer| buffer.dirty)
    }

    pub fn saving(&self) -> bool {
        self.tabs.iter().any(|buffer| buffer.saving.is_some())
    }

    pub fn set_analysis_path(&mut self, path: PathBuf) {
        self.analysis_path = Some(path);
        self.tab_reveal.borrow_mut().take();
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.tabs.get(self.active)?.base.as_ref().map(|file| file.path.clone())
    }

    pub fn text(&self, cx: &App) -> Option<SharedString> {
        Some(self.tabs.get(self.active)?.code.read(cx).value())
    }

    pub(crate) fn task_selection(&self, max_bytes: usize, cx: &App) -> Option<String> {
        let code = self.tabs.get(self.active)?.code.read(cx);
        let selected = code.selected_range();
        (!selected.is_empty() && selected.len() <= max_bytes).then(|| code.selected_text().to_string())
    }

    pub(crate) fn attach(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let code = tab.code.read(cx);
        let selected = code.selected_range();
        if selected.is_empty() {
            self.status = "Select the source text to attach.".into();
            cx.notify();
            return;
        }
        let name = self.path().map_or_else(|| "Untitled".into(), |path| path.display().to_string());
        cx.emit(SourceAction::Attach(format!(
            "{name} · UTF-8 bytes {}..{}\n\n{}", selected.start, selected.end, code.selected_text(),
        )));
    }

    fn select(&mut self, index: usize, line: Option<u32>, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.opening = None;
        if index != self.active {
            if let Some(previous) = self.tabs.get_mut(self.active) {
                previous.keymap.clear_pending();
            }
        }
        if index < self.tabs.len() {
            self.note_recent_tab(index);
            let tab = &self.tabs[index];
            self.active = index;
            self.tab_reveal.borrow_mut().take();
            tab.code.update(cx, |editor, cx| {
                if let Some(line) = line {
                    editor.set_cursor_position(Position::new(line.saturating_sub(1), 0), window, cx);
                }
                if focus {
                    editor.focus(window, cx);
                }
            });
        } else if focus {
            self.focus.focus(window, cx);
        }
        self.status.clear();
        self.hex_path = None;
        self.open_failed = false;
        self.blocked_run = None;
        cx.notify();
    }

    fn insert(
        &mut self, file: Option<SourceFile>, line: Option<u32>, focus: bool, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if let Some(file) = &file {
            if self.analysis_path.as_ref() == Some(&file.path) {
                self.status = format!("{} is open in Analysis.", revers_views::display_path(
                    file.path.strip_prefix(&self.root).unwrap_or(&file.path),
                ));
                self.open_failed = true;
                cx.notify();
                return;
            }
            if let Some(index) = self.tabs.iter().position(|tab| {
                tab.base.as_ref().is_some_and(|f| f.path == file.path) || tab.saving.as_ref() == Some(&file.path)
            }) {
                self.select(index, line, focus, window, cx);
                return;
            }
        }
        let lang = file.as_ref().map_or("text", |file| self.languages.language_for(&file.path));
        let text = file.as_ref().map_or_else(String::new, |file| file.text.to_string());
        let code = cx.new(|cx| editor_state(self.preferences, lang, text, window, cx));
        let changes = cx.subscribe(&code, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Blur) {
                this.editor_blurred(&state, cx);
            }
            if matches!(event, InputEvent::Change) {
                if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.code == state) {
                    let base = tab.base.as_ref().map_or("", |file| file.text.as_ref());
                    tab.dirty = state.read(cx).text() != base;
                    this.sync_language_document(&state, None, cx);
                    cx.notify();
                }
            }
        });
        let keymap_edits = cx.subscribe(&code, |this, state, event: &InputEditsEvent, _| {
            if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.code == state) {
                tab.keymap.track_edits(event);
            }
        });
        let position = cx.observe(&code, |this, state, cx| {
            let Some(tab) = this.tabs.get_mut(this.active).filter(|tab| tab.code == state) else { return };
            let editor = state.read(cx);
            let position = editor.cursor_position();
            let surface = EditorSurface::read(editor);
            if position != tab.position || surface != tab.keymap_surface {
                tab.position = position;
                tab.keymap_surface = surface;
                cx.notify();
            }
        });
        let keymap = BufferKeymap::new(self.keymap_profile);
        let block_platform_input = std::rc::Rc::new(std::cell::Cell::new(keymap.blocks_native_mutations()));
        self.tabs.push(Buffer {
            base: file, code, dirty: false, saving: None, conflict: None, position: Position::new(0, 0),
            keymap, block_platform_input, wrap_override: None,
            keymap_surface: EditorSurface::default(),
            _changes: changes, _position: position, _keymap_edits: keymap_edits,
        });
        if let Some(tab) = self.tabs.last() {
            self.sync_language_document(&tab.code.clone(), None, cx);
        }
        self.select(self.tabs.len() - 1, line, focus, window, cx);
    }

    pub fn open(&mut self, path: PathBuf, line: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_paths(vec![path], line, window, cx);
    }

    pub(crate) fn open_paths(&mut self, paths: Vec<PathBuf>, line: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        self.status = "Opening…".into();
        self.hex_path = None;
        self.open_failed = false;
        self.blocked_run = None;
        self.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let mut first_error = None;
            for path in paths {
                let requested = path.clone();
                match cx.background_spawn(async move { SourceFile::read(&requested) }).await {
                    Ok(file) => {
                        if this.update_in(cx, |this, window, cx| {
                            let opening = this.opening.take();
                            this.insert(Some(file), line, this.focus.contains_focused(window, cx), window, cx);
                            this.opening = opening;
                        }).is_err() {
                            return;
                        }
                    }
                    Err(error) if first_error.is_none() => {
                        first_error = Some((path, error));
                    }
                    Err(_) => {}
                }
            }
            let _ = this.update_in(cx, |this, _, cx| {
                this.opening = None;
                this.blocked_run = None;
                if let Some((path, error)) = first_error {
                    let name = revers_views::display_path(path.strip_prefix(&this.root).unwrap_or(&path));
                    this.status = format!("Could not open {name} as text. {error:#}");
                    this.open_failed = true;
                    if error.is::<NonTextSource>() {
                        this.hex_path = Some(path);
                    }
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(crate) fn open_source_snapshot(
        &mut self, file: SourceFile, line: Option<u32>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if self.tabs.iter().any(|tab| tab.saving.as_ref() == Some(&file.path)
            || tab.saving.is_some() && tab.base.as_ref().is_some_and(|base| base.path == file.path))
        {
            self.status = "Wait for the current save before opening this source.".into();
            cx.notify();
            return;
        }
        let line = line.filter(|_| self.tabs.iter().find(|tab| tab.base.as_ref().is_some_and(|base| base.path == file.path))
            .is_none_or(|tab| tab.code.read(cx).text() == file.text.as_ref()));
        self.insert(Some(file), line, true, window, cx);
    }

    pub fn choose(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_source(false, window, cx);
    }

    pub(crate) fn choose_source(&self, multiple: bool, window: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple, prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(Ok(Some(paths))) if !paths.is_empty() => this.open_paths(paths, None, window, cx),
                Ok(Err(error)) => {
                    this.status = error.to_string();
                    cx.notify();
                }
                _ => {}
            });
        }).detach();
    }

    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(self.active) {
            self.close_tab(&tab.code.clone(), window, cx);
        }
    }

    fn close_tab(&mut self, code: &Entity<EditorState>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.code == *code) else { return };
        if tab.saving.is_some() || self.closing {
            return;
        }
        if !tab.dirty {
            self.remove(code, window, cx);
            return;
        }
        let code = code.clone();
        self.closing = true;
        let prompt = window.prompt(PromptLevel::Warning, "Discard edits?", Some(&tab.title()), &["Cancel", "Discard"], cx);
        cx.spawn_in(window, async move |this, cx| {
            let decision = prompt.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.closing = false;
                if matches!(decision, Ok(1)) {
                    this.remove(&code, window, cx);
                }
            });
        }).detach();
    }

    fn remove(&mut self, code: &Entity<EditorState>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.code == *code && tab.saving.is_none()) {
            self.close_language_document(code);
            self.tabs.remove(index);
            if index < self.active {
                self.active -= 1;
            } else if index == self.active {
                self.active = self.active.min(self.tabs.len().saturating_sub(1));
                self.select(self.active, None, self.focus.contains_focused(window, cx), window, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn runnable(&self, cx: &App) -> Result<&SourceFile, &'static str> {
        if self.opening.is_some() {
            return Err("Wait for the selected file to open.");
        }
        if self.open_failed {
            return Err("Select the Bash script again before running it.");
        }
        let tab = self.tabs.get(self.active).ok_or("Open a saved Bash script first.")?;
        if self.picking_save || tab.saving.is_some() {
            return Err("Wait for the script to finish saving.");
        }
        if tab.conflict.is_some() {
            return Err("Resolve the disk conflict before running.");
        }
        let file = tab.base.as_ref().ok_or("Save the file as .sh or .bash first.")?;
        if !is_runnable_bash_path(&file.path) {
            return Err("Run is available for .sh and .bash files.");
        }
        if tab.dirty || tab.code.read(cx).text() != file.text.as_ref() {
            return Err("Save your edits before running.");
        }
        if self.script_running {
            return Err("Wait for the current script to finish, or stop it in Run.");
        }
        Ok(file)
    }

    pub(crate) fn run(&mut self, cx: &mut Context<Self>) {
        match self.runnable(cx).cloned() {
            Ok(file) => {
                self.status.clear();
                self.hex_path = None;
                self.blocked_run = None;
                cx.emit(SourceAction::Run(file));
            }
            Err(reason) if self.opening.is_none() && !self.open_failed => self.status = reason.into(),
            Err(reason) => self.blocked_run = Some(reason),
        }
        cx.notify();
    }
}

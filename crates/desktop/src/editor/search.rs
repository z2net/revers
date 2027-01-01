mod scan;
mod text;

use std::collections::BTreeMap;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, ensure};
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{EditorState, Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::{ActiveTheme, IndexPath, Sizable, WindowExt, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::source::SourceFile;
use crate::workspace::keymap_actions::{
    MenuCommand, PickerQueryEdit, SearchCommand, workbench::{self, WorkbenchAction, WorkbenchOperation},
};

use super::{SourceAction, Sources};
use scan::{Hit, Mode, Results, SearchRoot, Snapshot, Stamp};

#[derive(Clone, Copy)]
pub(crate) enum ProjectSearchMode {
    Files,
    Text,
}

pub(super) type SearchList = ListState<SearchDelegate>;
type OpenBinary = Rc<dyn Fn(&mut Window, &mut App)>;

pub(super) struct SearchDelegate {
    source: WeakEntity<Sources>,
    root: PathBuf,
    mode: Mode,
    query: String,
    results: Option<Results>,
    selected: Option<IndexPath>,
    cancel: Arc<AtomicBool>,
    opening: Option<Task<()>>,
    dialog: Option<DialogId>,
    open_binary: OpenBinary,
    binary: Option<PathBuf>,
    invalidated: bool,
    loading: bool,
    status: String,
}

struct SearchDialog {
    list: Entity<SearchList>,
    input: Entity<InputState>,
    _query: Task<()>,
    _input: Subscription,
    _changes: Subscription,
    pending_release: Option<FinderRelease>,
    _query_focus: Subscription,
    _activation: Subscription,
}

struct FinderRelease {
    modifiers: Modifiers,
    generation: Arc<AtomicBool>,
    row: IndexPath,
    path: Arc<Path>,
}

fn source_search_focused(code: &Entity<EditorState>, window: &mut Window, cx: &mut App) -> bool {
    if window.active_dialog(cx).is_some() {
        return false;
    }
    let editor = code.read(cx);
    editor.search_session().open && !editor.is_composing()
        && (editor.focus_handle(cx).is_focused(window)
            || window.context_stack().iter().any(|context| context.contains("SearchPanel")))
        && !workbench::input_is_composing(window, cx)
}

impl Sources {
    pub(super) fn buffer_search_action(&mut self, action: &WorkbenchAction, window: &mut Window, cx: &mut Context<Self>) {
        use WorkbenchOperation::*;

        let Some(tab) = self.tabs.get(self.active) else { cx.propagate(); return };
        let code = tab.code.clone();
        if !source_search_focused(&code, window, cx) {
            cx.propagate();
            return;
        }
        if matches!(action.operation, ReplaceNext | ReplaceAll) {
            let editor = code.read(cx);
            if editor.is_replaceable() && editor.search_session().replace_mode
                && let Some(focus) = window.focused(cx)
            {
                let native: &dyn Action = if action.operation == ReplaceNext {
                    &gpui_kit::component::input::ReplaceNext
                } else {
                    &gpui_kit::component::input::ReplaceAll
                };
                focus.dispatch_action(native, window, cx);
                cx.stop_propagation();
            } else {
                cx.propagate();
            }
            return;
        }
        code.update(cx, |editor, cx| match action.operation {
            DismissSourceSearch => {
                editor.close_search(cx);
                editor.focus(window, cx);
            }
            FocusSourceEditor => editor.focus(window, cx),
            ToggleReplace if editor.is_replaceable() => {
                editor.set_search_replace_mode(!editor.search_session().replace_mode, cx);
            }
            ToggleRegex => editor.set_search_regex(!editor.search_session().is_regex(), cx),
            ToggleWholeWord => editor.set_search_whole_word(!editor.search_session().is_whole_word(), cx),
            ToggleCaseSensitive => {
                let search = editor.search_session();
                editor.set_search_query(search.query.clone(), !search.case_insensitive, cx);
            }
            _ => cx.propagate(),
        });
    }

    pub(super) fn buffer_match_action(&mut self, action: &SearchCommand, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { cx.propagate(); return };
        let code = tab.code.clone();
        if !source_search_focused(&code, window, cx) {
            cx.propagate();
            return;
        }
        code.update(cx, |editor, cx| match action {
            SearchCommand::FocusSearch => {
                let search = editor.search_session();
                let (query, case, replace) = (search.query.clone(), search.case_insensitive, search.replace_mode);
                editor.open_search(replace, cx);
                editor.set_search_query(query, case, cx);
            }
            SearchCommand::SelectNextMatch => { editor.next_search_match(cx); }
            SearchCommand::SelectPreviousMatch => { editor.previous_search_match(cx); }
            SearchCommand::SelectAllMatches => {
                let matches = editor.search_session().matcher.matched_ranges();
                if !matches.is_empty() {
                    editor.set_selections(matches.iter().cloned().map(|range| (range, false)).collect(), cx);
                    editor.focus(window, cx);
                }
            }
        });
    }

    pub(crate) fn set_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if self.root != root {
            self.stop_language_server(cx);
        }
        self.root = root;
        if let Some(search) = self.project_search.take() {
            let _ = search.update(cx, |state, cx| {
                let search = state.delegate_mut();
                search.invalidated = true;
                search.stop();
                search.results = None;
                search.binary = None;
                search.status = "The project folder changed. Reopen search.".into();
                cx.notify();
            });
        }
    }

    pub(crate) fn open_project_search(
        &mut self, mode: ProjectSearchMode, open_binary: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let (mode, title, placeholder) = match mode {
            ProjectSearchMode::Files => (Mode::Path, "Go to File", "Find by relative path"),
            ProjectSearchMode::Text => (Mode::Text, "Search Project", "Find text in the project"),
        };
        let source = cx.weak_entity();
        let root = self.root.clone();
        let list = cx.new(|cx| ListState::new(SearchDelegate {
            source, root, mode, query: String::new(), results: None, selected: None,
            cancel: Arc::new(AtomicBool::new(false)), opening: None, dialog: None, open_binary: Rc::new(open_binary),
            binary: None, invalidated: false, loading: false, status: String::new(),
        }, window, cx).searchable(false));
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        self.project_search = Some(list.downgrade());
        let dialog = cx.new(|cx: &mut Context<SearchDialog>| {
            let changes = cx.observe(&list, |_, _, cx| cx.notify());
            let focus = input.read(cx).focus_handle(cx);
            let query_focus = cx.on_focus_out(&focus, window, |this, _, _, _| this.pending_release = None);
            let activation = cx.observe_window_activation(window, |this, window, _| {
                if !window.is_window_active() { this.pending_release = None; }
            });
            let subscription = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                match event {
                    InputEvent::Change => {
                        this.pending_release = None;
                        let query = input.read(cx).value();
                        this._query = this.list.update(cx, |state, cx| {
                            state.set_selected_index(None, window, cx);
                            state.delegate_mut().perform_search(&query, window, cx)
                        });
                    }
                    InputEvent::PressEnter { .. }
                        if input.read(cx).focus_handle(cx).is_focused(window) && !input.read(cx).is_composing() =>
                    {
                        this.pending_release = None;
                        this.list.update(cx, |state, cx| state.delegate_mut().confirm(false, window, cx));
                    }
                    _ => {}
                }
            });
            SearchDialog {
                list: list.clone(), input: input.clone(), _query: Task::ready(()), _input: subscription,
                _changes: changes, pending_release: None, _query_focus: query_focus, _activation: activation,
            }
        });
        let dialog_list = list.clone();
        let dialog_id = window.open_dialog(cx, move |overlay, window, _| {
            let closing = dialog_list.clone();
            let width = px(720.).min((window.viewport_size().width - px(24.)).max(px(0.)));
            overlay.width(width).title(title)
                .child(dialog.clone())
                .on_close(move |_, _, cx| closing.update(cx, |state, _| state.delegate_mut().stop()))
        });
        list.update(cx, |state, _| state.delegate_mut().dialog = Some(dialog_id));
        window.on_next_frame(move |window, cx| {
            if window.active_dialog(cx) == Some(dialog_id) {
                input.read(cx).focus_handle(cx).focus(window, cx);
            }
        });
    }

    fn search_snapshots(&self, cx: &App) -> BTreeMap<PathBuf, Snapshot> {
        self.tabs.iter().filter_map(|tab| {
            let relative = tab.base.as_ref()?.path.strip_prefix(&self.root).ok()?.to_owned();
            Some((relative, Snapshot { id: tab.code.entity_id(), text: tab.code.read(cx).text().clone() }))
        }).collect()
    }

    fn show_search_hit(
        &mut self, root: &SearchRoot, hit: &Hit, query: &str, file: Option<SourceFile>, dialog: DialogId,
        window: &mut Window, cx: &mut Context<Self>,
    ) -> bool {
        if self.root != root.path || window.active_dialog(cx) != Some(dialog) {
            return false;
        }
        let path = root.path.join(&*hit.path);
        if self.analysis_path.as_ref() == Some(&path) {
            return false;
        }
        if let Some(index) = self.tabs.iter().position(|tab| tab.base.as_ref().is_some_and(|base| base.path == path)) {
            let code = &self.tabs[index].code;
            if hit.buffer.is_some_and(|id| id != code.entity_id())
                || hit.position.is_some_and(|position| !text::still_matches(code.read(cx).text(), position, query))
            {
                return false;
            }
            self.select(index, None, false, window, cx);
        } else {
            let Some(file) = file else { return false };
            if self.tabs.iter().any(|tab| tab.saving.as_ref() == Some(&path)) {
                return false;
            }
            self.insert(Some(file), None, false, window, cx);
        }
        window.close_dialog_by_id(dialog, cx);
        cx.emit(SourceAction::ShowSource);
        if let (Some(position), Some(tab)) = (hit.position, self.tabs.get(self.active)) {
            tab.code.update(cx, |code, cx| code.set_cursor_position(position, window, cx));
        }
        true
    }
}

impl SearchDelegate {
    fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.opening = None;
        self.loading = false;
    }
}

impl Drop for SearchDelegate {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl ListDelegate for SearchDelegate {
    type Item = ListItem;

    fn perform_search(&mut self, query: &str, window: &mut Window, cx: &mut Context<SearchList>) -> Task<()> {
        self.stop();
        self.selected = None;
        self.results = None;
        self.binary = None;
        self.query = query.to_owned();
        if self.invalidated {
            return Task::ready(());
        }
        self.status.clear();
        if self.query.is_empty() {
            return Task::ready(());
        }
        let Some(source) = self.source.upgrade() else { return Task::ready(()) };
        let snapshots = source.read(cx).search_snapshots(cx);
        let root = self.root.clone();
        let mode = self.mode;
        let query = self.query.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.loading = true;
        let width = f32::from(window.viewport_size().width.min(px(720.)));
        let preview = ((width / f32::from(window.rem_size()).max(1.0)) as usize).max(1);
        let stopped = cancel.clone();
        let work = cx.background_spawn(async move {
            let root = Arc::new(SearchRoot::open(root)?);
            scan::search(root, mode, &query, snapshots, preview, &stopped)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = this.update_in(cx, |state, window, cx| {
                let search = state.delegate_mut();
                if !Arc::ptr_eq(&cancel, &search.cancel) || search.invalidated {
                    return;
                }
                search.loading = false;
                search.status = match result {
                    Ok(result) => {
                        let count = result.hits.len();
                        let label = if mode == Mode::Path { "files" } else { "matches" };
                        let suffix = if result.partial || result.omitted > 0 { " · Partial results" } else { "" };
                        search.results = Some(result);
                        format!("{count} {label}{suffix}")
                    }
                    Err(error) => format!("Could not search the project: {error}"),
                };
                let first = (state.delegate().items_count(0, cx) > 0).then_some(IndexPath::default());
                state.set_selected_index(first, window, cx);
                state.scroll_to_selected_item(window, cx);
                cx.notify();
            });
        })
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.results.as_ref().map_or(0, |result| result.hits.len())
    }

    fn render_item(&mut self, ix: IndexPath, _: &mut Window, cx: &mut Context<SearchList>) -> Option<ListItem> {
        let hit = self.results.as_ref()?.hits.get(ix.row)?;
        let mut path = scan::display_relative(&hit.path);
        if let Some(position) = hit.position {
            path = format!("{path}:{}:{}", u64::from(position.line) + 1, u64::from(position.character) + 1);
        }
        Some(ListItem::new(ix.row).accessibility_label(path.clone()).child(
            v_flex().flex_1().min_w_0().child(div().truncate().child(path))
                .when(hit.position.is_some(), |row| {
                    row.child(div().truncate().text_xs().text_color(cx.theme().muted_foreground)
                        .child(hit.preview.clone()))
                }),
        ))
    }

    fn loading(&self, _: &App) -> bool {
        self.loading
    }

    fn set_selected_index(&mut self, ix: Option<IndexPath>, _: &mut Window, _: &mut Context<SearchList>) {
        self.selected = ix;
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<SearchList>) {
        self.stop();
        if let Some(dialog) = self.dialog {
            window.close_dialog_by_id(dialog, cx);
        }
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<SearchList>) {
        let Some(dialog) = self.dialog.filter(|id| window.active_dialog(cx) == Some(*id)) else { return };
        if self.opening.is_some() || self.invalidated {
            return;
        }
        let Some(result) = &self.results else { return };
        let Some(hit) = self.selected.and_then(|selected| result.hits.get(selected.row)).cloned() else { return };
        let root = result.root.clone();
        let query = self.query.clone();
        self.binary = None;
        let Some(source) = self.source.upgrade() else { return };
        let path = root.path.join(&*hit.path);
        if source.read(cx).tabs.iter().any(|tab| tab.base.as_ref().is_some_and(|base| base.path == path)) {
            if !source.update(cx, |source, cx| source.show_search_hit(&root, &hit, &query, None, dialog, window, cx)) {
                self.status = "The result changed. Search again to refresh it.".into();
                cx.notify();
            }
            return;
        }
        if hit.buffer.is_some() {
            self.status = "The result's source tab was closed. Search again to refresh it.".into();
            cx.notify();
            return;
        }
        let root_for_read = root.clone();
        let hit_for_read = hit.clone();
        let query_for_read = query.clone();
        let cancel = self.cancel.clone();
        let stopped = cancel.clone();
        let load = cx.background_spawn(async move {
            read_source(&root_for_read, &hit_for_read, &query_for_read, &stopped)
        });
        self.status = "Opening result…".into();
        self.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let result = load.await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = this.update_in(cx, |state, window, cx| {
                let search = state.delegate_mut();
                search.opening = None;
                if !Arc::ptr_eq(&cancel, &search.cancel) || search.invalidated {
                    return;
                }
                if window.active_dialog(cx) != Some(dialog) {
                    search.status = "The search dialog lost focus before the result opened.".into();
                    cx.notify();
                    return;
                }
                match result {
                    Ok(file) => {
                        let opened = source.update(cx, |source, cx| {
                            source.show_search_hit(&root, &hit, &query, Some(file), dialog, window, cx)
                        });
                        if !opened {
                            search.status = "The result changed. Search again to refresh it.".into();
                        }
                    }
                    Err(error) if search.mode == Mode::Path && error.is::<crate::source::NonTextSource>() => {
                        search.status = format!("{} · {error}", scan::display_relative(&hit.path));
                        search.binary = Some(path);
                    }
                    Err(error) => search.status = format!("Could not open result: {error:#}"),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for SearchDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let search = self.list.read(cx).delegate();
        let status = search.status.clone();
        let binary = search.binary.is_some();
        let mut owner = KeyContext::default();
        if search.mode == Mode::Path { owner.add("FileFinder"); }
        owner.add(SearchCommand::FocusSearch.context());
        let mut query = KeyContext::default();
        let mut results = KeyContext::default();
        for action in [MenuCommand::Confirm, MenuCommand::Cancel, MenuCommand::SelectNext, MenuCommand::SelectPrevious,
            MenuCommand::SelectFirst, MenuCommand::SelectLast]
        {
            query.add(action.context());
        }
        if search.mode == Mode::Text {
            query.add("ProjectSearchBar");
            results.add("ProjectSearchResults");
            query.add(SearchCommand::SelectNextMatch.context());
            query.add(SearchCommand::SelectPreviousMatch.context());
        } else {
            query.add("PickerQuery");
        }
        v_flex().min_h_0().h(window.viewport_size().height / 2.0).key_context(owner)
            .on_action(cx.listener(Self::search_action))
            .on_action(cx.listener(Self::project_search_focus))
            .on_action(cx.listener(|this, _: &Enter, window, cx| {
                // The query's Input already emitted PressEnter. Keep the parent
                // dialog from closing before the selected result can open.
                if this.input.read(cx).focus_handle(cx).is_focused(window) {
                    cx.stop_propagation();
                } else {
                    cx.propagate();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| this.move_selection(true, window, cx)))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| this.move_selection(false, window, cx)))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                this.pending_release = None;
                this.list.update(cx, |state, cx| state.delegate_mut().cancel(window, cx));
                cx.stop_propagation();
            }))
            .child(div().key_context(query).on_action(cx.listener(Self::menu_action))
                .on_action(cx.listener(Self::picker_query_edit))
                .when(search.mode == Mode::Path, |query| query
                    .on_action(cx.listener(Self::cycle_file_finder))
                    .on_modifiers_changed(cx.listener(Self::release_file_finder)))
                .child(Input::new(&self.input).aria_label("Project search query")))
            .child(div().key_context(results).flex_1().min_h_0().child(List::new(&self.list).size_full()))
            .when(!status.is_empty(), |view| {
                view.child(div().id("project-search-status").truncate().aria_label(status.clone()).child(status).test_support())
            })
            .when(binary, |view| view.child(Button::new("project-search-open-binary").small().label("Open Binary…")
                .on_click(cx.listener(|this, _, window, cx| this.open_binary(window, cx)))))
    }
}

impl SearchDialog {
    fn active_file_finder_query(&self, window: &mut Window, cx: &mut App) -> bool {
        let search = self.list.read(cx).delegate();
        let (mode, dialog, invalidated) = (search.mode, search.dialog, search.invalidated);
        if mode != Mode::Path || invalidated || dialog.is_none() || window.active_dialog(cx) != dialog {
            return false;
        }
        let input = self.input.read(cx);
        input.focus_handle(cx).is_focused(window) && input.is_editable() && !input.is_composing()
    }

    fn cycle_file_finder(&mut self, action: &WorkbenchAction, window: &mut Window, cx: &mut Context<Self>) {
        let forward = match action.operation {
            WorkbenchOperation::FileFinderNext => true,
            WorkbenchOperation::FileFinderPrevious => false,
            _ => { cx.propagate(); return; }
        };
        self.pending_release = None;
        if !window.is_window_active() || !self.active_file_finder_query(window, cx) {
            cx.propagate();
            return;
        }
        let modifiers = window.modifiers();
        let query = self.input.read(cx).value();
        self.pending_release = self.list.update(cx, |list, cx| {
            let search = list.delegate();
            if search.loading || search.opening.is_some() || search.query != *query {
                return None;
            }
            let results = search.results.as_ref()?;
            let count = results.hits.len();
            let selected = list.selected_index().filter(|index| index.row < count)?;
            if count < 2 { return None; }
            let row = IndexPath::new(if forward { (selected.row + 1) % count }
                else { selected.row.checked_sub(1).unwrap_or(count - 1) });
            let release = modifiers.modified().then(|| FinderRelease {
                modifiers, generation: search.cancel.clone(), row, path: results.hits[row.row].path.clone(),
            });
            list.set_selected_index(Some(row), window, cx);
            list.scroll_to_selected_item(window, cx);
            cx.notify();
            release
        });
    }

    fn release_file_finder(&mut self, event: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(release) = self.pending_release.take() else { return };
        if release.modifiers.is_subset_of(&event.modifiers) || !window.is_window_active()
            || !self.active_file_finder_query(window, cx)
        {
            return;
        }
        let query = self.input.read(cx).value();
        self.list.update(cx, |list, cx| {
            let search = list.delegate();
            if !search.loading && search.opening.is_none() && search.query == *query
                && !release.generation.load(Ordering::Relaxed)
                && Arc::ptr_eq(&search.cancel, &release.generation) && list.selected_index() == Some(release.row)
                && search.results.as_ref().and_then(|results| results.hits.get(release.row.row))
                    .is_some_and(|hit| hit.path == release.path)
            {
                list.delegate_mut().confirm(false, window, cx);
            }
        });
    }

    fn picker_query_edit(&mut self, action: &PickerQueryEdit, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.list.read(cx).delegate();
        let dialog = list.dialog;
        if list.mode != Mode::Path || list.invalidated || dialog.is_none() || window.active_dialog(cx) != dialog {
            cx.propagate();
            return;
        }
        let input = self.input.read(cx);
        let focus = input.focus_handle(cx);
        if !focus.is_focused(window) || input.is_composing() || !input.is_editable() {
            cx.propagate();
            return;
        }
        use gpui_kit::component::input::{Backspace, DeleteToBeginningOfLine, DeleteToPreviousWordStart};
        let native: &dyn Action = match action {
            PickerQueryEdit::Backspace => &Backspace,
            PickerQueryEdit::DeleteToBeginningOfLine => &DeleteToBeginningOfLine,
            PickerQueryEdit::DeleteToPreviousWordStart => &DeleteToPreviousWordStart,
        };
        focus.dispatch_action(native, window, cx);
        cx.stop_propagation();
    }

    fn project_search_focus(&mut self, action: &WorkbenchAction, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.list.read(cx).delegate();
        let (mode, dialog, invalidated) = (search.mode, search.dialog, search.invalidated);
        if action.operation != WorkbenchOperation::ToggleProjectSearchFocus || mode != Mode::Text
            || invalidated || dialog.is_none() || window.active_dialog(cx) != dialog || workbench::input_is_composing(window, cx)
        {
            cx.propagate();
            return;
        }
        let query = self.input.read(cx).focus_handle(cx);
        let results = self.list.read(cx).focus_handle(cx);
        if query.is_focused(window) && self.list.read(cx).delegate().items_count(0, cx) > 0 {
            results.focus(window, cx);
        } else if results.contains_focused(window, cx) {
            query.focus(window, cx);
        } else {
            cx.propagate();
        }
    }

    fn menu_action(&mut self, action: &MenuCommand, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        if !input.focus_handle(cx).is_focused(window) || input.is_composing() {
            cx.propagate();
            return;
        }
        self.pending_release = None;
        match action {
            MenuCommand::Confirm => self.list.update(cx, |state, cx| state.delegate_mut().confirm(false, window, cx)),
            MenuCommand::Cancel => self.list.update(cx, |state, cx| state.delegate_mut().cancel(window, cx)),
            MenuCommand::SelectNext => self.move_selection(true, window, cx),
            MenuCommand::SelectPrevious => self.move_selection(false, window, cx),
            MenuCommand::SelectFirst | MenuCommand::SelectLast => {
                self.list.update(cx, |state, cx| {
                    let count = state.delegate().items_count(0, cx);
                    if count > 0 {
                        let row = if *action == MenuCommand::SelectFirst { 0 } else { count - 1 };
                        state.set_selected_index(Some(IndexPath::new(row)), window, cx);
                        state.scroll_to_selected_item(window, cx);
                    }
                });
            }
            _ => cx.propagate(),
        }
    }

    fn search_action(&mut self, action: &SearchCommand, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.list.read(cx).delegate();
        let (dialog, mode) = (search.dialog, search.mode);
        if dialog.is_none() || window.active_dialog(cx) != dialog || workbench::input_is_composing(window, cx) {
            cx.propagate();
            return;
        }
        match action {
            SearchCommand::FocusSearch => self.input.update(cx, |input, cx| input.focus(window, cx)),
            SearchCommand::SelectNextMatch | SearchCommand::SelectPreviousMatch
                if mode == Mode::Text && self.input.read(cx).focus_handle(cx).is_focused(window) =>
            {
                self.move_selection(*action == SearchCommand::SelectNextMatch, window, cx);
            }
            _ => cx.propagate(),
        }
    }

    fn open_binary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fallback = self.list.update(cx, |state, cx| {
            let search = state.delegate_mut();
            let dialog = search.dialog.filter(|id| window.active_dialog(cx) == Some(*id))?;
            search.binary.take()?;
            search.stop();
            Some((dialog, search.open_binary.clone()))
        });
        if let Some((dialog, open_binary)) = fallback {
            window.close_dialog_by_id(dialog, cx);
            open_binary(window, cx);
        }
    }

    fn move_selection(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.input.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        self.pending_release = None;
        self.list.update(cx, |state, cx| {
            let count = state.delegate().items_count(0, cx);
            if count > 0 {
                let row = match state.selected_index() {
                    Some(index) if down => (index.row + 1).min(count - 1),
                    Some(index) => index.row.saturating_sub(1),
                    None => 0,
                };
                state.set_selected_index(Some(IndexPath::new(row)), window, cx);
                state.scroll_to_selected_item(window, cx);
                cx.notify();
            }
        });
        cx.stop_propagation();
    }
}

fn read_source(root: &SearchRoot, hit: &Hit, query: &str, cancel: &AtomicBool) -> anyhow::Result<SourceFile> {
    let (file, before) = root.open_file(&hit.path)?;
    ensure!(hit.stamp.as_ref().is_none_or(|stamp| stamp == &before), "The file changed. Search again to refresh it.");
    let mut reader = BufReader::new(file);
    let mut chunk = vec![0; reader.capacity()];
    let mut bytes = Vec::new();
    let mut valid = 0;
    loop {
        ensure!(!cancel.load(Ordering::Relaxed), "Opening was cancelled");
        let count = reader.read(&mut chunk)?;
        if count == 0 {
            break;
        }
        if chunk[..count].contains(&0) {
            return Err(crate::source::NonTextSource.into());
        }
        bytes.try_reserve(count).context("Not enough memory to open the source file")?;
        bytes.extend_from_slice(&chunk[..count]);
        match std::str::from_utf8(&bytes[valid..]) {
            Ok(_) => valid = bytes.len(),
            Err(error) if error.error_len().is_none() => valid += error.valid_up_to(),
            Err(_) => return Err(crate::source::NonTextSource.into()),
        }
    }
    ensure!(Stamp::read(reader.get_ref())? == before, "The file changed while opening.");
    let file = SourceFile::decode(root.path.join(&*hit.path), bytes)?;
    if let Some(position) = hit.position {
        let expected = file.text.lines().nth(position.line as usize).is_some_and(|line| {
            line.chars().skip(position.character as usize).take(query.chars().count()).eq(query.chars())
        });
        ensure!(expected, "The result changed. Search again to refresh it.");
    }
    Ok(file)
}

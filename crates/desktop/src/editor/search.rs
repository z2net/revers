mod scan;
mod text;

use std::collections::BTreeMap;
use std::io::{BufReader, Read};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, ensure};
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::{ActiveTheme, IndexPath, Sizable, WindowExt, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::source::SourceFile;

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
}

impl Sources {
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
            let subscription = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                match event {
                    InputEvent::Change => {
                        let query = input.read(cx).value();
                        this._query = this.list.update(cx, |state, cx| {
                            state.set_selected_index(None, window, cx);
                            state.delegate_mut().perform_search(&query, window, cx)
                        });
                    }
                    InputEvent::PressEnter { .. }
                        if input.read(cx).focus_handle(cx).is_focused(window) && !input.read(cx).is_composing() =>
                    {
                        this.list.update(cx, |state, cx| state.delegate_mut().confirm(false, window, cx));
                    }
                    _ => {}
                }
            });
            SearchDialog {
                list: list.clone(), input: input.clone(), _query: Task::ready(()), _input: subscription,
                _changes: changes,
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
        v_flex().min_h_0().h(window.viewport_size().height / 2.0).key_context("ProjectSearchBar")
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
                this.list.update(cx, |state, cx| state.delegate_mut().cancel(window, cx));
                cx.stop_propagation();
            }))
            .child(Input::new(&self.input).aria_label("Project search query"))
            .child(List::new(&self.list).flex_1().min_h_0())
            .when(!status.is_empty(), |view| {
                view.child(div().id("project-search-status").truncate().aria_label(status.clone()).child(status).test_support())
            })
            .when(binary, |view| view.child(Button::new("project-search-open-binary").small().label("Open Binary…")
                .on_click(cx.listener(|this, _, window, cx| this.open_binary(window, cx)))))
    }
}

impl SearchDialog {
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

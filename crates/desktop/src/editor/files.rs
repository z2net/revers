use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui_kit::base::actions::{Confirm, SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem, ShowContextMenu};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Selectable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::source::directory;
use crate::workspace::keymap_actions::{MenuCommand, workbench::{WorkbenchAction, WorkbenchOperation}};

pub enum FileAction {
    Source(PathBuf),
    Binary(PathBuf),
    Root(PathBuf),
}

type FolderResult = Box<dyn FnOnce(Result<bool, String>, &mut App)>;
type FolderGuard = Box<dyn FnOnce(&App) -> bool>;

struct Entry {
    path: PathBuf,
    canonical: Option<PathBuf>,
    folder: bool,
}

fn read_folder(path: &Path) -> anyhow::Result<(PathBuf, Vec<Entry>)> {
    let (parent, entries) = directory(path)?;
    let entries = entries.into_iter().map(|(path, folder)| Entry {
        canonical: path.canonicalize().ok(), path, folder,
    }).collect();
    Ok((parent, entries))
}

pub struct Files {
    pub root: PathBuf,
    root_entry: Entry,
    contents: HashMap<PathBuf, Vec<Entry>>,
    expanded: HashSet<PathBuf>,
    visible: Vec<(PathBuf, usize, usize)>,
    loading: HashMap<PathBuf, Task<()>>,
    errors: HashMap<PathBuf, String>,
    active: Option<PathBuf>,
    selected: Option<PathBuf>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    status: String,
    choosing_root: Option<Task<()>>,
    picker: Option<Task<()>>,
}

impl EventEmitter<FileAction> for Files {}

impl Focusable for Files {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Files {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut files = Self {
            root: root.clone(), root_entry: Entry { path: root.clone(), canonical: None, folder: true },
            contents: HashMap::new(), expanded: HashSet::new(), visible: Vec::new(),
            loading: HashMap::new(), errors: HashMap::new(), active: None, selected: None,
            focus: cx.focus_handle(), scroll: UniformListScrollHandle::default(), status: String::new(),
            choosing_root: None, picker: None,
        };
        files.open_root(root, None, None, cx);
        files
    }

    pub fn set_active_path(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.active != path {
            self.active = path;
            cx.notify();
        }
    }

    fn open_root(&mut self, root: PathBuf, done: Option<FolderResult>, current: Option<FolderGuard>, cx: &mut Context<Self>) {
        let listing = cx.background_spawn(async move { read_folder(&root) });
        self.choosing_root = Some(cx.spawn(async move |this, cx| {
            let result = listing.await;
            let _ = this.update(cx, |this, cx| {
                this.choosing_root = None;
                let result = match result {
                    _ if current.is_some_and(|current| !current(cx)) => Ok(false),
                    Ok((root, entries)) => {
                        this.loading.clear();
                        this.contents.clear();
                        this.expanded.clear();
                        this.errors.clear();
                        this.selected = None;
                        this.root = root.clone();
                        this.root_entry = Entry { path: root.clone(), canonical: Some(root.clone()), folder: true };
                        this.expanded.insert(root.clone());
                        this.contents.insert(root.clone(), entries);
                        cx.emit(FileAction::Root(root));
                        this.status.clear();
                        this.rebuild(cx);
                        Ok(true)
                    }
                    Err(error) => {
                        this.status = format!("{error:#}");
                        cx.notify();
                        Err(this.status.clone())
                    }
                };
                if let Some(done) = done {
                    done(result, cx);
                }
            });
        }));
    }

    fn load_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.loading.contains_key(&path) {
            return;
        }
        let root = self.root.clone();
        let requested = path.clone();
        let scan_root = root.clone();
        let listing = cx.background_spawn(async move {
            let canonical = requested.canonicalize()?;
            anyhow::ensure!(canonical.starts_with(&scan_root), "This folder points outside the project root.");
            for ancestor in requested.ancestors().skip(1).take_while(|path| path.starts_with(&scan_root)) {
                anyhow::ensure!(canonical != ancestor.canonicalize()?, "This folder points to one of its ancestors.");
            }
            let (canonical, mut entries) = read_folder(&requested)?;
            if canonical != requested {
                for entry in &mut entries {
                    entry.path = requested.join(entry.path.file_name().unwrap_or_default());
                }
            }
            Ok((canonical, entries))
        });
        let entry = path.clone();
        self.loading.insert(path, cx.spawn(async move |this, cx| {
            let result = listing.await;
            let _ = this.update(cx, |this, cx| {
                if this.root != root || this.loading.remove(&entry).is_none() {
                    return;
                }
                match result {
                    Ok((canonical, entries)) if canonical.starts_with(&root) => {
                        this.errors.remove(&entry);
                        this.contents.insert(entry, entries);
                    }
                    Ok(_) => {
                        this.errors.insert(entry, "This folder points outside the project root.".into());
                    }
                    Err(error) => {
                        this.errors.insert(entry, format!("{error:#}"));
                    }
                }
                this.rebuild(cx);
            });
        }));
    }

    fn entry(&self, index: usize) -> Option<&Entry> {
        let Some(index) = index.checked_sub(1) else { return Some(&self.root_entry) };
        let (parent, index, _) = self.visible.get(index)?;
        self.contents.get(parent)?.get(*index)
    }

    fn depth(&self, index: usize) -> usize {
        index.checked_sub(1).and_then(|index| self.visible.get(index)).map_or(0, |row| row.2)
    }

    fn selection(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        (0..=self.visible.len()).find(|&index| self.entry(index).is_some_and(|entry| entry.path == *selected))
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.visible.clear();
        let mut branches = Vec::new();
        if self.expanded.contains(&self.root) {
            branches.push((&self.root, 0, 1));
        }
        while let Some((parent, index, depth)) = branches.pop() {
            let Some(entry) = self.contents.get(parent).and_then(|entries| entries.get(index)) else { continue };
            self.visible.push((parent.clone(), index, depth));
            branches.push((parent, index + 1, depth));
            if self.expanded.contains(&entry.path) {
                branches.push((&entry.path, 0, depth + 1));
            }
        }
        cx.notify();
    }

    fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.entry(index) else { return };
        let (path, folder) = (entry.path.clone(), entry.folder);
        self.selected = Some(path.clone());
        if folder {
            self.expand(path.clone(), !self.expanded.contains(&path), cx);
        } else {
            cx.emit(FileAction::Source(path));
            cx.notify();
        }
    }

    fn expand(&mut self, path: PathBuf, expanded: bool, cx: &mut Context<Self>) {
        if expanded {
            self.expanded.insert(path.clone());
            if !self.contents.contains_key(&path) {
                self.load_folder(path, cx);
            }
        } else {
            self.expanded.remove(&path);
        }
        self.rebuild(cx);
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(entry) = self.entry(index) {
            self.selected = Some(entry.path.clone());
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn move_vertically(&mut self, down: bool, cx: &mut Context<Self>) {
        let index = self.selection().map_or(0, |index| {
            if down { (index + 1).min(self.visible.len()) } else { index.saturating_sub(1) }
        });
        self.select(index, cx);
    }

    fn move_horizontally(&mut self, expand: bool, cx: &mut Context<Self>) {
        let Some(index) = self.selection() else { return };
        let Some(entry) = self.entry(index) else { return };
        let expanded = self.expanded.contains(&entry.path);
        if entry.folder && expanded != expand {
            self.expand(entry.path.clone(), expand, cx);
        } else if expand && expanded {
            if index < self.visible.len() && self.depth(index + 1) > self.depth(index) {
                self.select(index + 1, cx);
            }
        } else if !expand {
            let depth = self.depth(index);
            if let Some(parent) = (0..index).rfind(|&item| self.depth(item) < depth) {
                self.select(parent, cx);
            }
        }
    }

    fn file_action(&mut self, action: &WorkbenchAction, window: &mut Window, cx: &mut Context<Self>) {
        use WorkbenchOperation::*;

        if !self.focus.is_focused(window) || window.active_dialog(cx).is_some() {
            cx.propagate();
            return;
        }
        match action.operation {
            NextFile => self.menu_action(&MenuCommand::SelectNext, window, cx),
            PreviousFile => self.menu_action(&MenuCommand::SelectPrevious, window, cx),
            ParentFile => self.menu_action(&MenuCommand::SelectParent, window, cx),
            OpenFilesContextMenu => self.focus.dispatch_action(&ShowContextMenu, window, cx),
            OpenFile => {
                if let Some(index) = self.selection() { self.activate(index, cx); }
            }
            ExpandFile | CollapseFile => {
                if let Some(entry) = self.selection().and_then(|index| self.entry(index)).filter(|entry| entry.folder) {
                    self.expand(entry.path.clone(), action.operation == ExpandFile, cx);
                }
            }
            _ => cx.propagate(),
        }
    }

    fn menu_action(&mut self, action: &MenuCommand, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) || window.active_dialog(cx).is_some() {
            cx.propagate();
            return;
        }
        match action {
            MenuCommand::Confirm => self.activate(self.selection().unwrap_or(0), cx),
            MenuCommand::SelectNext => self.move_vertically(true, cx),
            MenuCommand::SelectPrevious => self.move_vertically(false, cx),
            MenuCommand::SelectFirst => self.select(0, cx),
            MenuCommand::SelectLast => self.select(self.visible.len(), cx),
            MenuCommand::SelectParent | MenuCommand::SelectChild => {
                let Some(index) = self.selection() else {
                    if *action == MenuCommand::SelectParent { self.select(0, cx); }
                    return;
                };
                let depth = self.depth(index);
                let next = if *action == MenuCommand::SelectParent {
                    (0..index).rfind(|&item| self.depth(item) < depth)
                } else {
                    let next = index + 1;
                    (next <= self.visible.len() && self.depth(next) > depth).then_some(next)
                };
                if let Some(next) = next { self.select(next, cx); }
            }
            _ => cx.propagate(),
        }
    }

    pub fn choose(&mut self, cx: &mut Context<Self>) {
        self.choose_root(None, cx);
    }

    pub fn choose_with_result(
        &mut self, done: impl FnOnce(Result<bool, String>, &mut App) + 'static, cx: &mut Context<Self>,
    ) {
        self.choose_root(Some(Box::new(done)), cx);
    }

    pub(crate) fn can_choose_root(&self) -> bool {
        self.picker.is_none() && self.choosing_root.is_none()
    }

    pub(crate) fn open_selected_root(
        &mut self, root: PathBuf, current: impl FnOnce(&App) -> bool + 'static,
        done: impl FnOnce(Result<bool, String>, &mut App) + 'static, cx: &mut Context<Self>,
    ) {
        if self.can_choose_root() {
            self.open_root(root, Some(Box::new(done)), Some(Box::new(current)), cx);
        } else {
            done(Err("Wait for the current folder selection to finish.".into()), cx);
        }
    }

    fn choose_root(&mut self, done: Option<FolderResult>, cx: &mut Context<Self>) {
        if !self.can_choose_root() {
            let message = "Wait for the current folder selection to finish.".to_string();
            if let Some(done) = done {
                done(Err(message), cx);
            } else {
                self.status = message;
                cx.notify();
            }
            return;
        }
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false, directories: true, multiple: false, prompt: None,
        });
        self.picker = Some(cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |this, cx| {
                this.picker = None;
                let result = match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            this.open_root(path, done, None, cx);
                            return;
                        }
                        Ok(false)
                    }
                    Ok(Err(error)) => {
                        this.status = error.to_string();
                        cx.notify();
                        Err(this.status.clone())
                    }
                    _ => Ok(false),
                };
                if let Some(done) = done {
                    done(result, cx);
                }
            });
        }));
    }

    fn menu(
        menu: PopupMenu, entry: Option<(PathBuf, bool)>, files: WeakEntity<Self>,
    ) -> PopupMenu {
        let (open, refresh) = (files.clone(), files.clone());
        let target = entry.as_ref().map(|(path, folder)| {
            if *folder { path.clone() } else { path.parent().unwrap_or(path).to_owned() }
        });
        menu.when_some(entry.filter(|(_, folder)| !folder), |menu, (path, _)| {
            menu.item(PopupMenuItem::new("Open in Hex").on_click(move |_, _, cx| {
                let _ = files.update(cx, |_, cx| cx.emit(FileAction::Binary(path.clone())));
            }))
        }).item(PopupMenuItem::new("Open Folder…").on_click(move |_, _, cx| {
            let _ = open.update(cx, |files, cx| files.choose(cx));
        })).item(PopupMenuItem::new("Refresh").on_click(move |_, _, cx| {
            let _ = refresh.update(cx, |files, cx| {
                files.load_folder(target.clone().unwrap_or_else(|| files.root.clone()), cx);
            });
        }))
    }
}

impl Render for Files {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tree = uniform_list("project-tree", self.visible.len() + 1, cx.processor(
            |this, range: std::ops::Range<usize>, window, cx| range.filter_map(|index| {
                let entry = this.entry(index)?;
                let path = entry.path.clone();
                let folder = entry.folder;
                let expanded = this.expanded.contains(&path);
                let active = this.active.is_some() && this.active == entry.canonical;
                let selected = this.selected.as_ref() == Some(&path) && this.focus.is_focused(window);
                let depth = this.depth(index);
                let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
                let error = this.errors.get(&path).cloned();
                let icon = if folder { crate::assets::folder_icon(&path, expanded) } else { crate::assets::file_icon(&path) };
                let weak = cx.weak_entity();
                Some(div().id(("project-row", index)).child(
                    ListItem::new(index.checked_sub(1).map_or_else(|| ElementId::from("project-root-row"), |i| ("file", i).into()))
                        .w_full().h(px(26.)).rounded_none().py_0().px_2()
                        .selected(active).secondary_selected(selected && !active)
                        .accessibility_label(name.clone()).text_size(px(14.))
                        .child(h_flex().h_full().gap(px(6.)).min_w_0()
                            .when(depth > 0, |row| row.child(div().h(px(26.)).w(px(depth as f32 * 20. - 6.))
                                .flex_shrink_0().pl(px((depth.saturating_sub(1)) as f32 * 20.))
                                .child(div().h_full().border_l_1().border_color(cx.theme().border))))
                            .child(img(icon).size(px(14.)).flex_shrink_0())
                            .child(div().truncate().child(name))
                            .when_some(error, |row, error| {
                                row.child(div().id("folder-error").child(Icon::new(IconName::CircleAlert).size(px(14.)))
                                    .tooltip(move |window, cx| Tooltip::new(error.clone()).build(window, cx)))
                            }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus.focus(window, cx);
                            this.activate(index, cx);
                        }))
                ).context_menu(move |menu, _, _| Self::menu(menu, Some((path.clone(), folder)), weak.clone())))
            }).collect::<Vec<_>>(),
        )).track_scroll(&self.scroll).flex_1().min_h_0();
        let weak = cx.weak_entity();
        let mut context = KeyContext::default();
        context.add("ProjectFiles");
        context.add("not_editing");
        for action in [MenuCommand::Confirm, MenuCommand::SelectNext, MenuCommand::SelectPrevious, MenuCommand::SelectFirst,
            MenuCommand::SelectLast, MenuCommand::SelectParent, MenuCommand::SelectChild]
        {
            context.add(action.context());
        }
        v_flex().id("files").size_full().min_w_0().track_focus(&self.focus).key_context(context)
            .on_action(cx.listener(Self::file_action))
            .on_action(cx.listener(Self::menu_action))
            .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.move_vertically(false, cx)))
            .on_action(cx.listener(|this, _: &SelectDown, _, cx| this.move_vertically(true, cx)))
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| this.move_horizontally(false, cx)))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| this.move_horizontally(true, cx)))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| {
                this.activate(this.selection().unwrap_or(0), cx);
            }))
            .when(!self.status.is_empty(), |panel| panel.child(div().px_2().text_sm().child(self.status.clone())))
            .child(tree)
            .context_menu(move |menu, _, cx| {
                let Some(files) = weak.upgrade() else { return menu };
                let files = files.read(cx);
                let selected = files.selection().and_then(|index| files.entry(index))
                    .map(|entry| (entry.path.clone(), entry.folder));
                Self::menu(menu, selected, weak.clone())
            })
    }
}

use crate::panel::{AgentPanel, thread_state_label};
use crate::thread::Thread;
use crate::AgentKeyAction;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_agents::{Connection, SessionState};
use std::collections::BTreeMap;
use std::path::Path;

pub enum AgentThreadsAction {
    ShowAgent,
}

pub struct AgentThreads {
    panel: Entity<AgentPanel>,
    search: Option<Entity<InputState>>,
    toolbar_external: bool,
    _observe: Option<Subscription>,
}

pub struct AgentThreadsToolbar {
    threads: Entity<AgentThreads>,
    _observe: Option<Subscription>,
}

impl AgentThreadsToolbar {
    pub fn new(threads: Entity<AgentThreads>) -> Self {
        Self { threads, _observe: None }
    }
}

impl Render for AgentThreadsToolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self._observe.is_none() {
            self._observe = Some(cx.observe(&self.threads, |_, _, cx| cx.notify()));
        }
        self.threads.update(cx, |threads, cx| {
            if threads.toolbar_external {
                threads.initialize_search(window, cx);
                threads.toolbar(cx)
            } else {
                div()
            }
        })
    }
}

impl EventEmitter<AgentThreadsAction> for AgentThreads {}

impl AgentThreads {
    pub fn new(panel: Entity<AgentPanel>) -> Self {
        Self { panel, search: None, toolbar_external: false, _observe: None }
    }

    pub fn set_toolbar_external(&mut self, external: bool, cx: &mut Context<Self>) {
        if self.toolbar_external != external {
            self.toolbar_external = external;
            cx.notify();
        }
    }

    fn projects(&self, query: &str, cx: &Context<Self>) -> impl IntoElement {
        let panel = self.panel.read(cx);
        let projects = projects(&panel.root, &panel.threads, query);
        let muted = cx.theme().muted_foreground;
        if projects.is_empty() {
            return div().px_2().py_1().text_sm().text_color(muted).child("No matching threads").into_any_element();
        }
        v_flex().gap_2().children(projects.into_iter().map(|(root, name, rows)| {
            let path = root.display().to_string();
            v_flex()
                .child(div().id(SharedString::from(path.clone())).px_2().py_1().text_sm().truncate()
                    .font_weight(FontWeight::MEDIUM).child(name)
                    .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx)))
                .when(rows.is_empty(), |project| project
                    .child(h_flex().gap_2().pl_4().pr_2().min_h(px(24.)).text_xs().text_color(muted)
                        .child(div().size(px(4.)).rounded_full().bg(muted)).child("No threads yet")))
                .children(rows.into_iter().map(|(i, title)| self.thread_row(i, title, cx)))
        })).into_any_element()
    }

    fn thread_row(&self, i: usize, title: String, cx: &Context<Self>) -> impl IntoElement {
        let panel = self.panel.read(cx);
        let thread = &panel.threads[i];
        let state = thread_state_label(&thread.state);
        let pending = !thread.decisions.is_empty();
        let stopping = thread.state == SessionState::Cancelling;
        let tooltip = if pending { format!("{title} · {state} · Decision required") } else { format!("{title} · {state}") };
        let stop_panel = self.panel.clone();
        h_flex().id(("thread", i)).gap_1().w_full().min_w_0()
            .child(Button::new("select").ghost().xsmall().h(px(24.)).flex_1().min_w_0().justify_start()
                .selected(panel.active == Some(i)).accessibility_label(tooltip.clone()).tooltip(tooltip)
                .child(h_flex().gap_2().w_full().min_w_0()
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).truncate()
                        .child(if pending { "Decision required" } else { state })))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.panel.update(cx, |panel, cx| panel.select(i, window, cx));
                    cx.emit(AgentThreadsAction::ShowAgent);
                })))
            .when(stopping || thread.state == SessionState::Prompting, |row| row
                .child(Button::new("stop").ghost().xsmall().compact().size(px(24.))
                    .icon(Icon::new(IconName::Square).size(px(14.))).tooltip("Stop").accessibility_label("Stop")
                    .disabled(stopping).on_click(move |_, _, cx| {
                        stop_panel.update(cx, |panel, cx| panel.command(i, Connection::cancel, cx));
                    })))
    }
    fn initialize_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search threads…"));
            cx.subscribe(&search, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }).detach();
            self.search = Some(search);
            self._observe = Some(cx.observe(&self.panel, |_, _, cx| cx.notify()));
        }
    }

    fn key_action(&mut self, action: &AgentKeyAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.search.as_ref() else { cx.propagate(); return };
        if window.active_dialog(cx).is_some() || search.read(cx).is_composing() {
            cx.propagate();
            return;
        }
        let forward = match action {
            AgentKeyAction::FocusThreadSearch => {
                search.update(cx, |state, cx| state.focus(window, cx));
                return;
            }
            AgentKeyAction::NextVisibleThread => true,
            AgentKeyAction::PreviousVisibleThread => false,
            _ => { cx.propagate(); return }
        };
        let query = search.read(cx).value().trim().to_lowercase();
        let panel = self.panel.read(cx);
        let visible: Vec<_> = projects(&panel.root, &panel.threads, &query).into_iter()
            .flat_map(|(_, _, entries)| entries.into_iter().map(|(index, _)| index)).collect();
        if visible.is_empty() { return }
        let current = panel.active.and_then(|active| visible.iter().position(|&index| index == active));
        let index = current.map_or(if forward { 0 } else { visible.len() - 1 }, |current| {
            if forward { (current + 1) % visible.len() } else { current.checked_sub(1).unwrap_or(visible.len() - 1) }
        });
        if self.panel.update(cx, |panel, cx| panel.select_by_shortcut(visible[index], window, cx)) {
            cx.emit(AgentThreadsAction::ShowAgent);
        }
    }

    fn toolbar(&self, cx: &Context<Self>) -> Div {
        let search = self.search.as_ref().unwrap();
        let panel = self.panel.read(cx);
        let has_profiles = !panel.profiles.is_empty();
        let threads = cx.entity().downgrade();
        h_flex().w_full().min_w_0().gap_1().px_2().key_context("AgentThreads")
                .on_action(cx.listener(Self::key_action))
                .child(div().flex_1().min_w_0().child(Input::new(search).small().appearance(false)
                    .aria_label("Search threads").cleanable(true)
                    .prefix(Icon::new(IconName::Search).size(px(14.)).text_color(cx.theme().muted_foreground))))
                .when(has_profiles, |row| row.child(Button::new("open-thread").ghost().xsmall().compact().size(px(24.))
                    .icon(Icon::new(IconName::Plus).size(px(14.))).tooltip("New Thread").accessibility_label("New Thread")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.panel.update(cx, |panel, cx| panel.open(window, cx));
                        cx.emit(AgentThreadsAction::ShowAgent);
                    }))))
                .when(!has_profiles, |row| row
                    .child(Button::new("add-harness").ghost().xsmall().compact().size(px(24.))
                        .icon(Icon::new(IconName::Plus).size(px(14.))).tooltip("Add Harness")
                        .accessibility_label("Add Harness").on_click(cx.listener(|this, _, window, cx| {
                            this.panel.update(cx, |panel, cx| panel.show_form(window, cx));
                            cx.emit(AgentThreadsAction::ShowAgent);
                        }))))
                .when(has_profiles, |row| row
                    .child(Button::new("thread-harness-menu").ghost().xsmall().compact().size(px(24.))
                        .icon(Icon::new(IconName::Ellipsis).size(px(14.))).tooltip("Harness profiles")
                        .accessibility_label("Harness profiles").dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                            let Some(threads) = threads.upgrade() else { return menu };
                            let panel = threads.read(cx).panel.clone();
                            let agent = panel.read(cx);
                            let mut menu = menu;
                            for (i, profile) in agent.profiles.iter().enumerate() {
                                let panel = panel.clone();
                                menu = menu.item(PopupMenuItem::new(profile.name.clone()).checked(agent.profile == Some(i))
                                    .on_click(move |_, _, cx| panel.update(cx, |panel, cx| panel.select_profile(i, cx))));
                            }
                            menu.separator().item(PopupMenuItem::new("Add Harness").on_click(move |_, window, cx| {
                                threads.update(cx, |this, cx| {
                                    this.panel.update(cx, |panel, cx| panel.show_form(window, cx));
                                    cx.emit(AgentThreadsAction::ShowAgent);
                                });
                            }))
                        })))
    }
}

impl Render for AgentThreads {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.initialize_search(window, cx);
        let query = self.search.as_ref().unwrap().read(cx).value().trim().to_lowercase();
        v_flex().size_full().min_h_0().gap_1()
            .when(!self.toolbar_external, |view| view.child(self.toolbar(cx)))
            .child(div().id("threads-list").flex_1().min_h_0().px_1().key_context("AgentThreads")
                .on_action(cx.listener(Self::key_action))
                .child(self.projects(&query, cx)).overflow_y_scrollbar())
    }
}

fn project_name(root: &Path) -> String {
    root.file_name().unwrap_or(root.as_os_str()).to_string_lossy().into_owned()
}

fn projects<'a>(root: &'a Path, threads: &'a [Thread], query: &str)
    -> Vec<(&'a Path, String, Vec<(usize, String)>)>
{
    let mut groups = BTreeMap::from([(root, Vec::new())]);
    for (i, thread) in threads.iter().enumerate() {
        let rows = groups.entry(thread.root.as_path()).or_insert_with(Vec::new);
        let title = format!("{} #{}", thread.profile.name, i + 1);
        if title.to_lowercase().contains(query)
            || thread.root.to_string_lossy().to_lowercase().contains(query)
        {
            rows.push((i, title));
        }
    }
    let mut names = BTreeMap::new();
    for path in groups.keys() {
        *names.entry(project_name(path)).or_insert(0) += 1;
    }
    let current = groups.remove_entry(root).unwrap();
    std::iter::once(current).chain(groups)
        .filter(|(_, rows)| query.is_empty() || !rows.is_empty())
        .map(|(path, rows)| {
            let name = project_name(path);
            let label = if names[&name] == 1 { name } else { path.display().to_string() };
            (path, label, rows)
        }).collect()
}

use crate::{keymap::{AgentKeyAction, composer_context}, profiles::ProfileForm, thread::{Decision, History, Thread}};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_agents::{Connection, Event, Profile, SessionState};
use serde_json::{Value, json};
use std::path::PathBuf;

pub struct AgentPanel {
    pub(crate) root: PathBuf,
    pub(crate) profiles: Vec<Profile>,
    pub(crate) profile: Option<usize>,
    pub(crate) threads: Vec<Thread>,
    pub(crate) active: Option<usize>,
    form: ProfileForm,
    showing_form: bool,
    showing_settings: bool,
    consent_pending: bool,
    draft: Entity<TextareaState>,
    error: Option<String>,
}

impl Focusable for AgentPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.showing_form {
            self.form.focus_handle(cx)
        } else {
            self.active_draft().read(cx).focus_handle(cx)
        }
    }
}

impl AgentPanel {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            root, profiles: Vec::new(), profile: None, threads: Vec::new(), active: None,
            form: ProfileForm::new(window, cx), showing_form: false, showing_settings: false, consent_pending: false,
            draft: new_draft("", window, cx), error: None,
        }
    }

    pub fn set_root(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.root = path;
        cx.notify();
    }

    pub fn attach(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        self.showing_form = false;
        let draft = self.active_draft();
        let current = draft.read(cx).value();
        let value = if current.is_empty() { text } else { format!("{current}\n\n{text}") };
        draft.update(cx, |draft, cx| {
            draft.set_value(value, window, cx);
            draft.focus(window, cx);
        });
        cx.notify();
    }

    pub fn running(&self) -> bool {
        self.consent_pending || self.threads.iter().any(|thread| thread.connection.is_some())
    }

    pub fn dirty(&self, cx: &App) -> bool {
        !self.draft.read(cx).value().is_empty() ||
            self.threads.iter().any(|thread| !thread.draft.read(cx).value().is_empty())
    }

    fn active_draft(&self) -> &Entity<TextareaState> {
        self.active.map_or(&self.draft, |index| &self.threads[index].draft)
    }

    pub(crate) fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(thread) = self.threads.get(index) {
            self.active = Some(index);
            self.error = None;
            self.showing_form = false;
            self.showing_settings = false;
            thread.draft.update(cx, |draft, cx| draft.focus(window, cx));
            cx.notify();
        }
    }

    pub(crate) fn select_by_shortcut(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.consent_pending || self.showing_form || self.threads.get(index).is_none() {
            return false;
        }
        self.select(index, window, cx);
        true
    }

    fn key_action(&mut self, action: &AgentKeyAction, window: &mut Window, cx: &mut Context<Self>) {
        use AgentKeyAction::*;

        if self.showing_form || self.consent_pending || window.active_dialog(cx).is_some() {
            cx.propagate();
            return;
        }
        let draft = self.active_draft().read(cx);
        let draft_focused = draft.focus_handle(cx).is_focused(window);
        if draft_focused && draft.is_composing() {
            cx.propagate();
            return;
        }
        let thread = self.active.and_then(|index| self.threads.get(index).map(|thread| (index, thread)));
        let awaiting_decision = thread.is_some_and(|(_, thread)| !thread.decisions.is_empty());
        match action {
            FocusCompose => self.active_draft().update(cx, |draft, cx| draft.focus(window, cx)),
            AddHarness if !awaiting_decision => self.show_form(window, cx),
            NewThread if !awaiting_decision && self.profile.is_some_and(|index| self.profiles.get(index).is_some()) => {
                self.open(window, cx);
            }
            Send | Stop if draft_focused => {
                let Some((index, thread)) = thread.filter(|(_, thread)| thread.connection.is_some()) else {
                    cx.propagate();
                    return;
                };
                match action {
                    Send if thread.state == SessionState::Ready && !awaiting_decision && !thread.sending => self.send(index, cx),
                    Stop if thread.state == SessionState::Prompting => self.command(index, Connection::cancel, cx),
                    _ => cx.propagate(),
                }
            }
            _ => cx.propagate(),
        }
    }

    pub(crate) fn select_profile(&mut self, index: usize, cx: &mut Context<Self>) {
        self.profile = Some(index);
        self.error = None;
        cx.notify();
    }

    pub(crate) fn show_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.showing_form = true;
        self.error = None;
        self.form.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn choose_executable(&self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false, prompt: Some("Select ACP Harness".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.first() {
                        this.form.set_executable(path, window, cx);
                    }
                }
                Ok(Err(error)) => {
                    this.error = Some(error.to_string());
                    cx.notify();
                }
                _ => {}
            });
        }).detach();
    }

    fn save_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.form.profile(cx) {
            Ok(profile) => {
                if let Some(index) = self.profiles.iter().position(|old| old.name == profile.name) {
                    self.profiles[index] = profile;
                    self.profile = Some(index);
                } else {
                    self.profile = Some(self.profiles.len());
                    self.profiles.push(profile);
                }
                self.showing_form = false;
                self.error = None;
                self.focus_handle(cx).focus(window, cx);
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
        cx.notify();
    }

    pub(crate) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.and_then(|index| self.profiles.get(index)).cloned() else {
            self.show_form(window, cx);
            return;
        };
        self.consent(profile, self.root.clone(), None, window, cx);
    }

    fn reload(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let thread = &self.threads[index];
        if thread.connection.is_none() && thread.load_supported && thread.session_id.is_some() {
            self.consent(thread.profile.clone(), thread.root.clone(), Some(index), window, cx);
        }
    }

    fn consent(
        &mut self, profile: Profile, root: PathBuf, reload: Option<usize>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if self.consent_pending {
            return;
        }
        self.consent_pending = true;
        let bash = if profile.terminal {
            "The harness may request GNU Bash -c. Each command requires separate approval."
        } else {
            "Client Bash access is off."
        };
        let message = format!(
            "{}\nExecutable: {}\nArguments: {:?}\nWorking directory: {}\nEnvironment overrides: {:?}\n\n\
             The harness inherits this application's environment and your OS permissions. \
             It can use its own tools and may send prompts and attachments to its provider.\n{bash}",
            profile.name, profile.executable.display(), profile.args, root.display(), profile.env,
        );
        let answer = window.prompt(PromptLevel::Warning, "Start ACP harness?", Some(&message), &["Cancel", "Start"], cx);
        cx.spawn_in(window, async move |this, cx| {
            let approved = matches!(answer.await, Ok(1));
            let _ = this.update_in(cx, |this, window, cx| {
                this.consent_pending = false;
                if approved {
                    this.connect(profile, root, reload, window, cx);
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn connect(
        &mut self, profile: Profile, root: PathBuf, reload: Option<usize>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let resume_id = reload.and_then(|index| self.threads[index].session_id.clone());
        let connection = match Connection::open(profile.clone(), root.clone(), resume_id) {
            Ok(connection) => connection,
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                return;
            }
        };
        let events = connection.events();
        let index = if let Some(index) = reload {
            let thread = &mut self.threads[index];
            thread.connection = Some(connection);
            thread.state = SessionState::Starting;
            thread.replay = Some(History::new(profile.limits.history_bytes));
            index
        } else {
            let mut initial = String::new();
            if self.active.is_none() {
                initial = self.draft.read(cx).value().to_string();
                self.draft.update(cx, |draft, cx| draft.set_value("", window, cx));
            }
            let draft = new_draft(&initial, window, cx);
            let history = History::new(profile.limits.history_bytes);
            self.threads.push(Thread {
                profile, root, connection: Some(connection), state: SessionState::Starting, history, draft,
                session_id: None, load_supported: false, replay: None, settings: Value::Null, auth: Vec::new(),
                decisions: Default::default(), sending: false,
            });
            self.threads.len() - 1
        };
        self.select(index, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this.update_in(cx, |this, window, cx| this.event(index, event, window, cx)).is_err() {
                    break;
                }
            }
        }).detach();
    }

    fn event(&mut self, index: usize, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.get_mut(index) else { return };
        match event {
            Event::State(state) => {
                if matches!(state, SessionState::Closed | SessionState::Failed(_) | SessionState::Unknown(_)) {
                    thread.connection = None;
                    thread.decisions.clear();
                    thread.replay.take();
                    thread.sending = false;
                }
                thread.state = state;
            }
            Event::Authenticate(methods) => thread.auth = methods,
            Event::Ready { session_id, load_supported, settings, replayed } => {
                thread.session_id = Some(session_id);
                thread.load_supported = load_supported;
                thread.settings = settings;
                thread.auth.clear();
                if replayed {
                    if let Some(history) = thread.replay.take() {
                        thread.history = history;
                    }
                }
            }
            Event::Sent(text) => {
                if thread.draft.read(cx).value().as_ref() == text {
                    thread.draft.update(cx, |draft, cx| draft.set_value("", window, cx));
                }
                thread.history.text("You", text);
            }
            Event::Update(update) => {
                match update["sessionUpdate"].as_str() {
                    Some("config_option_update") => thread.settings["configOptions"] = update["configOptions"].clone(),
                    Some("current_mode_update") if thread.settings["modes"].is_object() => {
                        thread.settings["modes"]["currentModeId"] = update["currentModeId"].clone();
                    }
                    _ => {}
                }
                thread.replay.as_mut().unwrap_or(&mut thread.history).update(update);
            }
            Event::Permission { token, tool_call, options } => {
                thread.decisions.insert(token, Decision::Tool { tool: tool_call, options });
            }
            Event::BashPermission { token, offer } => {
                thread.decisions.insert(token, Decision::Bash(offer));
            }
            Event::DecisionClosed(token) => {
                thread.decisions.remove(&token);
                if self.active == Some(index) && !self.showing_form {
                    thread.draft.update(cx, |draft, cx| draft.focus(window, cx));
                }
            }
            Event::TerminalOutput { id, output } => thread.history.terminal(&id, output),
            Event::Finished(reason) => {
                thread.sending = false;
                thread.history.text("Turn finished", reason);
            }
            Event::Error(error) => {
                thread.sending = false;
                thread.history.text("Error", error);
            }
        }
        cx.notify();
    }

    fn send(&mut self, index: usize, cx: &mut Context<Self>) {
        let thread = &mut self.threads[index];
        if thread.sending || thread.state != SessionState::Ready {
            return;
        }
        let text = thread.draft.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.error = Some("Write a message before sending".into());
        } else if let Some(connection) = &thread.connection {
            match connection.prompt(text) {
                Ok(()) => {
                    thread.sending = true;
                    self.error = None;
                }
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        }
        cx.notify();
    }

    pub(crate) fn command(
        &mut self, index: usize, call: impl FnOnce(&Connection) -> anyhow::Result<()>, cx: &mut Context<Self>,
    ) {
        if let Some(connection) = self.threads.get(index).and_then(|thread| thread.connection.as_ref()) {
            self.error = call(connection).err().map(|error| format!("{error:#}"));
            cx.notify();
        }
    }

    fn form_view(&self, cx: &Context<Self>) -> AnyElement {
        v_flex().size_full().min_h_0()
            .child(h_flex().justify_between().gap_2().border_b_1().border_color(cx.theme().border).px_3().py_2()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Harness profile"))
                .child(Button::new("agent-form-cancel").ghost().xsmall().label("Cancel")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.showing_form = false;
                        this.error = None;
                        this.focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }))))
            .child(v_flex().id("agent-form-fields").flex_1().min_h_0().gap_2().p_3()
                .child(self.form.render(Button::new("agent-executable-picker").ghost().small()
                    .icon(Icon::new(IconName::FolderOpen).size(px(14.))).tooltip("Choose Executable…")
                    .accessibility_label("Choose Executable")
                    .on_click(cx.listener(|this, _, window, cx| this.choose_executable(window, cx))), cx))
                .child(Checkbox::new("agent-bash").label("Allow the harness to request GNU Bash -c")
                    .checked(self.form.terminal).on_change(cx.listener(|this, checked, _, cx| {
                        this.form.terminal = *checked;
                        cx.notify();
                    })))
                .overflow_y_scrollbar())
            .child(h_flex().justify_end().px_3().py_2().border_t_1().border_color(cx.theme().border)
                .child(Button::new("agent-form-save").primary().small().label("Save Harness")
                    .on_click(cx.listener(|this, _, window, cx| this.save_profile(window, cx)))))
            .into_any_element()
    }

    fn decisions_view(&self, index: usize, cx: &Context<Self>) -> impl IntoElement {
        v_flex().gap_2().children(self.threads[index].decisions.iter().map(|(&token, decision)| {
            let (summary, choices) = match decision {
                Decision::Tool { tool, options } => {
                    let summary = format!("{} · {}\n{}", self.threads[index].profile.name,
                        tool["title"].as_str().unwrap_or("Tool permission"),
                        serde_json::to_string_pretty(tool).unwrap_or_default());
                    let choices: Vec<_> = options.iter().map(|option| {
                        (format!("{} ({})", option.name, option.kind), option.option_id.clone())
                    }).collect();
                    (summary, choices)
                }
                Decision::Bash(offer) => {
                    let summary = format!(
                        "{} requests GNU Bash\n{} --noprofile --norc -c\nWorking directory: {}\n\
                         Script:\n{}\nArguments after script: {:?}\nEnvironment overrides: {:?}\n\
                         Base environment: PATH, HOME, USERPROFILE, SystemRoot, SystemDrive, TEMP, TMP, LANG, LC_ALL\n\
                         Output budget: {} bytes",
                        self.threads[index].profile.name, offer.bash.display(), offer.cwd.display(),
                        offer.script, offer.args, offer.env, offer.output_limit,
                    );
                    (summary, vec![("Run once".into(), "run".into())])
                }
            };
            v_flex().id(("agent-decision", token as usize)).gap_1().px_2().py_1()
                .border_l_2().border_color(cx.theme().warning)
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(cx.theme().warning)
                    .child("Decision required"))
                .child(div().id("decision-summary").max_h(px(100.)).text_sm()
                    .whitespace_normal().child(summary).overflow_y_scrollbar())
                .child(h_flex().flex_wrap().gap_1()
                    .child(Button::new("cancel").small().label("Cancel request")
                        .on_click(cx.listener(move |this, _, _, cx| this.command(index, |c| c.decide(token, None), cx))))
                    .children(choices.into_iter().enumerate().map(|(i, (name, id))| {
                        Button::new(("choice", i)).small().label(name)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.command(index, |c| c.decide(token, Some(id.clone())), cx);
                            }))
                    })))
        }))
    }

    fn settings_view(&self, index: usize, cx: &Context<Self>) -> impl IntoElement {
        let thread = &self.threads[index];
        let enabled = thread.state == SessionState::Ready;
        let modes = &thread.settings["modes"];
        let current_mode = modes["currentModeId"].as_str();
        let mode_buttons = modes["availableModes"].as_array().into_iter().flatten().enumerate().filter_map(|(i, mode)| {
            let id = mode["id"].as_str()?.to_owned();
            let name = mode["name"].as_str().unwrap_or(&id).to_owned();
            let selected = Some(id.as_str()) == current_mode;
            Some(Button::new(("agent-mode", i)).small()
                .ghost().label(name).selected(selected)
                .disabled(!enabled || selected)
                .on_click(cx.listener(move |this, _, _, cx| this.command(index, |c| c.set_mode(id.clone()), cx))))
        });
        let config = thread.settings["configOptions"].as_array().into_iter().flatten().enumerate()
            .filter_map(|(i, option)| {
                let id = option["id"].as_str()?.to_owned();
                let current = &option["currentValue"];
                let name = option["name"].as_str().unwrap_or(&id).to_owned();
                let values: Vec<(String, Value)> = if option["type"] == "boolean" {
                    vec![("Off".into(), json!(false)), ("On".into(), json!(true))]
                } else {
                    option["options"].as_array().into_iter().flatten().flat_map(|item| {
                        item["options"].as_array().map_or_else(|| std::slice::from_ref(item), Vec::as_slice)
                    }).filter_map(|item| Some((item["name"].as_str()?.to_owned(), item["value"].clone()))).collect()
                };
                Some(h_flex().id(("agent-config", i)).flex_wrap().items_center().gap_1().child(name)
                    .children(values.into_iter().enumerate().map(|(j, (name, value))| {
                        let selected = *current == value;
                        let id = id.clone();
                        Button::new(("value", j)).ghost().small().label(name).selected(selected)
                            .disabled(!enabled || selected)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.command(index, |c| c.configure(id.clone(), value.clone()), cx);
                            }))
                    })))
            });
        v_flex().gap_1()
            .child(h_flex().flex_wrap().gap_1().children(mode_buttons))
            .children(config)
    }

    fn thread_view(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let thread = &self.threads[index];
        let active = thread.connection.is_some();
        let reload = !active && thread.load_supported && thread.session_id.is_some();
        let settings = !thread.settings["modes"]["availableModes"].as_array().is_none_or(Vec::is_empty)
            || !thread.settings["configOptions"].as_array().is_none_or(Vec::is_empty);
        let stopping = thread.state == SessionState::Cancelling;
        let show_stop = stopping || thread.state == SessionState::Prompting;
        let panel = cx.entity().downgrade();
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let controls = h_flex().min_w_0().items_center().gap_2().px_3().py_1().border_b_1().border_color(border)
            .child(div().min_w_0().flex_1().truncate().text_sm().font_weight(FontWeight::MEDIUM)
                .child(format!("{} #{}", thread.profile.name, index + 1)))
            .child(div().text_sm().text_color(muted).child(thread_state_label(&thread.state)))
            .when(active || reload || settings, |row| row.child(
                Button::new("agent-session-menu").ghost().xsmall().compact().size(px(24.))
                    .icon(Icon::new(IconName::Ellipsis).size(px(14.))).tooltip("Thread options")
                    .accessibility_label("Thread options").dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        menu.when(settings, |menu| {
                            let panel = panel.clone();
                            menu.item(PopupMenuItem::new("Session settings").on_click(move |_, _, cx| {
                                let _ = panel.update(cx, |this, cx| {
                                    this.showing_settings = !this.showing_settings;
                                    cx.notify();
                                });
                            }))
                        }).when(active, |menu| {
                            let panel = panel.clone();
                            menu.item(PopupMenuItem::new("Disconnect").on_click(move |_, _, cx| {
                                let _ = panel.update(cx, |this, cx| this.command(index, Connection::close, cx));
                            }))
                        }).when(reload, |menu| {
                            let panel = panel.clone();
                            menu.item(PopupMenuItem::new("Load Session").on_click(move |_, window, cx| {
                                let _ = panel.update(cx, |this, cx| this.reload(index, window, cx));
                            }))
                        })
                    })));
        let auth = thread.auth.iter().enumerate().filter_map(|(i, method)| {
            let id = method["id"].as_str()?.to_owned();
            let name = method["name"].as_str().unwrap_or(&id).to_owned();
            if !matches!(method["type"].as_str(), None | Some("agent")) {
                return None;
            }
            Some(Button::new(("agent-auth", i)).small().label(name)
                .on_click(cx.listener(move |this, _, _, cx| this.command(index, |c| c.authenticate(id.clone()), cx))))
        });
        v_flex().size_full().min_h_0()
            .child(controls)
            .child(v_flex().id(("agent-history", index)).flex_1().min_h_0().gap_2().px_3().py_2()
                .when(thread.history.truncated, |view| view.child(Alert::info("history-truncated", "Earlier history was truncated")))
                .when_some(thread_failure(&thread.state), |view, error| view
                    .child(Alert::error("agent-thread-failure", error.to_owned())))
                .children(thread.history.rows.iter().map(|row| v_flex().gap_1()
                    .child(div().text_sm().text_color(muted).font_weight(FontWeight::MEDIUM).child(row.label.clone()))
                    .child(div().whitespace_normal().child(row.display_text()))))
                .when(thread.state == SessionState::AuthenticationRequired, |view| view
                    .child(h_flex().gap_1().flex_wrap().children(auth)))
                .overflow_y_scrollbar())
            .when(self.showing_settings && settings, |view| view.child(
                div().id("agent-session-settings").max_h(px(120.)).px_3().py_1().border_t_1().border_color(border)
                    .child(self.settings_view(index, cx)).overflow_y_scrollbar()
            ))
            .when(!thread.decisions.is_empty(), |view| view.child(
                div().id("agent-decisions").max_h(relative(0.45)).px_3().py_1().border_t_1().border_color(border)
                    .child(self.decisions_view(index, cx)).overflow_y_scrollbar()
            ))
            .child(v_flex().gap_1().px_3().py_2().border_t_1().border_color(border)
                .child(div().key_context(composer_context())
                    .child(Textarea::new(&thread.draft).h(px(72.)).aria_label("Agent message")))
                .child(h_flex().justify_end().when_else(show_stop, |row| row
                    .child(Button::new("agent-cancel").ghost().xsmall().compact().size(px(24.))
                        .icon(Icon::new(IconName::Square).size(px(14.))).tooltip("Stop").accessibility_label("Stop")
                        .disabled(stopping)
                        .on_click(cx.listener(move |this, _, _, cx| this.command(index, Connection::cancel, cx)))),
                    |row| row.child(Button::new("agent-send").primary().xsmall().compact().size(px(24.))
                        .icon(Icon::new(IconName::ArrowUp).size(px(14.))).tooltip("Send").accessibility_label("Send")
                        .disabled(thread.state != SessionState::Ready || thread.sending)
                        .on_click(cx.listener(move |this, _, _, cx| this.send(index, cx)))))))
            .into_any_element()
    }

    fn draft_view(&self, cx: &Context<Self>) -> AnyElement {
        let current = self.profile.and_then(|i| self.profiles.get(i));
        let panel = cx.entity().downgrade();
        let controls = h_flex().w_full().min_w_0().gap_1().justify_between()
            .when_else(current.is_some(), |row| row
                .child(Button::new("agent-harness-menu").ghost().xsmall().min_w_0().max_w(relative(0.65))
                    .label(current.unwrap().name.clone()).icon(Icon::new(IconName::ChevronDown).size(px(14.)))
                    .tooltip("Choose Harness").dropdown_menu(move |menu, _, cx| {
                        let Some(entity) = panel.upgrade() else { return menu };
                        let this = entity.read(cx);
                        let mut menu = menu;
                        for (i, profile) in this.profiles.iter().enumerate() {
                            let entity = entity.clone();
                            menu = menu.item(PopupMenuItem::new(profile.name.clone()).checked(this.profile == Some(i))
                                .on_click(move |_, _, cx| entity.update(cx, |this, cx| this.select_profile(i, cx))));
                        }
                        menu.separator().item(PopupMenuItem::new("Add Harness").on_click(move |_, window, cx| {
                            entity.update(cx, |this, cx| this.show_form(window, cx));
                        }))
                    }))
                .child(Button::new("agent-start").ghost().xsmall().label("New Thread").disabled(self.consent_pending)
                    .on_click(cx.listener(|this, _, window, cx| this.open(window, cx)))),
                |row| row.child(Button::new("agent-add-harness").ghost().xsmall().label("Add Harness")
                    .on_click(cx.listener(|this, _, window, cx| this.show_form(window, cx)))));
        v_flex().size_full().justify_end().gap_1().p_3()
            .child(div().key_context(composer_context())
                .child(Textarea::new(&self.draft).h(px(90.)).aria_label("Agent message")))
            .child(controls).into_any_element()
    }
}

impl Render for AgentPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = if self.showing_form {
            self.form_view(cx)
        } else if let Some(index) = self.active {
            self.thread_view(index, cx)
        } else {
            self.draft_view(cx)
        };
        v_flex().size_full().min_h_0().key_context("AgentPanel")
            .on_action(cx.listener(Self::key_action))
            .when_some(self.error.clone(), |view, error| {
                view.child(Alert::error("agent-error", error).on_close(cx.listener(|this, _, _, cx| {
                    this.error = None;
                    cx.notify();
                })))
            })
            .child(div().w_full().flex_1().min_w_0().min_h_0().child(content))
    }
}

pub(crate) fn thread_state_label(state: &SessionState) -> &'static str {
    match state {
        SessionState::Starting => "Connecting",
        SessionState::AuthenticationRequired => "Authentication required",
        SessionState::Ready => "Ready",
        SessionState::Prompting => "Running",
        SessionState::Cancelling => "Stopping",
        SessionState::Closing => "Disconnecting",
        SessionState::Closed => "Disconnected",
        SessionState::Failed(_) => "Failed",
        SessionState::Unknown(_) => "Outcome unknown",
    }
}

fn thread_failure(state: &SessionState) -> Option<&str> {
    match state {
        SessionState::Failed(error) | SessionState::Unknown(error) => Some(error),
        _ => None,
    }
}

fn new_draft(text: &str, window: &mut Window, cx: &mut App) -> Entity<TextareaState> {
    cx.new(|cx| TextareaState::new(window, cx).placeholder("Message the agent").default_value(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::{AgentPanel, Decision, History, Thread, h_flex, new_draft, v_flex};
    use crate::{AgentKeyAction, AgentThreads, AgentThreadsAction, AgentThreadsToolbar};
    use gpui_kit::{AppContext, Entity, Focusable, KeyBinding, Modifiers, TestAppContext, VisualTestContext, Window, px, size};
    use gpui_kit::base::Root;
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    use revers_agents::{Limits, Profile, SessionState};
    use serde_json::Value;
    use std::path::PathBuf;
    use std::{cell::Cell, rc::Rc};

    #[gpui_kit::test]
    fn attachment_stays_in_the_visible_draft_and_root_changes_only_for_new_threads(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let old_root = std::env::current_dir().unwrap();
        let new_root = old_root.join("next-project");
        let original = old_root.clone();
        let window = cx.add_window(move |window, cx| AgentPanel::new(original, window, cx));
        window.update(cx, |panel, window, cx| {
            panel.attach("Selected source Ω".into(), window, cx);
            panel.attach("Another attachment".into(), window, cx);
            assert!(panel.dirty(cx));
            assert!(!panel.running());
            assert_eq!(panel.draft.read(cx).value().as_ref(), "Selected source Ω\n\nAnother attachment");
            let draft = new_draft("", window, cx);
            panel.threads.push(Thread {
                profile: Profile { name: "Fixture".into(), executable: PathBuf::new(), args: Vec::new(),
                    env: Default::default(), terminal: false, limits: Limits::default() },
                root: old_root.clone(), draft, history: History::new(Limits::default().history_bytes),
                connection: None, state: SessionState::Ready, session_id: None, load_supported: false,
                replay: None, settings: Value::Null, auth: Vec::new(), decisions: Default::default(), sending: false,
            });
            panel.select(0, window, cx);
            panel.set_root(new_root.clone(), cx);
            panel.attach("Active thread attachment".into(), window, cx);
            assert_eq!(panel.active_draft().read(cx).value().as_ref(), "Active thread attachment");
            assert_eq!(panel.threads[0].root, old_root);
            assert_eq!(panel.root, new_root);
            assert!(panel.threads[0].history.rows.is_empty());
        }).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.draw(cx).clear(cx);
            assert!(window.find("agent-send").visible());
        }).unwrap();
    }

    #[gpui_kit::test]
    fn filtering_preserves_the_original_thread_and_its_draft(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.bind_keys([
                KeyBinding::new("f8", AgentKeyAction::NextVisibleThread, Some("AgentThreads")),
                KeyBinding::new("ctrl-enter", AgentKeyAction::Send, Some("AgentCompose")),
                KeyBinding::new("ctrl-n", AgentKeyAction::NewThread, Some("AgentPanel")),
            ]);
        });
        let project = std::env::current_dir().unwrap().join("first").join("fixture");
        let other = project.parent().unwrap().parent().unwrap().join("second").join("fixture");
        let actions = Rc::new(Cell::new(0));
        let recorded = actions.clone();
        let mut panel = None;
        let mut threads_view = None;
        let handle = cx.add_window(|window, cx| {
            let agent = cx.new(|cx| AgentPanel::new(project.clone(), window, cx));
            let threads = cx.new(|cx| {
                let mut threads = AgentThreads::new(agent.clone());
                threads.set_toolbar_external(true, cx);
                threads
            });
            let toolbar = cx.new(|_| AgentThreadsToolbar::new(threads.clone()));
            threads_view = Some(threads.clone());
            let view = cx.new(|cx| {
                cx.subscribe(&threads, move |_: &mut TestPanes, _, &AgentThreadsAction::ShowAgent, _| {
                    recorded.set(recorded.get() + 1);
                }).detach();
                TestPanes { agent: agent.clone(), threads, toolbar }
            });
            panel = Some(agent);
            Root::new(view, window, cx)
        });
        let panel = panel.unwrap();
        let threads = threads_view.unwrap();
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        visual.simulate_resize(size(px(720.), px(480.)));
        draw(&mut visual);
        visual.update(|window, cx| window.click("add-harness", cx));
        draw(&mut visual);
        visual.update(|window, cx| {
            assert!(panel.read(cx).showing_form);
            assert!(panel.read(cx).form.focus_handle(cx).is_focused(window));
            panel.update(cx, |panel, cx| panel.form.set_executable(&project.join("local-fixture"), window, cx));
        });
        visual.simulate_input("Local fixture");
        let args = visual.update(|window, _| window.find_by_label("Arguments as a JSON array").bounds().center());
        visual.simulate_click(args, Modifiers::none());
        visual.simulate_keystrokes("secondary-a");
        visual.simulate_input("{invalid");
        draw(&mut visual);
        visual.update(|window, cx| window.click("agent-form-save", cx));
        draw(&mut visual);
        visual.update(|window, cx| {
            let agent = panel.read(cx);
            assert!(agent.error.as_deref().unwrap().starts_with("Arguments must be a JSON string array"));
            assert!(agent.profiles.is_empty() && !agent.running());
            let cancel = window.find("agent-form-cancel");
            assert!(cancel.visible(), "Invalid form Cancel at {:?} in {:?}", cancel.bounds(), window.viewport_size());
            window.click("agent-form-cancel", cx);
        });
        draw(&mut visual);
        visual.update(|window, cx| window.click("add-harness", cx));
        draw(&mut visual);
        visual.update(|window, cx| {
            assert_eq!(window.find_by_label("Harness name").value(), Some("Local fixture"));
            assert_eq!(window.find_by_label("Arguments as a JSON array").value(), Some("{invalid"));
            assert!(panel.read(cx).form.focus_handle(cx).is_focused(window));
            let cancel = window.find("agent-form-cancel");
            assert!(cancel.visible(), "Reopened form Cancel at {:?} in {:?}", cancel.bounds(), window.viewport_size());
            window.click("agent-form-cancel", cx);
        });
        draw(&mut visual);
        assert_eq!(actions.get(), 2);
        visual.update(|window, cx| panel.update(cx, |panel, cx| {
            for (root, draft) in [(project.clone(), "First draft"), (other.clone(), "Second draft")] {
                panel.threads.push(Thread {
                    profile: Profile { name: "Local".into(), executable: PathBuf::new(), args: Vec::new(),
                        env: Default::default(), terminal: false, limits: Limits::default() },
                    root, draft: new_draft(draft, window, cx), history: History::new(Limits::default().history_bytes),
                    connection: None, state: SessionState::Ready, session_id: None, load_supported: false,
                    replay: None, settings: Value::Null, auth: Vec::new(), decisions: Default::default(), sending: false,
                });
            }
            panel.select(0, window, cx);
        }));
        draw(&mut visual);
        let search = visual.update(|window, _| {
            assert_eq!(window.find_all_by_label("Search threads").len(), 1);
            window.find_by_label("Search threads").bounds().center()
        });
        visual.simulate_click(search, Modifiers::none());
        visual.simulate_input("second");
        draw(&mut visual);
        visual.update(|window, cx| {
            assert_eq!(panel.read(cx).active, Some(0));
            assert!(window.try_find_by_label("Local #1 · Ready").is_none());
            assert!(window.find_by_label("Local #2 · Ready").visible());
        });
        visual.simulate_keystrokes("f8");
        draw(&mut visual);
        visual.update(|window, cx| {
            let panel = panel.read(cx);
            assert!(panel.focus_handle(cx).is_focused(window));
            assert_eq!(panel.active, Some(1));
            assert_eq!(panel.active_draft().read(cx).value().as_ref(), "Second draft");
        });
        visual.simulate_keystrokes("enter");
        draw(&mut visual);
        visual.update(|_, cx| panel.update(cx, |panel, cx| {
            let draft = panel.active_draft().read(cx).value();
            assert!(draft.contains('\n'));
            assert_eq!(draft.replace('\n', ""), "Second draft");
            let thread = &mut panel.threads[1];
            thread.decisions.insert(1, Decision::Tool { tool: Value::Null, options: Vec::new() });
            panel.profiles.push(thread.profile.clone());
            panel.profile = Some(0);
            cx.notify();
        }));
        draw(&mut visual);
        visual.simulate_keystrokes("ctrl-enter ctrl-n");
        draw(&mut visual);
        assert!(cx.pending_prompt().is_none());
        visual.update(|_, cx| panel.update(cx, |panel, cx| {
            assert_eq!(panel.active, Some(1));
            assert!(!panel.threads[1].sending);
            assert!(panel.threads[1].decisions.remove(&1).is_some());
            assert_eq!(panel.threads[0].draft.read(cx).value().as_ref(), "First draft");
            assert_eq!(panel.threads[1].draft.read(cx).value().replace('\n', ""), "Second draft");
            cx.notify();
        }));
        visual.update(|_, cx| threads.update(cx, |threads, cx| threads.set_toolbar_external(false, cx)));
        draw(&mut visual);
        let search = visual.update(|window, _| {
            assert_eq!(window.find_all_by_label("Search threads").len(), 1);
            let search = window.find_by_label("Search threads");
            assert_eq!(search.value(), Some("second"));
            search.bounds().center()
        });
        visual.simulate_click(search, Modifiers::none());
        visual.simulate_keystrokes("secondary-a backspace");
        draw(&mut visual);
        visual.update(|window, cx| {
            assert!(window.try_find_by_label("Local #1 · Ready").is_some());
            assert_eq!(panel.read(cx).active, Some(1));
        });
        assert_eq!(actions.get(), 3);
    }

    struct TestPanes {
        agent: Entity<AgentPanel>,
        threads: Entity<AgentThreads>,
        toolbar: Entity<AgentThreadsToolbar>,
    }

    impl gpui_kit::Render for TestPanes {
        fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl gpui_kit::IntoElement {
            use gpui_kit::{ParentElement, Styled, div};
            v_flex().size_full()
                .child(div().w(px(300.)).child(self.toolbar.clone()))
                .child(h_flex().w_full().flex_1().min_h_0()
                    .child(div().w(px(300.)).h_full().child(self.threads.clone()))
                    .child(div().flex_1().min_w_0().h_full().child(self.agent.clone())))
        }
    }

    fn draw(visual: &mut VisualTestContext) {
        for _ in 0..2 {
            visual.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
            visual.run_until_parked();
        }
    }
}

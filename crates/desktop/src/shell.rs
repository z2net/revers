use std::path::PathBuf;
use std::time::Duration;

use boltz_terminal::{PathStyle, Shell, TerminalBuilder, TerminalMode, TerminalSettings, TerminalView};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, IconName, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sysinfo::{ProcessStatus, ProcessesToUpdate, System};

use crate::workspace::keymap_actions::terminal::BashAction;

mod script;
mod script_process;
pub use script::ScriptOutput;
pub(crate) use script::{ReadTaskContext, SourceContext, TaskContext, TaskSelection};

#[cfg(test)]
mod script_tests;
#[cfg(test)]
mod tests;

pub fn init(cx: &mut App) {
    cx.set_global(TerminalSettings {
        shell_integration: false, osc52_clipboard: false, ..TerminalSettings::default()
    });
    boltz_terminal::init(cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Starting,
    Running,
    Stopping,
}

pub struct BashPanel {
    root: PathBuf,
    program: Option<PathBuf>,
    view: Option<Entity<TerminalView>>,
    selecting_program: bool,
    terminal_selected: bool,
    _observe_terminal: Option<Subscription>,
    focus: FocusHandle,
    state: State,
    status: String,
    details: String,
    task: Option<Task<()>>,
}

impl Focusable for BashPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view.as_ref().map_or_else(|| self.focus.clone(), |view| view.read(cx).focus_handle(cx))
    }
}

impl BashPanel {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            root, program: None, view: None, selecting_program: false, terminal_selected: false, _observe_terminal: None,
            focus: cx.focus_handle(),
            state: State::Idle, status: String::new(), details: String::new(), task: None,
        }
    }

    pub fn set_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.root = root;
        cx.notify();
    }

    pub fn running(&self) -> bool {
        self.state != State::Idle
    }

    pub fn program(&self) -> Option<&std::path::Path> {
        self.program.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn terminal_for_test(&self, cx: &App) -> Option<Entity<boltz_terminal::Terminal>> {
        self.view.as_ref().map(|view| view.read(cx).terminal().clone())
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running() || self.selecting_program { return }
        self.selecting_program = true;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false, prompt: Some("Choose Bash".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.selecting_program = false;
                match result {
                    Ok(Ok(Some(paths))) if this.state == State::Idle => {
                        this.program = paths.into_iter().next();
                    }
                    Ok(Err(error)) => this.status = error.to_string(),
                    _ => {}
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running() || self.selecting_program {
            return;
        }
        self.state = State::Starting;
        self.status = "Starting Bash…".into();
        self.focus.focus(window, cx);
        let path = self.program.clone();
        let cwd = self.root.clone();
        let window_id = window.window_handle().window_id().as_u64();
        let resolve = cx.background_spawn(async move { revers_bash::resolve_with(path.as_deref()) });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let (completion, exited) = async_channel::bounded(1);
            let result = async {
                let bash = resolve.await?;
                let program = bash.path.to_str().ok_or_else(|| anyhow::anyhow!("Bash path is not UTF-8"))?;
                let shell = Shell::WithArguments {
                    program: program.into(),
                    args: ["--noprofile", "--norc", "-i"].into_iter().map(String::from).collect(),
                    title_override: None,
                };
                let builder = cx.update(|_, cx| {
                    let settings = TerminalSettings::get_global(cx);
                    let mut env = settings.env.clone();
                    if !env.keys().any(|name| revers_bash::is_path_variable(name))
                        && let Some(path) = bash.bundled_child_path(std::env::var_os("PATH").as_deref())?
                    {
                        let path = path.into_string().map_err(|_| anyhow::anyhow!("Bash child PATH is not UTF-8"))?;
                        env.insert("PATH".into(), path);
                    }
                    Ok::<_, anyhow::Error>(TerminalBuilder::new(
                        Some(cwd.clone()), TerminalMode::interactive_with_completion(completion), shell,
                        env, settings.cursor_shape, settings.alternate_scroll,
                        settings.max_scroll_history_lines, settings.path_hyperlink_regexes.clone(),
                        Duration::from_millis(settings.path_hyperlink_timeout_ms), false, window_id,
                        cx, Vec::new(), PathStyle::local(),
                    ))
                })??.await?;
                Ok::<_, anyhow::Error>((builder, bash.version))
            }.await;
            let started = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok((builder, version)) => {
                        let terminal = cx.new(|cx| builder.subscribe(cx));
                        let view = cx.new(|cx| TerminalView::new(terminal.clone(), cx));
                        this.terminal_selected = false;
                        this._observe_terminal = Some(cx.subscribe(&terminal, |this, terminal, event, cx| {
                            if matches!(event, boltz_terminal::Event::SelectionsChanged | boltz_terminal::Event::OutputReplaced) {
                                let selected = terminal.read(cx).last_content().selection.is_some();
                                if selected != this.terminal_selected {
                                    this.terminal_selected = selected;
                                    cx.notify();
                                }
                            }
                        }));
                        if this.focus.contains_focused(window, cx) {
                            view.read(cx).focus_handle(cx).focus(window, cx);
                        }
                        this.view = Some(view);
                        this.state = State::Running;
                        this.details = format!("{version} · {}", revers_views::display_path(&cwd));
                        this.status.clear();
                    }
                    Err(error) => {
                        this.state = State::Idle;
                        this.status = format!("{error:#}");
                    }
                }
                cx.notify();
                this.state == State::Running
            }).unwrap_or(false);
            if started {
                let status = match exited.recv().await {
                    Ok(Some(status)) => format!("Bash exited ({status})"),
                    Ok(None) => "Bash exited".into(),
                    Err(_) => "Bash exit status unavailable".into(),
                };
                let _ = this.update_in(cx, |this, _, cx| this.finished(status, cx));
            }
        }));
        cx.notify();
    }

    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state != State::Running {
            return;
        }
        let Some(view) = &self.view else { return };
        let terminal = view.read(cx).terminal().clone();
        let process = terminal.read(cx).pid().and_then(|pid| {
            let mut system = System::new().ok()?;
            system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
            let started = system.process(pid)?.start_time();
            Some((system, pid, started))
        });
        terminal.update(cx, |terminal, _| terminal.kill());
        view.update(cx, |view, cx| view.set_read_only(true, cx));
        self.state = State::Stopping;
        self.status = "Stopping Bash…".into();
        // The PTY shuts down before the child watcher can report a forced exit.
        // Observe the child separately before accepting the next Start.
        let executor = cx.background_executor().clone();
        let stop = executor.clone().spawn(async move {
            let Some((mut system, pid, started)) = process else { return "Bash was disconnected".into() };
            let filter = [pid];
            loop {
                system.refresh_processes(ProcessesToUpdate::Some(&filter), true);
                if system.process(pid).is_none_or(|process| process.start_time() != started
                    || matches!(process.status(), ProcessStatus::Zombie | ProcessStatus::Dead))
                {
                    return "Bash stopped".into();
                }
                executor.timer(Duration::from_millis(100)).await;
            }
        });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let status = stop.await;
            let _ = this.update_in(cx, |this, _, cx| this.finished(status, cx));
        }));
        cx.notify();
    }

    fn finished(&mut self, status: String, cx: &mut Context<Self>) {
        if let Some(view) = &self.view {
            let terminal = view.read(cx).terminal().clone();
            terminal.update(cx, |terminal, _| terminal.release_pty_resources());
            view.update(cx, |view, cx| view.set_read_only(true, cx));
        }
        self.state = State::Idle;
        self.status = status;
        cx.notify();
    }

    fn use_default(&mut self, cx: &mut Context<Self>) {
        if !self.running() && !self.selecting_program && self.program.take().is_some() {
            cx.notify();
        }
    }

    fn key_action(&mut self, action: &BashAction, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.contains_focused(window, cx) || window.active_dialog(cx).is_some() {
            cx.propagate();
            return;
        }
        match action {
            BashAction::Focus => self.focus_handle(cx).focus(window, cx),
            BashAction::Choose => self.choose(window, cx),
            BashAction::UseDefault => self.use_default(cx),
            BashAction::Start => self.start(window, cx),
            BashAction::Stop => self.stop(window, cx),
            BashAction::PasteText if self.state == State::Running => {
                let focus = self.focus_handle(cx);
                if focus.is_focused(window) {
                    focus.dispatch_action(&boltz_terminal::Paste, window, cx);
                } else {
                    cx.propagate();
                }
            }
            BashAction::PasteText => cx.propagate(),
        }
    }
}

impl Render for BashPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.running();
        let selecting_program = self.selecting_program;
        let choose = cx.weak_entity();
        let reset = choose.clone();
        let selected = self.program.is_some();
        let location = if self.details.is_empty() {
            self.program.as_ref().map_or_else(|| revers_views::display_path(&self.root), |program| {
                format!("{} · {}", revers_views::display_path(program), revers_views::display_path(&self.root))
            })
        } else {
            self.details.clone()
        };
        let menu = Button::new("bash-settings").ghost().small().icon(IconName::Ellipsis)
            .tooltip("Bash options").accessibility_label("Bash options")
            .dropdown_menu(move |menu, _, _| {
                let (choose, reset) = (choose.clone(), reset.clone());
                menu.item(PopupMenuItem::new("Choose Bash…").disabled(busy || selecting_program).on_click(move |_, window, cx| {
                    let _ = choose.update(cx, |panel, cx| panel.choose(window, cx));
                })).item(PopupMenuItem::new("Use Default Bash").disabled(busy || selecting_program || !selected)
                    .on_click(move |_, _, cx| {
                        let _ = reset.update(cx, BashPanel::use_default);
                    }))
            });
        let mut terminal_context = KeyContext::default();
        terminal_context.add("Terminal");
        if self.terminal_selected { terminal_context.add("selection"); }
        v_flex().size_full().track_focus(&self.focus).key_context("BashPanel")
            .on_action(cx.listener(Self::key_action))
            .capture_action(cx.listener(|this, _: &boltz_terminal::Paste, _, cx| {
                if this.state == State::Running { cx.propagate(); }
            }))
            .child(h_flex().h(px(32.)).gap_1().px_2()
                .child(div().id("bash-status").min_w_0().flex_1().truncate().text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(if self.status.is_empty() { location.clone() } else { self.status.clone() })
                    .tooltip({
                        let description = if self.status.is_empty() { location } else { format!("{} · {location}", self.status) };
                        move |window, cx| Tooltip::new(description.clone()).build(window, cx)
                    }))
                .child(if busy {
                    Button::new("stop-bash").ghost().small().icon(IconName::Square).tooltip("Stop Bash")
                        .accessibility_label("Stop Bash").disabled(self.state != State::Running)
                        .on_click(cx.listener(|this, _, window, cx| this.stop(window, cx)))
                } else {
                    Button::new("start-bash").ghost().small().icon(IconName::Play).label("Start Bash")
                        .disabled(selecting_program)
                        .tooltip("Start Bash").on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))
                }).child(menu))
            .when_some(self.view.clone(), |panel, view| {
                panel.child(div().flex_1().min_h_0().key_context(terminal_context).child(view))
            })
    }
}

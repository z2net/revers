mod environment;
mod launch_form;
mod tasks;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use boltz_terminal::TerminalSettings;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::label::Label;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use tokio::sync::oneshot;

use super::script_process::{OUTPUT_LIMIT, Output, Progress, execute, execute_command};
use crate::source::SourceFile;
use crate::settings::EnvironmentDestination;
use self::environment::EnvironmentRun;
use self::launch_form::LaunchForm;
use self::tasks::ProjectTasks;
pub(crate) use self::tasks::{ReadTaskContext, SourceContext, TaskContext, TaskSelection};

enum LocalRun {
    Script { file: SourceFile, program: Option<PathBuf> },
    Task(tokio::process::Command),
}

pub struct ScriptOutput {
    editor: Option<Entity<EditorState>>,
    path: Option<PathBuf>,
    status: String,
    error: bool,
    truncated: bool,
    stop: Option<oneshot::Sender<()>>,
    task: Option<Task<()>>,
    root: PathBuf,
    destination: EnvironmentDestination,
    form: Option<LaunchForm>,
    form_pending: bool,
    form_revision: u64,
    cancel_focus: FocusHandle,
    review_error: Option<String>,
    environment: EnvironmentRun,
    project_tasks: ProjectTasks,
}

impl ScriptOutput {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { editor: None, path: None, status: String::new(), error: false, truncated: false, stop: None, task: None,
            root: PathBuf::new(), destination: EnvironmentDestination::Local, form: None, form_pending: false,
            form_revision: 0, cancel_focus: cx.focus_handle(), review_error: None, environment: EnvironmentRun::default(),
            project_tasks: ProjectTasks::default() }
    }

    pub fn running(&self) -> bool {
        self.task.is_some() || self.environment.active()
    }

    #[cfg(all(test, windows))]
    pub(crate) fn test_run_output(&self, cx: &App) -> (&str, String) {
        let output = self.editor.as_ref().map(|editor| editor.read(cx).text().to_string()).unwrap_or_default();
        (&self.status, output)
    }

    pub(crate) fn set_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if self.root != root {
            self.root = root;
            self.cancel_environment_review(cx);
            self.cancel_task_review(cx);
        }
    }

    pub(crate) fn set_destination(&mut self, destination: EnvironmentDestination, cx: &mut Context<Self>) {
        self.destination = destination;
        self.cancel_environment_review(cx);
        self.cancel_task_review(cx);
    }

    pub(crate) fn is_local_destination(&self) -> bool {
        matches!(self.destination, EnvironmentDestination::Local)
    }

    pub fn start(
        &mut self, file: SourceFile, program: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>,
    ) -> bool {
        if self.running() {
            return false;
        }
        self.clear_project_task_output();
        self.cancel_task_review(cx);
        self.start_local(LocalRun::Script { file, program }, window, cx)
    }

    fn start_local(&mut self, run: LocalRun, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.environment = EnvironmentRun::default();
        let editor = cx.new(|cx| EditorState::new(window, cx).language("text").line_number(false));
        self.editor = Some(editor.clone());
        let (path, status) = match &run {
            LocalRun::Script { file, .. } => (file.path.clone(), "Checking saved script…"),
            LocalRun::Task(_) => (self.root.join(tasks::TASK_FILE), "Starting task…"),
        };
        self.path = Some(path);
        self.status = status.into();
        self.error = false;
        self.truncated = false;
        let (send, receive) = async_channel::bounded(1);
        let (stop, cancelled) = oneshot::channel();
        let output = Arc::new(Mutex::new(Output::new(OUTPUT_LIMIT)));
        let worker_output = output.clone();
        let worker = std::thread::Builder::new().name("revers-script".into()).spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread().enable_all().build()
                .map_err(anyhow::Error::from)
                .and_then(|runtime| runtime.block_on(async {
                    match run {
                        LocalRun::Script { file, program } => execute(file, program.as_deref(), cancelled, &worker_output, &send).await,
                        LocalRun::Task(command) => execute_command(command, cancelled, &worker_output, &send).await,
                    }
                }));
            let _ = send.send_blocking(Progress::Finished(result.map_err(|error| format!("{error:#}"))));
        });
        if let Err(error) = worker {
            self.status = format!("Cannot create the Run worker: {error}");
            self.project_task_did_not_start();
            self.error = true;
            cx.notify();
            return true;
        }
        self.stop = Some(stop);
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Ok(progress) = receive.recv().await {
                let result = this.update_in(cx, |this, window, cx| {
                    if let Progress::Running = progress {
                        this.project_task_started();
                        if this.stop.is_some() {
                            this.status = "Running…".into();
                        }
                        cx.notify();
                        return false;
                    }
                    let (text, truncated) = {
                        let output = output.lock().expect("Run output lock");
                        (output.text(), output.truncated)
                    };
                    this.truncated = truncated;
                    editor.update(cx, |state, cx| {
                        if state.text() != text.as_str() {
                            state.set_value(text, window, cx);
                        }
                    });
                    if let Progress::Finished(result) = progress {
                        this.project_task_did_not_start();
                        this.error = result.is_err();
                        this.status = result.unwrap_or_else(|error| error);
                        this.stop = None;
                        this.task = None;
                        cx.notify();
                        true
                    } else {
                        cx.notify();
                        false
                    }
                });
                if result.unwrap_or(true) {
                    break;
                }
            }
        }));
        cx.notify();
        true
    }

    pub(crate) fn stop(&mut self, cx: &mut Context<Self>) {
        if self.environment.active() {
            self.stop_environment(cx);
            return;
        }
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
            self.status = "Stopping…".into();
            cx.notify();
        }
    }
}

impl Render for ScriptOutput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let terminal = TerminalSettings::get_global(cx);
        let destination = match &self.destination {
            EnvironmentDestination::Local => "Local (host)".into(),
            EnvironmentDestination::Isolated(profile) => format!("Isolated · {}", profile.summary().name),
            EnvironmentDestination::Unavailable { name, reason } => format!("{name} · {reason}"),
        };
        let tasks = self.render_project_tasks(cx);
        let can_choose = tasks.is_none() && !self.running() && !self.form_pending && self.form.is_none()
            && matches!(self.destination, EnvironmentDestination::Isolated(_));
        let panel = v_flex().size_full().min_h_0().key_context("Run")
            .child(h_flex().px_2().py_1().justify_between().gap_2().flex_wrap()
                .child(Label::new(format!("Run destination: {destination}")))
                .when(can_choose, |bar| bar.child(Button::new("choose-run-program").small().label("Choose Program…")
                    .on_click(cx.listener(|this, _, window, cx| this.pick_run_files(true, window, cx))))));
        if let Some(tasks) = tasks {
            return panel.child(tasks).into_any_element();
        }
        if let Some(form) = self.render_launch_form(cx) {
            return panel.child(form).into_any_element();
        }
        panel
            .when_some(self.path.as_ref(), |panel, path| {
                panel.child(h_flex().h(px(32.)).gap_2().px_2().text_sm()
                    .child(div().min_w_0().flex_1().truncate().child(self.project_tasks.output_label.clone()
                        .unwrap_or_else(|| revers_views::display_path(path))))
                    .when(!self.error, |bar| bar.child(div().id("script-status").min_w_0().truncate()
                        .text_color(cx.theme().muted_foreground).child(self.status.clone())
                        .tooltip({
                            let status = self.status.clone();
                            move |window, cx| Tooltip::new(status.clone()).build(window, cx)
                        })))
                    .when(self.running(), |bar| {
                        let stop = if self.environment.retry_stop() { "Retry Stop" }
                            else if self.environment.active() { "Stop run" }
                            else if self.project_tasks.output_label.is_some() { "Stop task" } else { "Stop script" };
                        bar.child(Button::new("stop-script").ghost().small().icon(IconName::Square)
                            .when(self.environment.retry_stop(), |button| button.label(stop))
                            .flex_shrink_0().disabled(self.stop.is_none() && !self.environment.can_stop())
                            .tooltip(stop).accessibility_label(stop)
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.project_tasks.output_label.is_some() {
                                    this.focus_project_task_run(window, cx);
                                }
                                this.stop(cx);
                            })))
                    })
                    .when(self.can_repeat_project_task(), |bar| bar.child(Button::new("repeat-project-task")
                        .small().ghost().label("Repeat Task…").on_click(cx.listener(|this, _, window, cx| {
                            this.repeat_project_task(window, cx);
                        })))))
            })
            .when(self.error, |panel| panel.child(div().id("script-error").w_full().px_2().py_1()
                .text_sm().text_color(cx.theme().foreground).child(self.status.clone())
                .tooltip({
                    let status = self.status.clone();
                    move |window, cx| Tooltip::new(status.clone()).build(window, cx)
                })))
            .when(self.truncated, |panel| {
                panel.child(div().px_2().text_xs().text_color(cx.theme().muted_foreground)
                    .child("Earlier output was truncated."))
            })
            .when_some(self.environment.detail(), |panel, detail| panel.child(Label::new(detail).text_sm()))
            .when_some(self.editor.as_ref(), |panel, editor| {
                panel.child(div().flex_1().min_h_0().child(Editor::new(editor).appearance(false).bordered(false)
                    .readonly(true).h_full().text_size(terminal.font_size).font_family(terminal.font_family.clone())))
            }).into_any_element()
    }
}

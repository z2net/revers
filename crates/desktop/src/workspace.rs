mod chrome;
mod git;
pub(crate) mod keymap_actions;
mod pages;
mod palette;
mod source_link;
#[cfg(test)]
mod page_tests;
#[cfg(test)]
mod editor_workflow_tests;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(all(test, windows))]
mod dap_tests;

use std::path::PathBuf;

use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::dock::{DockEvent, DockPlacement::{self, Bottom, Center, Left, Right}};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use revers_agents_ui::{AgentPanel, AgentThreads, AgentThreadsAction, AgentThreadsToolbar};
use revers_debug_ui::{DebugAction, DebugDestination, DebugPanel};
use revers_environments::{Cleanup, SessionControl, SessionStatus};
use revers_views::{AnalysisAction, AnalysisEdits, AnalysisNavigator, AnalysisPanel};

use crate::editor::{FileAction, Files, SourceAction, Sources};
use crate::layout::Layout;
use crate::settings::{EnvironmentChoice, EnvironmentDestination, EnvironmentMode, LoadedSettings, SettingsStatus,
    StartupView, WorkspaceSettings};
use crate::shell::{BashPanel, ReadTaskContext, ScriptOutput, SourceContext, TaskContext, TaskSelection};
use git::{GitAction, GitPanel};
use pages::{PAGES_PANEL, PageHost, ReturnPoint, WorkspacePage};

gpui_kit::actions!(workspace, [OpenCommands, ShowIde, ShowAde, CloseWorkspace, ShowSettings, ShowExtensions, ReturnWorkspace]);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Ide,
    Ade,
}

enum EnvironmentClose {
    Confirm,
    Stopping(Vec<SessionControl>),
    Review { warnings: Vec<String>, unconfirmed: bool, dirty: bool },
}

pub struct Workspace {
    mode: Mode,
    layouts: [Layout; 2],
    visited: [bool; 2],
    focused: [Option<WeakFocusHandle>; 2],
    focus: FocusHandle,
    settings: Entity<WorkspaceSettings>,
    pages: Entity<PageHost>,
    page_return: Option<ReturnPoint>,
    page_picker: Option<u64>,
    page_revision: u64,
    pristine_startup: bool,
    files: Entity<Files>,
    sources: Entity<Sources>,
    git: Entity<GitPanel>,
    analysis: Entity<AnalysisPanel>,
    agents: Entity<AgentPanel>,
    threads: Entity<AgentThreads>,
    threads_toolbar: Entity<AgentThreadsToolbar>,
    bash: Entity<BashPanel>,
    script: Entity<ScriptOutput>,
    debug: Entity<DebugPanel>,
    environment_choices: [Option<EnvironmentChoice>; 2],
    environment_revision: [u64; 2],
    environment_close: Option<EnvironmentClose>,
    environment_close_dialog: Option<DialogId>,
    root: PathBuf,
    closing: bool,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_settings(root, LoadedSettings::transient(StartupView::Editor), window, cx)
    }

    pub fn with_settings(root: PathBuf, loaded: LoadedSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let files = cx.new(|cx| Files::new(root.clone(), cx));
        let sources = cx.new(|cx| Sources::new(root.clone(), window, cx));
        let git = cx.new(|cx| GitPanel::new(root.clone(), cx));
        let settings = cx.new(|_| WorkspaceSettings::new(loaded));
        let startup_welcome = settings.read(cx).startup_view() == StartupView::Welcome;
        Self::apply_source_settings(&sources, &settings, window, cx);
        let workspace = cx.weak_entity();
        let pages = cx.new(|cx| PageHost::new(workspace, settings.clone(), window, cx));
        let analysis = cx.new(|cx| AnalysisPanel::new(window, cx));
        let source_document = cx.new(|cx| chrome::DocumentPane::new(sources.clone().into(), sources.clone(), false, cx));
        let analysis_document = cx.new(|cx| chrome::DocumentPane::new(analysis.clone().into(), sources.clone(), true, cx));
        let navigator = cx.new(|_| AnalysisNavigator::new(analysis.clone()));
        let edits = cx.new(|_| AnalysisEdits::new(analysis.clone()));
        let agents = cx.new(|cx| AgentPanel::new(root.clone(), window, cx));
        let threads = cx.new(|_| AgentThreads::new(agents.clone()));
        let threads_toolbar = cx.new(|_| AgentThreadsToolbar::new(threads.clone()));
        let bash = cx.new(|cx| BashPanel::new(root.clone(), cx));
        let script = cx.new(ScriptOutput::new);
        script.update(cx, |script, cx| script.set_root(root.clone(), cx));
        let debug = cx.new(|cx| DebugPanel::new(root.clone(), window, cx));
        let layouts = [
            Layout::new("ide", [
                (Left, vec![("Files", files.clone().into())]),
                (Center, vec![("Source", source_document.clone().into()), ("Analysis", analysis_document.clone().into()),
                    (PAGES_PANEL, pages.clone().into()), (git::PANEL, git.clone().into())]),
                (Right, vec![
                    ("Threads", threads.clone().into()), ("Navigate", navigator.clone().into()), ("Changes", edits.clone().into()),
                ]),
                (Bottom, vec![("Bash", bash.clone().into()), ("Debug", debug.clone().into()), ("Run", script.clone().into())]),
            ], window, cx),
            Layout::new("ade", [
                (Left, vec![
                    ("Files", files.clone().into()), ("Navigate", navigator.into()), ("Changes", edits.into()),
                ]),
                (Center, vec![("Agent", agents.clone().into()), (PAGES_PANEL, pages.clone().into()),
                    (git::PANEL, git.clone().into())]),
                (Right, vec![
                    ("Threads", threads.clone().into()), ("Analysis", analysis_document.into()), ("Source", source_document.into()),
                ]),
                (Bottom, vec![("Bash", bash.clone().into()), ("Debug", debug.clone().into()), ("Run", script.clone().into())]),
            ], window, cx),
        ];
        let mut subscriptions = vec![
            cx.subscribe_in(&files, window, |this, _, event, window, cx| this.file(event, window, cx)),
            cx.subscribe_in(&git, window, |this, _, GitAction::OpenSource { root, file, line }, window, cx| {
                if !this.closing && this.root == *root && this.layout().visible(git::PANEL, cx) {
                    this.show_source(window, cx);
                    this.sources.update(cx, |sources, cx| sources.open_source_snapshot(file.clone(), *line, window, cx));
                }
            }),
            cx.subscribe_in(&threads, window, |this, _, AgentThreadsAction::ShowAgent, window, cx| {
                this.show_agent(window, cx);
            }),
            cx.subscribe_in(&sources, window, |this, source, event, window, cx| match event {
                SourceAction::Attach(text) => {
                    let origin = this.mode;
                    let focus = source.read(cx).focus_handle(cx).downgrade();
                    this.attach(text.clone(), window, cx);
                    if this.mode != origin {
                        this.focused[origin as usize] = Some(focus);
                    }
                }
                SourceAction::ShowAnalysis => this.show_analysis(window, cx),
                SourceAction::ShowSource => this.show_source(window, cx),
                SourceAction::OpenHex(path) => this.file(&FileAction::Binary(path.clone()), window, cx),
                SourceAction::Run(file) if !this.closing && this.layout().visible("Source", cx) => {
                    let local = this.script.read(cx).is_local_destination();
                    let program = if local { this.bash.read(cx).program().map(ToOwned::to_owned) } else { None };
                    let opened = this.script.update(cx, |script, cx| {
                        if local { script.start(file.clone(), program, window, cx) }
                        else { script.review_script(file.clone(), window, cx) }
                    });
                    if opened {
                        this.layout().select("Run", false, window, cx);
                    }
                }
                SourceAction::Run(_) => {}
            }),
            cx.observe(&sources, |this, source, cx| {
                let current = source.read(cx).runnable(cx).ok().cloned();
                this.script.update(cx, |script, cx| script.check_script_review(current.as_ref(), cx));
                this.sync_file_selection(cx);
            }),
            cx.observe_in(&settings, window, |this, settings, window, cx| {
                Self::apply_source_settings(&this.sources, &settings, window, cx);
                this.refresh_environment_choices(window, cx);
            }),
            cx.observe(&analysis, |this, _, cx| this.sync_file_selection(cx)),
            cx.observe(&debug, |_, _, cx| cx.notify()),
            cx.observe_pending_input(window, |_, window, cx| {
                if !window.has_pending_keystrokes() {
                    window.defer(cx, crate::keymaps::install::rebind_layout);
                }
                cx.notify();
            }),
            cx.observe_in(&script, window, |this, script, window, cx| {
                let running = script.read(cx).running();
                this.sources.update(cx, |sources, cx| sources.set_script_running(running, cx));
                this.advance_environment_close(window, cx);
                cx.notify();
            }),
            cx.observe_in(&debug, window, |this, _, window, cx| this.advance_environment_close(window, cx)),
            cx.observe_window_activation(window, |_, _, cx| cx.notify()),
            cx.observe_window_bounds(window, |this, window, cx| {
                this.layout().fit(window, cx);
                this.sync_threads_toolbar(window, cx);
            }),
            cx.subscribe_in(&analysis, window, |this, _, event, window, cx| match event {
                AnalysisAction::Opened(path) => {
                    this.sources.update(cx, |sources, cx| {
                        sources.set_analysis_path(path.clone());
                        cx.notify();
                    });
                }
                AnalysisAction::Attach(text) => this.attach(text.clone(), window, cx),
                AnalysisAction::OpenSource(location) => match source_link::within_root(&this.root, &location.path) {
                    Ok(path) => this.open_source(path, Some(location.line), window, cx),
                    Err(error) => this.analysis.update(cx, |analysis, cx| analysis.source_open_error(error.to_string(), cx)),
                },
            }),
            cx.subscribe_in(&debug, window, |this, _, event, window, cx| match event {
                DebugAction::OpenSource(path, line) => this.open_source(path.clone(), Some(*line), window, cx),
                DebugAction::ShowAddress(path, va, digest) => {
                    this.show_analysis(window, cx);
                    this.analysis.update(cx, |analysis, cx| {
                        analysis.show_address(path.clone(), *va, digest.clone(), window, cx);
                    });
                }
            }),
        ];
        for (index, layout) in layouts.iter().enumerate() {
            subscriptions.push(cx.subscribe_in(&layout.area, window, move |this, _, event, window, cx| {
                if this.mode as usize == index && matches!(event, DockEvent::LayoutChanged) {
                    this.sync_file_selection(cx);
                    this.sync_threads_toolbar(window, cx);
                    if this.layout().visible(git::PANEL, cx) {
                        this.git.update(cx, GitPanel::ensure_loaded);
                    }
                }
            }));
            let focus = layout.area.read(cx).focus_handle(cx);
            subscriptions.push(cx.on_focus_out(&focus, window, move |this, event, _, _| {
                if this.mode as usize == index {
                    this.focused[index] = Some(event.blurred);
                }
            }));
        }
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |this, cx| this.request_close(window, cx)).unwrap_or(true)
        });
        layouts[0].fit(window, cx);
        threads.update(cx, |threads, cx| threads.set_toolbar_external(
            Self::uses_title_toolbar(&layouts[0], window, cx), cx,
        ));
        let focus = sources.read(cx).focus_handle(cx);
        let page_return = startup_welcome.then(|| {
            layouts[0].select(PAGES_PANEL, false, window, cx);
            ReturnPoint { center: "Source", focus: Some(focus.downgrade()) }
        });
        let focus = if startup_welcome { pages.read(cx).focus_handle(cx) } else { focus };
        let startup_workspace = cx.weak_entity();
        let configuration = settings.read(cx).configuration_directory().map(ToOwned::to_owned);
        window.on_next_frame(move |window, cx| {
            let _ = startup_workspace.update(cx, |workspace, cx| {
                if workspace.page_revision == 0 && window.focused(cx).is_none() {
                    focus.focus(window, cx);
                }
            });
            if let Some(directory) = configuration {
                crate::keymaps::restore_startup(directory, window, cx);
            }
        });
        let mut workspace = Self {
            mode: Mode::Ide, layouts, visited: [true, false], focused: [None, None], files, sources,
            settings, pages, page_return, page_picker: None, page_revision: 0, pristine_startup: startup_welcome,
            git, analysis, agents, threads, threads_toolbar, bash, script, debug, root, focus: cx.focus_handle(),
            environment_choices: [None, None], environment_revision: [0; 2],
            environment_close: None, environment_close_dialog: None,
            closing: false, _subscriptions: subscriptions,
        };
        workspace.refresh_environment_choices(window, cx);
        workspace
    }

    fn refresh_environment_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (index, mode) in [EnvironmentMode::Run, EnvironmentMode::Debug].into_iter().enumerate() {
            let choice = self.settings.read(cx).environment_choice(mode);
            if self.environment_choices[index].as_ref() == Some(&choice) {
                continue;
            }
            self.environment_choices[index] = Some(choice.clone());
            self.environment_revision[index] = self.environment_revision[index].wrapping_add(1);
            let revision = self.environment_revision[index];
            self.set_environment_destination(mode, choice.immediate(), cx);
            if matches!(choice, EnvironmentChoice::Saved { .. }) {
                let restore = cx.background_spawn(async move { choice.restore() });
                cx.spawn_in(window, async move |this, cx| {
                    let destination = restore.await;
                    let _ = this.update_in(cx, |this, _, cx| {
                        if this.environment_revision[index] == revision {
                            this.set_environment_destination(mode, destination, cx);
                        }
                    });
                }).detach();
            }
        }
    }

    fn set_environment_destination(&mut self, mode: EnvironmentMode, destination: EnvironmentDestination, cx: &mut App) {
        match mode {
            EnvironmentMode::Run => self.script.update(cx, |script, cx| script.set_destination(destination, cx)),
            EnvironmentMode::Debug => {
                let destination = match destination {
                    EnvironmentDestination::Local => DebugDestination::Local,
                    EnvironmentDestination::Isolated(profile) => DebugDestination::Isolated(profile),
                    EnvironmentDestination::Unavailable { name, reason } => DebugDestination::Unavailable { name, reason },
                };
                self.debug.update(cx, |debug, cx| debug.set_destination(destination, cx));
            }
        }
    }

    fn apply_source_settings(
        sources: &Entity<Sources>, settings: &Entity<WorkspaceSettings>, window: &mut Window, cx: &mut App,
    ) {
        let settings = settings.read(cx);
        let (editor, languages) = (settings.editor().clone(), settings.languages().clone());
        sources.update(cx, |sources, cx| sources.apply_settings(&editor, &languages, window, cx));
    }

    fn layout(&self) -> &Layout {
        &self.layouts[self.mode as usize]
    }

    fn switch(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            self.return_to_workspace(window, cx);
            return;
        }
        let previous_page = self.dismiss_page(window, cx);
        self.page_revision = self.page_revision.wrapping_add(1);
        self.pristine_startup = false;
        let area = self.layout().area.read(cx).focus_handle(cx);
        if let Some(point) = previous_page {
            self.focused[self.mode as usize] = point.focus;
        } else if area.contains_focused(window, cx) {
            self.focused[self.mode as usize] = window.focused(cx).map(|handle| handle.downgrade());
        }
        self.mode = mode;
        self.layout().fit(window, cx);
        if self.layout().visible(git::PANEL, cx) {
            self.git.update(cx, GitPanel::ensure_loaded);
        }
        self.sync_threads_toolbar(window, cx);
        let visited = std::mem::replace(&mut self.visited[mode as usize], true);
        let revision = self.page_revision;
        self.focus.focus(window, cx);
        let this = cx.weak_entity();
        window.on_next_frame(move |window, _| {
            // The first frame mounts the destination. Check focusability against that frame.
            window.on_next_frame(move |window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.mode != mode || this.page_revision != revision || !this.focus.is_focused(window) {
                        return;
                    }
                    let focus = this.focused[mode as usize].as_ref().and_then(WeakFocusHandle::upgrade);
                    if let Some(focus) = focus.filter(|focus| focus.is_rendered(window)) {
                        focus.focus(window, cx);
                    } else if !visited {
                        this.focus_primary(window, cx);
                    } else {
                        this.layout().area.read(cx).focus_handle(cx).focus(window, cx);
                    }
                });
            });
        });
        self.sync_file_selection(cx);
    }

    fn focus_primary(&self, window: &mut Window, cx: &mut App) {
        match self.mode {
            Mode::Ide => {
                self.layout().show("Source", window, cx);
                self.sources.read(cx).focus_handle(cx).focus(window, cx);
            }
            Mode::Ade => {
                self.layout().show("Agent", window, cx);
                self.agents.read(cx).focus_handle(cx).focus(window, cx);
            }
        }
    }

    fn file(&mut self, event: &FileAction, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            FileAction::Source(path) => self.open_source(path.clone(), None, window, cx),
            FileAction::Binary(path) => {
                self.show_analysis(window, cx);
                self.analysis.update(cx, |analysis, cx| analysis.open_hex(path.clone(), None, window, cx));
            }
            FileAction::Root(root) => {
                self.root = root.clone();
                let git_visible = self.layout().visible(git::PANEL, cx);
                self.git.update(cx, |git, cx| {
                    git.set_root(root.clone(), cx);
                    if git_visible {
                        git.ensure_loaded(cx);
                    }
                });
                self.sources.update(cx, |sources, cx| sources.set_root(root.clone(), cx));
                self.agents.update(cx, |agents, cx| agents.set_root(root.clone(), cx));
                self.bash.update(cx, |bash, cx| bash.set_root(root.clone(), cx));
                self.script.update(cx, |script, cx| script.set_root(root.clone(), cx));
                self.debug.update(cx, |debug, cx| debug.set_root(root.clone(), cx));
                cx.notify();
            }
        }
    }

    fn open_source(&mut self, path: PathBuf, line: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        self.show_source(window, cx);
        self.sources.update(cx, |sources, cx| sources.open(path, line, window, cx));
    }

    fn show_git_changes(&mut self, window: &mut Window, cx: &mut App) {
        self.dismiss_page(window, cx);
        self.pristine_startup = false;
        self.layout().show(git::PANEL, window, cx);
        self.git.update(cx, GitPanel::ensure_loaded);
        self.git.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn show_project_tasks(&mut self, repeat: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selection = if repeat { TaskSelection::Repeat } else { TaskSelection::Catalog };
        self.show_project_task_selection(selection, window, cx);
    }

    fn show_project_task_selection(&mut self, selection: TaskSelection, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_page(window, cx);
        self.pristine_startup = false;
        let source_focus = self.sources.read(cx).focus_handle(cx);
        let origin = (source_focus.is_rendered(window) && source_focus.contains_focused(window, cx))
            .then(|| window.focused(cx)).flatten();
        self.layout().show("Run", window, cx);
        let run_focus = window.focused(cx);
        let workspace = cx.weak_entity();
        let read_context: ReadTaskContext = std::rc::Rc::new(move |selection_limit, cx| {
            let workspace = workspace.upgrade()?;
            let workspace = workspace.read(cx);
            if workspace.closing { return None }
            let sources = workspace.sources.read(cx);
            let source = if workspace.layout().visible("Source", cx) {
                sources.editor_status(cx).map(|status| SourceContext {
                    path: sources.path(), row: status.line, column: status.column, language: status.language,
                    selection: selection_limit.and_then(|limit| sources.task_selection(limit, cx)),
                })
            } else {
                None
            };
            Some(TaskContext { source, bash: workspace.bash.read(cx).program().map(ToOwned::to_owned) })
        });
        self.script.update(cx, |script, cx| {
            script.set_project_task_focus(origin, run_focus);
            script.open_project_tasks(selection, read_context, window, cx);
        });
    }

    fn show_source(&mut self, window: &mut Window, cx: &mut App) {
        self.dismiss_page(window, cx);
        self.pristine_startup = false;
        self.layout().show_wide("Source", window, cx);
        self.sources.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn show_analysis(&mut self, window: &mut Window, cx: &mut App) {
        self.dismiss_page(window, cx);
        self.pristine_startup = false;
        self.layout().show_wide("Analysis", window, cx);
    }

    fn sync_file_selection(&self, cx: &mut Context<Self>) {
        let layout = self.layout();
        let path = if layout.visible("Analysis", cx) {
            self.analysis.read(cx).path()
        } else if layout.visible("Source", cx) {
            self.sources.read(cx).path()
        } else {
            None
        };
        self.files.update(cx, |files, cx| files.set_active_path(path, cx));
        cx.notify();
    }

    fn show_bash(&self, window: &mut Window, cx: &mut App) {
        self.layout().show("Bash", window, cx);
        self.bash.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn use_analysis_in_debug(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.analysis.read(cx).path() {
            self.debug.update(cx, |debug, cx| debug.set_program(path, window, cx));
        }
        self.layout().show("Debug", window, cx);
    }

    fn attach(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.agents.update(cx, |agents, cx| agents.attach(text, window, cx));
        self.show_agent(window, cx);
    }

    fn show_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switch(Mode::Ade, window, cx);
        self.page_revision = self.page_revision.wrapping_add(1);
        self.layout().select("Agent", false, window, cx);
        let focus = self.agents.read(cx).focus_handle(cx).downgrade();
        self.restore_after_page(Some(focus), Some("Agent"), window, cx);
    }

    fn toggle_dock(&self, placement: DockPlacement, window: &mut Window, cx: &mut Context<Self>) {
        self.layout().toggle(placement, window, cx);
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.closing {
            return false;
        }
        let saving = self.saving(cx);
        let session_needs_attention = self.script.read(cx).environment_session().into_iter()
            .chain(self.debug.read(cx).environment_session()).any(|control| {
            !matches!(control.status(), SessionStatus::Finished(report) if matches!(report.cleanup, Cleanup::Confirmed))
        });
        if !saving && (self.script.read(cx).environment_starting() || self.debug.read(cx).environment_starting()
            || session_needs_attention)
        {
            self.show_environment_close(window, cx);
            return false;
        }
        let dirty = self.dirty(cx);
        let running = self.bash.read(cx).running() || self.agents.read(cx).running()
            || self.debug.read(cx).running() || self.script.read(cx).running();
        if !dirty && !saving && !running {
            return true;
        }
        self.closing = true;
        let detail = match (dirty, running) {
            (true, true) => "Unsaved edits will be discarded and running processes will be stopped.",
            (true, false) => "Unsaved edits will be discarded.",
            _ => "Running processes will be stopped.",
        };
        let focus = window.focused(cx).map(|focus| focus.downgrade());
        let prompt = if saving {
            window.prompt(PromptLevel::Info, "Save in progress", Some("Wait for the save to finish."), &["OK"], cx)
        } else {
            window.prompt(PromptLevel::Warning, "Close workspace?", Some(detail), &["Cancel", "Close"], cx)
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = prompt.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.closing = false;
                if !saving && matches!(result, Ok(1)) && !this.saving(cx) {
                    window.remove_window();
                } else if let Some(focus) = focus.and_then(|focus| focus.upgrade()).filter(|f| f.is_rendered(window)) {
                    focus.focus(window, cx);
                }
            });
        }).detach();
        false
    }

    fn show_environment_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.closing = true;
        self.environment_close = Some(EnvironmentClose::Confirm);
        let workspace = cx.weak_entity();
        self.environment_close_dialog = Some(window.open_dialog(cx, move |dialog, _, cx| {
            let Some(workspace) = workspace.upgrade() else { return dialog };
            let panel = workspace.read(cx);
            let mut messages = v_flex().gap_2();
            let (title, finish, stopping) = match &panel.environment_close {
                Some(EnvironmentClose::Confirm) => {
                    messages = messages.child(Label::new("Stop the isolated sessions before closing this workspace."));
                    ("Close workspace?", Some("Stop and Close"), false)
                }
                Some(EnvironmentClose::Stopping(_)) => {
                    messages = messages.child(Label::new("Waiting for environment cleanup…"));
                    ("Closing workspace", None, true)
                }
                Some(EnvironmentClose::Review { warnings, unconfirmed, dirty }) => {
                    messages = messages.children(warnings.iter().map(|warning| Label::new(warning.clone())));
                    if *dirty {
                        messages = messages.child(Label::new("Unsaved edits will be discarded."));
                    }
                    ("Close workspace?", Some(if *unconfirmed { "Close anyway" } else { "Close" }), false)
                }
                None => return dialog,
            };
            let cancel = workspace.downgrade();
            let submit = workspace.downgrade();
            let mut buttons = h_flex().gap_2();
            if !stopping {
                let button = Button::new("stay-in-workspace").small().label(if finish == Some("Stop and Close") { "Cancel" } else { "Stay" })
                    .on_click(move |_, window, cx| {
                        let _ = cancel.update(cx, |panel, cx| panel.dismiss_environment_close(window, cx));
                    });
                buttons = buttons.child(button);
            }
            if let Some(label) = finish {
                buttons = buttons.child(Button::new("confirm-environment-close").small().label(label)
                    .on_click(move |_, window, cx| {
                        let _ = submit.update(cx, |panel, cx| panel.confirm_environment_close(window, cx));
                    }));
            }
            dialog.title(title).close_button(false).overlay_closable(false).keyboard(!stopping)
                .on_cancel(move |_, _, cx| {
                    let _ = workspace.update(cx, |panel, cx| {
                        panel.closing = false;
                        panel.environment_close = None;
                        panel.environment_close_dialog = None;
                        cx.notify();
                    });
                    true
                })
                .child(messages).footer(buttons)
        }));
        cx.notify();
    }

    fn dismiss_environment_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.closing = false;
        self.environment_close = None;
        if let Some(dialog) = self.environment_close_dialog.take() {
            window.close_dialog_by_id(dialog, cx);
        }
        cx.notify();
    }

    fn confirm_environment_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving(cx) {
            self.dismiss_environment_close(window, cx);
            let _ = window.prompt(PromptLevel::Info, "Save in progress", Some("Wait for the save to finish."), &["OK"], cx);
            return;
        }
        let current_dirty = self.dirty(cx);
        match &mut self.environment_close {
            Some(EnvironmentClose::Confirm) => {
                self.environment_close = Some(EnvironmentClose::Stopping(Vec::new()));
                self.script.update(cx, |script, cx| {
                    script.cancel_environment_review(cx);
                    script.stop_environment(cx);
                });
                self.debug.update(cx, |debug, cx| {
                    debug.cancel_environment_review(cx);
                    if !debug.environment_session().is_some_and(|control| matches!(control.status(), SessionStatus::Unconfirmed(_))) {
                        debug.stop_environment(cx);
                    }
                });
                self.advance_environment_close(window, cx);
            }
            Some(EnvironmentClose::Review { dirty, .. }) => {
                if current_dirty && !*dirty {
                    *dirty = true;
                } else {
                    window.remove_window();
                }
            }
            _ => {}
        }
        window.refresh();
        cx.notify();
    }

    fn advance_environment_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(EnvironmentClose::Stopping(sessions)) = &mut self.environment_close else { return };
        let script = self.script.read(cx);
        let debug = self.debug.read(cx);
        let run_session = script.environment_session();
        for control in run_session.iter().cloned().chain(debug.environment_session()) {
            if !sessions.iter().any(|session| session.id() == control.id()) {
                sessions.push(control);
            }
        }
        let mut pending = script.environment_starting() || script.environment_retrying() || debug.environment_starting();
        let mut warnings = Vec::new();
        let mut unconfirmed = false;
        for control in sessions {
            if let Some(reason) = script.environment_uncertain().filter(|_| {
                run_session.as_ref().is_some_and(|run| run.id() == control.id())
            }) {
                warnings.push(format!("Session {}: {reason}", control.id()));
                unconfirmed = true;
                continue;
            }
            let (report, uncertain) = match control.status() {
                SessionStatus::Finished(report) if matches!(report.cleanup, Cleanup::Confirmed) => continue,
                SessionStatus::Finished(report) => {
                    let uncertain = matches!(report.cleanup, Cleanup::Unconfirmed);
                    (report, uncertain)
                }
                SessionStatus::Unconfirmed(report) => (report, true),
                _ => { pending = true; continue; }
            };
            unconfirmed |= uncertain;
            let reason = match report.cleanup {
                Cleanup::Failed(error) => format!("The environment stopped, but cleanup failed: {error}"),
                _ => report.error.map(|error| error.to_string()).unwrap_or("Environment cleanup was not confirmed.".into()),
            };
            warnings.push(format!("Session {}: {reason}", control.id()));
        }
        if !pending {
            if self.saving(cx) {
                self.dismiss_environment_close(window, cx);
                let _ = window.prompt(PromptLevel::Info, "Save in progress", Some("Wait for the save to finish."), &["OK"], cx);
            } else if warnings.is_empty() && !self.dirty(cx) {
                window.remove_window();
            } else {
                self.environment_close = Some(EnvironmentClose::Review { warnings, unconfirmed, dirty: self.dirty(cx) });
            }
        }
        window.refresh();
        cx.notify();
    }

    fn dirty(&self, cx: &App) -> bool {
        self.sources.read(cx).dirty() || self.analysis.read(cx).dirty() || self.agents.read(cx).dirty(cx)
    }

    fn saving(&self, cx: &App) -> bool {
        self.sources.read(cx).saving() || self.analysis.read(cx).saving_or_exporting()
            || matches!(self.settings.read(cx).status(), SettingsStatus::Saving)
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let context = self.keymap_context(cx);
        let workbench = v_flex().size_full().track_focus(&self.focus).key_context(context)
            .on_action(cx.listener(|this, _: &OpenCommands, window, cx| {
                this.dispatch_keymap(palette::WorkbenchCommand::Palette, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowIde, window, cx| {
                this.dispatch_keymap(palette::WorkbenchCommand::Ide, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowAde, window, cx| {
                this.dispatch_keymap(palette::WorkbenchCommand::Ade, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                this.dispatch_keymap(palette::WorkbenchCommand::Settings, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowExtensions, window, cx| {
                this.dispatch_keymap(palette::WorkbenchCommand::Extensions, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseWorkspace, window, cx| {
                this.dispatch_keymap(palette::WorkbenchCommand::Close, window, cx);
            }));
        keymap_actions::routes(workbench, cx)
            .font_family(cx.theme().font_family.clone())
            .text_color(cx.theme().foreground)
            .child(self.title_bar(window, cx))
            .child(div().flex_1().min_h_0().child(self.layout().area.clone()))
            .child(self.status_bar(window, cx))
    }
}

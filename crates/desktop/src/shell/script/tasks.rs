mod catalog;
mod isolated;
mod resolve;
mod review;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};
use gpui_kit::component::WindowExt;
use gpui_kit::component::command::CommandState;
use gpui_kit::*;
use revers_environments::{PreparedLaunch, prepare};

use super::{LocalRun, ScriptOutput, launch_form::relative_to_root};
use crate::settings::EnvironmentDestination;
use self::catalog::{Catalog, Definition, TEXT_LIMIT};
use self::isolated::IsolatedTask;
use self::resolve::LocalTask;

pub(crate) use self::resolve::{SourceContext, TaskContext};
pub(super) use self::catalog::TASK_FILE;

pub(crate) type ReadTaskContext = Rc<dyn Fn(Option<usize>, &App) -> Option<TaskContext>>;

pub(crate) enum TaskSelection {
    Catalog,
    Named(String),
    Repeat,
    RepeatUnchanged,
}

#[derive(Clone)]
struct Identity {
    root: PathBuf,
    label: String,
    launch: Option<LaunchStamp>,
}

#[derive(Clone, Copy)]
struct LaunchStamp {
    key: [u8; 32],
    digest: blake3::Hash,
}

impl LaunchStamp {
    fn for_local(task: &LocalTask) -> Self {
        let mut key = [0; 32];
        key[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        key[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        Self { key, digest: task.launch_digest(&key) }
    }

    fn matches(self, request: &Request) -> bool {
        matches!(request, Request::Local(task) if task.launch_digest(&self.key) == self.digest)
    }
}

enum Request {
    Local(LocalTask),
    Isolated(IsolatedTask),
}

impl Request {
    fn resolve(root: &std::path::Path, task: &Definition, destination: EnvironmentDestination, context: TaskContext)
        -> Result<Self>
    {
        match destination {
            EnvironmentDestination::Local => Ok(Self::Local(resolve::local(root, task, context)?)),
            EnvironmentDestination::Isolated(profile) => Ok(Self::Isolated(IsolatedTask::resolve(root, task, profile)?)),
            EnvironmentDestination::Unavailable { name, reason } => anyhow::bail!("{name} is unavailable: {reason}"),
        }
    }

    fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local(left), Self::Local(right)) => left == right,
            (Self::Isolated(left), Self::Isolated(right)) => left.same_launch(right),
            _ => false,
        }
    }
}

struct Review {
    identity: Identity,
    canonical_root: PathBuf,
    definition: Definition,
    catalog_text: Arc<str>,
    request: Request,
    files: Vec<PathBuf>,
    staged: Option<PreparedLaunch>,
}

enum Stage {
    Idle,
    Loading,
    Catalog { catalog: Catalog, command: Entity<CommandState> },
    Review(Box<Review>),
    Message(String),
}

pub(super) struct ProjectTasks {
    stage: Stage,
    revision: u64,
    busy: bool,
    read_context: Option<ReadTaskContext>,
    origin_focus: Option<WeakFocusHandle>,
    run_focus: Option<WeakFocusHandle>,
    last: Option<Identity>,
    starting: Option<Identity>,
    pub(super) output_label: Option<String>,
}

impl Default for ProjectTasks {
    fn default() -> Self {
        Self { stage: Stage::Idle, revision: 0, busy: false, read_context: None,
            origin_focus: None, run_focus: None, last: None, starting: None, output_label: None }
    }
}

impl ScriptOutput {
    pub(crate) fn set_project_task_focus(&mut self, origin: Option<FocusHandle>, run: Option<FocusHandle>) {
        self.project_tasks.origin_focus = origin.as_ref().map(FocusHandle::downgrade);
        self.project_tasks.run_focus = run.as_ref().map(FocusHandle::downgrade);
    }

    pub(super) fn focus_project_task_run(&self, window: &mut Window, cx: &mut App) {
        if let Some(run) = self.project_tasks.run_focus.as_ref().and_then(WeakFocusHandle::upgrade)
            && run.contains_focused(window, cx)
        {
            run.focus(window, cx);
        }
    }

    fn dismiss_project_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(origin) = self.project_tasks.origin_focus.take().and_then(|origin| origin.upgrade())
            && origin.is_rendered(window)
        {
            origin.focus(window, cx);
        } else {
            self.focus_project_task_run(window, cx);
        }
        self.cancel_task_review(cx);
    }

    pub(crate) fn can_repeat_project_task(&self) -> bool {
        !self.running() && self.project_tasks.last.as_ref().is_some_and(|last| last.root == self.root)
    }

    pub(crate) fn open_project_tasks(
        &mut self, selection: TaskSelection, read_context: ReadTaskContext, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if self.running() {
            return;
        }
        if let TaskSelection::Named(label) = &selection {
            if self.form.is_some() || self.form_pending {
                window.push_notification("Close the current Run review before selecting a named task.", cx);
                return;
            }
            match &self.project_tasks.stage {
                Stage::Loading | Stage::Review(_) => {
                    window.push_notification("Close the current task review before selecting a named task.", cx);
                    return;
                }
                Stage::Catalog { catalog, .. } => {
                    if let Some(index) = catalog.entries.iter().position(|entry| &entry.label == label && entry.definition.is_ok()) {
                        self.project_tasks.read_context = Some(read_context);
                        self.review_project_task(index, None, window, cx);
                    } else {
                        window.push_notification(format!("Project task is unavailable: {label}"), cx);
                    }
                    return;
                }
                Stage::Idle | Stage::Message(_) => {}
            }
        }
        if matches!(selection, TaskSelection::RepeatUnchanged)
            && (self.form.is_some() || self.form_pending || matches!(self.project_tasks.stage, Stage::Loading | Stage::Review(_)))
        {
            window.push_notification("Close the current Run review before repeating the previous task.", cx);
            return;
        }
        let requested = match selection {
            TaskSelection::Catalog => None,
            TaskSelection::Named(label) => Some((label, None)),
            TaskSelection::Repeat | TaskSelection::RepeatUnchanged => {
                let Some(last) = self.project_tasks.last.as_ref().filter(|last| last.root == self.root) else { return };
                let expected = if matches!(selection, TaskSelection::RepeatUnchanged) {
                    let Some(stamp) = last.launch else {
                        window.push_notification("The previous isolated launch cannot be compared. Review fresh staging with Repeat Task.", cx);
                        return;
                    };
                    Some(stamp)
                } else {
                    None
                };
                Some((last.label.clone(), expected))
            }
        };
        self.focus_project_task_run(window, cx);
        self.cancel_environment_review(cx);
        self.cancel_task_review(cx);
        self.project_tasks.read_context = Some(read_context);
        self.project_tasks.stage = Stage::Loading;
        let revision = self.project_tasks.revision;
        let root = self.root.clone();
        let worker = cx.background_spawn(async move { Catalog::read(&root) });
        cx.spawn_in(window, async move |this, cx| {
            let result = worker.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.project_tasks.revision != revision { return }
                this.project_tasks.stage = match result {
                    Ok(Some(catalog)) if !catalog.entries.is_empty() => {
                        let command = cx.new(|cx| CommandState::new(window, cx));
                        Stage::Catalog { catalog, command }
                    }
                    Ok(Some(_)) => Stage::Message("No tasks are declared in .zed/tasks.json.".into()),
                    Ok(None) => Stage::Message("This project has no .zed/tasks.json file.".into()),
                    Err(error) => Stage::Message(format!("Cannot read project tasks: {error:#}")),
                };
                if let Stage::Catalog { catalog, command } = &this.project_tasks.stage {
                    if let Some((label, expected)) = requested.as_ref() {
                        if let Some(index) = catalog.entries.iter()
                            .position(|entry| &entry.label == label && entry.definition.is_ok())
                        {
                            this.review_project_task(index, *expected, window, cx);
                        } else {
                            this.task_message(format!("Project task is unavailable or has changed: {label}"), cx);
                        }
                    } else {
                        let command = command.clone();
                        let task_owner = cx.weak_entity();
                        window.on_next_frame(move |window, cx| {
                            let Some(owner) = task_owner.upgrade() else { return };
                            let tasks = &owner.read(cx).project_tasks;
                            if tasks.revision == revision && tasks.run_focus.as_ref().and_then(WeakFocusHandle::upgrade)
                                .is_some_and(|run| run.is_focused(window))
                            {
                                command.update(cx, |command, cx| command.focus(window, cx));
                            }
                        });
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub(super) fn cancel_task_review(&mut self, cx: &mut Context<Self>) {
        self.project_tasks.revision = self.project_tasks.revision.wrapping_add(1);
        self.project_tasks.busy = false;
        if let Stage::Review(review) = std::mem::replace(&mut self.project_tasks.stage, Stage::Idle)
            && let Some(staged) = review.staged
        {
            cx.background_spawn(async move { drop(staged) }).detach();
        }
        cx.notify();
    }

    fn task_message(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.cancel_task_review(cx);
        self.project_tasks.stage = Stage::Message(message.into());
        cx.notify();
    }

    fn review_project_task(
        &mut self, index: usize, expected: Option<LaunchStamp>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Stage::Catalog { catalog, .. } = &self.project_tasks.stage else { return };
        let Some(Ok(definition)) = catalog.entries.get(index).map(|entry| &entry.definition) else { return };
        let definition = definition.clone();
        let Some(context) = self.task_context(&definition, cx) else { return };
        let root = catalog.root.clone();
        let identity = Identity { root: self.root.clone(), label: definition.label.clone(), launch: None };
        let catalog_text = catalog.text.clone();
        let destination = self.destination.clone();
        let revision = self.project_tasks.revision;
        self.focus_project_task_run(window, cx);
        self.project_tasks.stage = Stage::Loading;
        let worker = cx.background_spawn(async move {
            let request = Request::resolve(&root, &definition, destination, context)?;
            ensure!(expected.is_none_or(|stamp| stamp.matches(&request)),
                "The task no longer resolves to the previous launch. Use Repeat Task to review its current inputs.");
            Ok::<_, anyhow::Error>(Review { identity, canonical_root: root, definition, catalog_text, request,
                files: Vec::new(), staged: None })
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = worker.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.project_tasks.revision != revision { return }
                this.project_tasks.stage = match result {
                    Ok(review) => Stage::Review(Box::new(review)),
                    Err(error) => Stage::Message(format!("Cannot review this task: {error:#}")),
                };
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn task_context(&self, task: &Definition, cx: &App) -> Option<TaskContext> {
        let selection_limit = (task.uses_selection() && self.is_local_destination()).then_some(TEXT_LIMIT);
        let context = (self.project_tasks.read_context.as_ref()?)(selection_limit, cx)?;
        Some(if self.is_local_destination() { context } else { TaskContext::default() })
    }

    fn pick_task_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_tasks.busy { return }
        self.project_tasks.busy = true;
        let revision = self.project_tasks.revision;
        let picker = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true,
            prompt: Some("Choose additional input files in this project".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.project_tasks.revision != revision { return }
                this.project_tasks.busy = false;
                match result {
                    Ok(Ok(Some(files))) => {
                        if let Stage::Review(review) = &mut this.project_tasks.stage {
                            for file in files {
                                if !review.files.contains(&file) { review.files.push(file) }
                            }
                        }
                    }
                    Ok(Err(error)) => this.task_message(error.to_string(), cx),
                    _ => {}
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn stage_project_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_tasks.busy || self.running() { return }
        let Stage::Review(review) = &self.project_tasks.stage else { return };
        let Request::Isolated(task) = &review.request else { return };
        let profile = task.profile.clone();
        let root = self.root.clone();
        let expected_root = review.canonical_root.clone();
        let files = review.files.clone();
        let request = task.request(root.clone(), Vec::new());
        let revision = self.project_tasks.revision;
        self.focus_project_task_run(window, cx);
        self.project_tasks.busy = true;
        let worker = cx.background_spawn(async move {
            let canonical = root.canonicalize().context("Cannot resolve project root")?;
            ensure!(canonical == expected_root, "Project root changed. Review the current task before staging it.");
            let root = (root, canonical);
            let mut request = request;
            for file in files {
                request.files.push(relative_to_root(&file, &root)?);
            }
            Ok::<_, anyhow::Error>(prepare(&profile, request)?)
        });
        cx.spawn_in(window, async move |this, cx| {
            let mut result = Some(worker.await);
            let _ = this.update_in(cx, |this, _, cx| {
                if this.project_tasks.revision != revision { return }
                this.project_tasks.busy = false;
                match result.take().expect("One staging result") {
                    Ok(staged) => if let Stage::Review(review) = &mut this.project_tasks.stage { review.staged = Some(staged) },
                    Err(error) => this.task_message(format!("Cannot stage this task: {error:#}"), cx),
                }
                cx.notify();
            });
            if let Some(Ok(staged)) = result {
                cx.background_spawn(async move { drop(staged) }).detach();
            }
        }).detach();
        cx.notify();
    }

    fn confirm_project_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_tasks.busy || self.running() { return }
        let Stage::Review(review) = &self.project_tasks.stage else { return };
        if matches!(review.request, Request::Isolated(_)) && review.staged.is_none() { return }
        let definition = review.definition.clone();
        let Some(context) = self.task_context(&definition, cx) else { return };
        let verification = context.clone();
        let expected = review.catalog_text.clone();
        let expected_root = review.canonical_root.clone();
        let root = self.root.clone();
        let destination = self.destination.clone();
        let revision = self.project_tasks.revision;
        self.focus_project_task_run(window, cx);
        self.project_tasks.busy = true;
        let worker = cx.background_spawn(async move {
            let catalog = Catalog::read(&root)?.context("Project tasks file was removed")?;
            ensure!(catalog.root == expected_root, "Project root changed. Review the current task before running it.");
            ensure!(catalog.text == expected, "Project tasks changed. Review the current task before running it.");
            Request::resolve(&catalog.root, &definition, destination, verification)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = worker.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.project_tasks.revision != revision || this.running() { return }
                this.project_tasks.busy = false;
                let Stage::Review(review) = &this.project_tasks.stage else { return };
                let result = result.and_then(|request| {
                    ensure!(review.request.is_same(&request)
                        && this.task_context(&review.definition, cx).as_ref() == Some(&context),
                        "Task context changed. Review the current task before running it.");
                    Ok(())
                });
                if let Err(error) = result {
                    this.task_message(format!("Cannot start this task: {error:#}"), cx);
                    return;
                }
                let Stage::Review(mut review) = std::mem::replace(&mut this.project_tasks.stage, Stage::Idle) else { return };
                this.project_tasks.output_label = Some(review.identity.label.clone());
                if let Request::Local(task) = &review.request {
                    review.identity.launch = Some(LaunchStamp::for_local(task));
                }
                this.project_tasks.starting = Some(review.identity);
                match review.request {
                    Request::Local(task) => {
                        this.start_local(LocalRun::Task(task.command()), window, cx);
                    }
                    Request::Isolated(task) => {
                        let staged = review.staged.expect("Isolation was reviewed before launch");
                        let profile = task.profile.summary().name.clone();
                        this.start_environment(profile, staged.approve(), Some(this.root.join(task.target)), window, cx);
                    }
                }
            });
        }).detach();
        cx.notify();
    }

    pub(super) fn project_task_started(&mut self) {
        if let Some(identity) = self.project_tasks.starting.take() {
            self.project_tasks.last = Some(identity);
        }
    }

    pub(super) fn project_task_did_not_start(&mut self) {
        self.project_tasks.starting = None;
    }

    pub(super) fn clear_project_task_output(&mut self) {
        self.project_task_did_not_start();
        self.project_tasks.output_label = None;
    }

    pub(super) fn repeat_project_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_repeat_project_task() && let Some(context) = self.project_tasks.read_context.clone() {
            self.open_project_tasks(TaskSelection::Repeat, context, window, cx);
        }
    }
}

impl LocalTask {
    fn launch_digest(&self, key: &[u8; 32]) -> blake3::Hash {
        let mut digest = blake3::Hasher::new_keyed(key);
        let mut field = |value: &[u8]| {
            digest.update(&(value.len() as u64).to_le_bytes());
            digest.update(value);
        };
        field(self.bash.as_os_str().as_encoded_bytes());
        field(self.bash_version.as_bytes());
        field(self.cwd.as_os_str().as_encoded_bytes());
        field(self.program.as_bytes());
        field(&(self.args.len() as u64).to_le_bytes());
        for value in &self.args { field(value.as_bytes()); }
        field(&(self.inherited.len() as u64).to_le_bytes());
        for (name, value) in &self.inherited {
            field(name.as_encoded_bytes());
            field(value.as_encoded_bytes());
        }
        field(&(self.overrides.len() as u64).to_le_bytes());
        for (name, value) in &self.overrides {
            field(name.as_bytes());
            field(value.as_bytes());
        }
        field(&(self.variables.len() as u64).to_le_bytes());
        for (name, value) in &self.variables {
            field(name.as_bytes());
            field(value.as_bytes());
        }
        digest.finalize()
    }

    fn command(self) -> tokio::process::Command {
        use std::process::Stdio;

        let mut command = tokio::process::Command::new(self.bash);
        command.args(["--noprofile", "--norc", "-c"]).arg(self.program).arg("revers-task").args(self.args)
            .current_dir(self.cwd).env_clear().envs(self.inherited).envs(self.overrides).envs(self.variables)
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        command
    }
}

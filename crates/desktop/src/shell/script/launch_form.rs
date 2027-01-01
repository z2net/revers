use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_environments::{
    BackendKind, GuestKind, LaunchKind, LaunchRequest, LaunchSummary, PreparedLaunch, ProfileSource, Target, prepare,
};

use super::ScriptOutput;
use crate::settings::EnvironmentDestination;
use crate::source::SourceFile;

#[derive(Clone)]
enum RunTarget {
    Program(PathBuf),
    Script(SourceFile),
}

impl RunTarget {
    fn path(&self) -> &Path {
        match self { Self::Program(path) => path, Self::Script(file) => &file.path }
    }
}

pub(super) struct LaunchForm {
    target: RunTarget,
    args: Entity<InputState>,
    backend: BackendKind,
    gui: bool,
    files: Vec<PathBuf>,
    prepared: Option<PreparedLaunch>,
}

impl ScriptOutput {
    pub(crate) fn review_script(
        &mut self, file: SourceFile, window: &mut Window, cx: &mut Context<Self>,
    ) -> bool {
        if self.running() || self.form_pending {
            return false;
        }
        if let Some(LaunchForm { target: RunTarget::Script(saved), .. }) = &self.form
            && saved.path == file.path && Arc::ptr_eq(&saved.text, &file.text)
        {
            return true;
        }
        self.cancel_task_review(cx);
        if let EnvironmentDestination::Isolated(profile) = &self.destination {
            let unsupported = match profile.summary().backend {
                BackendKind::WindowsSandbox =>
                    Some("Windows Sandbox runs Windows programs with a guest window. Choose a Bash-capable profile for this script."),
                BackendKind::WindowsPse => Some("Windows PSE supports console Windows executables. Bash is unavailable."),
                _ => None,
            };
            if let Some(message) = unsupported {
                self.cancel_environment_review(cx);
                self.review_error = Some(message.into());
                cx.notify();
            } else {
                self.open_launch_form(RunTarget::Script(file), window, cx);
            }
        }
        true
    }

    pub(crate) fn check_script_review(&mut self, current: Option<&SourceFile>, cx: &mut Context<Self>) {
        let Some(LaunchForm { target: RunTarget::Script(saved), .. }) = &self.form else { return };
        if !current.is_some_and(|file| file.path == saved.path && Arc::ptr_eq(&file.text, &saved.text)) {
            self.cancel_environment_review(cx);
        }
    }

    fn open_launch_form(&mut self, target: RunTarget, window: &mut Window, cx: &mut Context<Self>) {
        let EnvironmentDestination::Isolated(profile) = &self.destination else { return };
        let backend = profile.summary().backend;
        self.cancel_task_review(cx);
        self.cancel_environment_review(cx);
        self.form = Some(LaunchForm {
            target, args: cx.new(|cx| InputState::new(window, cx).placeholder("[\"argument\"]")),
            backend, gui: backend == BackendKind::WindowsSandbox, files: Vec::new(), prepared: None,
        });
        cx.notify();
    }

    pub(crate) fn cancel_environment_review(&mut self, cx: &mut Context<Self>) {
        self.form_revision = self.form_revision.wrapping_add(1);
        self.form_pending = false;
        self.review_error = None;
        if let Some(prepared) = self.form.take().and_then(|form| form.prepared) {
            cx.background_spawn(async move { drop(prepared) }).detach();
        }
        cx.notify();
    }

    pub(super) fn pick_run_files(&mut self, program: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.form_pending || self.running() || !matches!(self.destination, EnvironmentDestination::Isolated(_)) {
            return;
        }
        let title = if program { "Choose a program in the project" } else { "Choose additional files in the project" };
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: !program, prompt: Some(title.into()),
        });
        let revision = self.form_revision;
        self.form_pending = true;
        self.review_error = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = pick.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.form_revision != revision {
                    return;
                }
                this.form_pending = false;
                match result {
                    Ok(Ok(Some(paths))) if program => {
                        if let Some(path) = paths.into_iter().next() {
                            this.open_launch_form(RunTarget::Program(path), window, cx);
                        }
                    }
                    Ok(Ok(Some(paths))) => {
                        if let Some(form) = &mut this.form {
                            for path in paths {
                                if path != form.target.path() && !form.files.contains(&path) {
                                    form.files.push(path);
                                }
                            }
                        }
                    }
                    Ok(Err(error)) => this.review_error = Some(error.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn prepare_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form_pending || self.running() {
            return;
        }
        let Some(form) = &self.form else { return };
        let EnvironmentDestination::Isolated(profile) = &self.destination else { return };
        let profile = profile.clone();
        let (target, files, gui) = (form.target.clone(), form.files.clone(), form.gui);
        let root = self.root.clone();
        let args = form.args.read(cx).value().to_string();
        let revision = self.form_revision;
        self.form_pending = true;
        self.review_error = None;
        let task = cx.background_spawn(async move {
            let root = root.canonicalize().context("Cannot resolve project root").map(|canonical| (root, canonical))?;
            let target_path = relative_to_root(target.path(), &root)?;
            let cwd = target_path.parent().unwrap_or_else(|| Path::new("")).to_owned();
            let mut selected = files.iter().map(|path| relative_to_root(path, &root)).collect::<Result<Vec<_>>>()?;
            selected.push(target_path.clone());
            let args = if args.trim().is_empty() { Vec::new() } else {
                serde_json::from_str::<Vec<String>>(&args).context("Arguments must be a JSON array of strings")?
            };
            let request = LaunchRequest { kind: LaunchKind::Run, gui, root: root.0, files: selected, cwd, args,
                target: match &target {
                    RunTarget::Program(_) => Target::Program { path: target_path },
                    RunTarget::Script(_) => Target::BashScript { path: target_path },
                },
            };
            let prepared = prepare(&profile, request)?;
            if let RunTarget::Script(file) = &target {
                file.check_saved_bytes(prepared.open_target_snapshot()?)?;
            }
            Ok::<_, anyhow::Error>(prepared)
        });
        cx.spawn_in(window, async move |this, cx| {
            let mut delivery = Some(task.await);
            let _ = this.update_in(cx, |this, window, cx| {
                if this.form_revision != revision {
                    return;
                }
                this.form_pending = false;
                if let Some(form) = &mut this.form {
                    match delivery.take() {
                        Some(Ok(prepared)) => {
                            form.prepared = Some(prepared);
                            let focus = this.cancel_focus.clone();
                            window.on_next_frame(move |window, cx| {
                                if focus.is_rendered(window) {
                                    focus.focus(window, cx);
                                }
                            });
                        }
                        Some(Err(error)) => this.review_error = Some(format!("Cannot prepare launch: {error:#}")),
                        None => {}
                    }
                }
                cx.notify();
            });
            if let Some(Ok(prepared)) = delivery {
                cx.background_spawn(async move { drop(prepared) }).detach();
            }
        }).detach();
        cx.notify();
    }

    fn commit_launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running() || self.form_pending {
            return;
        }
        let Some(prepared) = self.form.as_mut().and_then(|form| form.prepared.take()) else { return };
        let path = self.form.as_ref().map(|form| form.target.path().to_owned());
        let profile = prepared.summary().profile.name.clone();
        self.cancel_environment_review(cx);
        self.clear_project_task_output();
        self.start_environment(profile, prepared.approve(), path, window, cx);
    }

    pub(super) fn render_launch_form(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.form.is_none() && !self.form_pending && self.review_error.is_none() {
            return None;
        }
        let cancel = Button::new("cancel-run-review").small().ghost().label("Cancel").track_focus(&self.cancel_focus)
            .on_click(cx.listener(|this, _, _, cx| this.cancel_environment_review(cx)));
        let panel = v_flex().id("run-launch-form").gap_2().min_h_0().flex_1().px_2()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel_environment_review(cx);
                }
            }));
        let contents = v_flex().min_h_0().flex_1().gap_2().overflow_y_scrollbar()
            .when_some(self.review_error.as_ref(), |contents, error| {
                contents.child(div().id("run-review-error").test_support()
                    .child(Alert::error("run-review-message", error.clone())))
            });
        let actions = h_flex().flex_shrink_0().gap_2().flex_wrap();
        if self.form_pending {
            return Some(panel.child(contents.child(Label::new("Preparing selection…")))
                .child(actions.child(cancel)).into_any_element());
        }
        let Some(form) = &self.form else { return Some(panel.child(contents).child(actions.child(cancel)).into_any_element()) };
        if let Some(prepared) = &form.prepared {
            let summary = prepared.summary();
            return Some(panel.child(contents.child(render_summary(summary))).child(actions.child(cancel)
                .child(Button::new("approve-isolated-run").small().label(format!("Run in {}", summary.profile.name))
                    .on_click(cx.listener(|this, _, window, cx| this.commit_launch(window, cx))))).into_any_element());
        }
        let extra = form.files.iter().enumerate().map(|(index, path)| h_flex().gap_2().flex_wrap()
            .child(Label::new(revers_views::display_path(path)))
            .child(Button::new(("remove-run-file", index)).small().ghost().label("Remove").on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(form) = &mut this.form && index < form.files.len() {
                        form.files.remove(index);
                        cx.notify();
                    }
                },
            ))));
        let arguments = h_flex().gap_2().min_w_0().flex_shrink_0().items_center()
            .child(Label::new("Arguments (JSON array)").text_sm())
            .child(Input::new(&form.args).small().min_w_0().flex_1().aria_label("Arguments (JSON array)"));
        Some(panel.child(arguments).child(contents.child(Label::new(revers_views::display_path(form.target.path())))
            .when(matches!(form.target, RunTarget::Program(_)), |panel| {
                panel.child(Checkbox::new("run-guest-window").label("Open guest window").checked(form.gui)
                    .disabled(form.backend != BackendKind::Bridge)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        if let Some(form) = &mut this.form {
                            form.gui = *checked;
                            cx.notify();
                        }
                    })))
            })
            .when(form.backend == BackendKind::WindowsSandbox, |panel| {
                panel.child(Label::new("Windows Sandbox opens a guest window for this program.").text_sm())
            })
            .when(form.backend == BackendKind::Docker && matches!(form.target, RunTarget::Program(_)), |panel| {
                panel.child(Label::new("The Docker profile runs without a guest window.").text_sm())
            })
            .when(form.backend == BackendKind::WindowsPse, |panel| {
                panel.child(Label::new("Windows PSE runs console .exe files with read-only inputs and separate writable results.").text_sm())
            })
            .when(form.backend != BackendKind::WindowsPse, |panel| {
                panel.child(Label::new("Only the target and added files are copied into the guest.").text_sm())
            })
            .children(extra))
            .child(actions
                .child(Button::new("add-run-files").small().label("Add files…")
                    .on_click(cx.listener(|this, _, window, cx| this.pick_run_files(false, window, cx))))
                .child(cancel)
                .child(Button::new("review-isolated-run").small().label("Review Launch")
                    .on_click(cx.listener(|this, _, window, cx| this.prepare_run(window, cx)))))
            .into_any_element())
    }
}

pub(super) fn relative_to_root(path: &Path, root: &(PathBuf, PathBuf)) -> Result<PathBuf> {
    ensure!(!path.components().any(|part| part == Component::ParentDir), "File paths cannot contain parent traversal.");
    #[cfg(windows)]
    {
        use std::{borrow::Cow, path::Prefix};

        fn normalize_drive(path: &Path) -> Cow<'_, Path> {
            let mut parts = path.components();
            let Some(Component::Prefix(prefix)) = parts.next() else { return Cow::Borrowed(path) };
            let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else { return Cow::Borrowed(path) };
            if parts.next() != Some(Component::RootDir) {
                return Cow::Borrowed(path);
            }
            Cow::Owned(PathBuf::from(format!("{}:\\", drive.to_ascii_uppercase() as char)).join(parts.as_path()))
        }

        let absolute = normalize_drive(path);
        let original = normalize_drive(&root.0);
        let resolved = normalize_drive(&root.1);
        absolute.strip_prefix(original.as_ref()).or_else(|_| absolute.strip_prefix(resolved.as_ref()))
            .map(Path::to_owned).with_context(|| format!("Select files inside the project: {}", revers_views::display_path(path)))
    }
    #[cfg(not(windows))]
    path.strip_prefix(&root.0).or_else(|_| path.strip_prefix(&root.1)).map(Path::to_owned)
        .with_context(|| format!("Select files inside the project: {}", revers_views::display_path(path)))
}

pub(super) fn render_summary(summary: &LaunchSummary) -> AnyElement {
    let request = &summary.request;
    let backend = match summary.profile.backend {
        BackendKind::Docker => "Docker", BackendKind::WindowsSandbox => "Windows Sandbox", BackendKind::Bridge => "Custom VM",
        BackendKind::WindowsPse => "Windows PSE",
    };
    let guest = match summary.profile.guest { GuestKind::Linux => "Linux", GuestKind::Windows => "Windows" };
    let (kind, target) = match &request.target {
        Target::Program { path } => ("Program", path), Target::BashScript { path } => ("Bash script", path),
    };
    let cwd = if request.cwd.as_os_str().is_empty() { ".".into() } else { revers_views::display_path(&request.cwd) };
    let policy = summary.profile.policy;
    let runtime = policy.run_timeout.map(|timeout| format!("{} ms", timeout.as_millis())).unwrap_or_else(|| "No limit".into());
    let mut panel = v_flex().gap_1()
        .child(Label::new("Review Launch").text_lg())
        .child(Label::new(format!("{} · {backend} · {guest} · Strict offline", summary.profile.name)))
        .child(Label::new(summary.profile.native_identity.clone()));
    if let ProfileSource::WindowsPse { sdk_version, .. } = &summary.profile.source {
        panel = panel.child(Label::new(format!("Built-in Microsoft MXC SDK {sdk_version}")));
    }
    panel.when_some(summary.profile.docker.as_ref(), |panel, docker| {
            panel.child(Label::new(format!("Docker endpoint: {}", docker.local_endpoint)))
        })
        .child(Label::new(format!("Project: {}", revers_views::display_path(&request.root))))
        .child(Label::new(format!("{kind}: {}", revers_views::display_path(target))))
        .child(Label::new(format!("Working directory: {cwd}")))
        .child(Label::new(format!("Arguments: {}", serde_json::json!(request.args))))
        .child(Label::new(if request.gui { "Open guest window" } else { "No guest window requested" }))
        .child(Label::new(format!("Start {} ms · Stop {} ms · Run {runtime}",
            policy.startup_timeout.as_millis(), policy.stop_timeout.as_millis())))
        .child(Label::new(format!("Snapshot: {}", summary.snapshot_digest)))
        .children(summary.files.iter().map(|path| Label::new(revers_views::display_path(path))))
        .into_any_element()
}

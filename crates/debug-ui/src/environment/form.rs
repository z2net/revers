use anyhow::Context as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use revers_environments::{BackendKind, LaunchKind, LaunchRequest, LaunchSummary, ProfileSource, Target, prepare};

use super::*;

impl DebugPanel {
    pub(in crate::environment) fn show_environment_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.weak_entity();
        let revision = self.environment.revision;
        let dialog = window.open_dialog(cx, move |dialog, _, cx| {
            let Some(panel) = panel.upgrade() else { return dialog };
            let state = &panel.read(cx).environment;
            let Some(prepared) = &state.review else { return dialog };
            let summary = prepared.summary();
            let (cancel, confirm, dismiss) = (panel.downgrade(), panel.downgrade(), panel.downgrade());
            dialog.title("Review isolated Debug launch").overlay_closable(false)
                .on_cancel(move |_, _, cx| {
                    let _ = dismiss.update(cx, |panel, cx| {
                        if panel.environment.revision == revision {
                            panel.environment.dialog = None;
                            panel.cancel_environment_review(cx);
                        }
                    });
                    true
                })
                .child(render_summary(summary))
                .footer(h_flex().gap_2()
                    .child(Button::new("cancel-isolated-debug").small().ghost().label("Cancel")
                        .on_click(move |_, _, cx| {
                            let _ = cancel.update(cx, |panel, cx| {
                                if panel.environment.revision == revision {
                                    panel.cancel_environment_review(cx);
                                }
                            });
                        }))
                    .child(Button::new("approve-isolated-debug").small().label(format!("Debug in {}", summary.profile.name))
                        .on_click(move |_, window, cx| {
                            let _ = confirm.update(cx, |panel, cx| {
                                if panel.environment.revision != revision { return }
                                if let Some(prepared) = panel.environment.review.take() {
                                    panel.cancel_environment_review(cx);
                                    panel.start_environment(prepared, window, cx);
                                }
                            });
                        })))
        });
        self.environment.dialog = Some((window.window_handle(), dialog));
    }

    pub(crate) fn prepare_environment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let DebugDestination::Isolated(profile) = &self.environment.destination else { return };
        let profile = profile.clone();
        let program = PathBuf::from(self.program.read(cx).value().as_str());
        let cwd = PathBuf::from(self.environment.cwd.read(cx).value().as_str());
        let files = self.environment.files.clone();
        let args = self.args.read(cx).value();
        let root = self.root.clone();
        let gui = profile.summary().backend == BackendKind::Bridge && self.environment.gui;
        let revision = self.environment.revision;
        let task = cx.background_spawn(async move {
            let program = relative_input(&root, &program)?;
            let cwd = if cwd.as_os_str().is_empty() { cwd } else { relative_input(&root, &cwd)? };
            let mut files = files.iter().map(|path| relative_input(&root, path)).collect::<anyhow::Result<Vec<_>>>()?;
            files.push(program.clone());
            let args = serde_json::from_str::<Vec<String>>(&args).context("Arguments must be a JSON array of strings")?;
            let request = LaunchRequest { kind: LaunchKind::Debug, gui, root, target: Target::Program { path: program },
                cwd, args, files };
            Ok::<_, anyhow::Error>(prepare(&profile, request)?)
        });
        self.environment.preparing = true;
        self.status.clear();
        cx.spawn_in(window, async move |entity, cx| {
            let mut delivery = Some(task.await);
            let _ = entity.update_in(cx, |this, window, cx| {
                if this.environment.revision != revision {
                    return;
                }
                this.environment.preparing = false;
                match delivery.take().expect("The launch result is delivered once") {
                    Ok(prepared) => {
                        this.environment.review = Some(prepared);
                        this.show_environment_review(window, cx);
                    }
                    Err(error) => this.fail(format!("Cannot prepare Debug launch: {error:#}"), cx),
                }
                cx.notify();
            });
            if let Some(Ok(prepared)) = delivery {
                cx.background_spawn(async move { drop(prepared) }).detach();
            }
        }).detach();
        cx.notify();
    }

    pub(crate) fn preparing_environment(&self) -> bool {
        self.environment.preparing || self.environment.review.is_some()
    }

    fn pick_environment_files(&self, cx: &mut Context<Self>) {
        let revision = self.environment.revision;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: true, prompt: Some("Add files to the Debug snapshot".into()),
        });
        cx.spawn(async move |entity, cx| {
            let result = picker.await;
            let _ = entity.update(cx, |this, cx| {
                if this.environment.revision != revision || this.running() {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) => {
                        for path in paths {
                            if !this.environment.files.contains(&path) {
                                this.environment.files.push(path);
                            }
                        }
                        cx.notify();
                    }
                    Ok(Err(error)) => this.fail(error.to_string(), cx),
                    _ => {}
                }
            });
        }).detach();
    }

    pub(crate) fn guest_launch_fields(&self, cx: &Context<Self>) -> impl IntoElement {
        let gui_available = matches!(&self.environment.destination,
            DebugDestination::Isolated(profile) if profile.summary().backend == BackendKind::Bridge);
        let windows_pse = matches!(&self.environment.destination,
            DebugDestination::Isolated(profile) if profile.summary().backend == BackendKind::WindowsPse);
        v_flex().gap_2().min_w_0()
            .when(windows_pse, |body| body.child(Label::new("Windows PSE supports console Run. Debug is unavailable.")))
            .child(h_flex().gap_2().flex_wrap()
                .child(self.path_field("pick-guest-debug-cwd", "Working directory", &self.environment.cwd, cx))
                .child(Checkbox::new("guest-debug-window").label("Open guest window")
                    .disabled(!gui_available).checked(gui_available && self.environment.gui)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.environment.gui = *checked;
                        cx.notify();
                    }))))
            .children(self.environment.files.iter().enumerate().map(|(index, path)| {
                h_flex().gap_2().flex_wrap()
                    .child(Label::new(dunce::simplified(path).display().to_string()))
                    .child(Button::new(("remove-debug-file", index)).small().ghost().label("Remove")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if index < this.environment.files.len() {
                                this.environment.files.remove(index);
                                cx.notify();
                            }
                        })))
            }))
            .child(Button::new("add-debug-files").small().label("Add files to snapshot…")
                .on_click(cx.listener(|this, _, _, cx| this.pick_environment_files(cx))))
    }
}

fn render_summary(summary: &LaunchSummary) -> impl IntoElement {
    let profile = &summary.profile;
    let request = &summary.request;
    let target = match &request.target {
        Target::Program { path } | Target::BashScript { path } => path.display(),
    };
    let cwd = if request.cwd.as_os_str().is_empty() { ".".into() } else { request.cwd.display().to_string() };
    let argv = serde_json::to_string(&request.args).expect("A string array is JSON serializable");
    let body = v_flex().id("debug-snapshot-summary").gap_2().max_h(px(420.)).overflow_y_scrollbar()
        .child(Label::new(format!("{} · {:?} · {:?} · {:?}", profile.name, profile.backend, profile.guest, profile.isolation)));
    let (body, launcher) = match &profile.source {
        ProfileSource::Installed { executable, executable_digest, guest_launcher } => (
            body.child(Label::new(format!("Provider {} · {executable_digest}", executable.display()))),
            guest_launcher.as_ref(),
        ),
        ProfileSource::WindowsPse { sdk_version, .. } =>
            (body.child(Label::new(format!("Built-in Microsoft MXC SDK {sdk_version}"))), None),
    };
    body
        .child(Label::new(format!("Environment {}", profile.native_identity)))
        .child(Label::new(format!("Startup timeout {:?} · Stop timeout {:?}", profile.policy.startup_timeout,
            profile.policy.stop_timeout)))
        .when_some(profile.policy.run_timeout, |body, timeout| {
            body.child(Label::new(format!("Run timeout {timeout:?}")))
        })
        .when_some(launcher, |body, launcher| {
            body.child(Label::new(format!("Launcher {} · {}", launcher.executable.display(), launcher.digest)))
        })
        .child(Label::new(format!("Program {target}")))
        .child(Label::new(format!("Working directory {cwd}")))
        .child(Label::new(format!("Arguments {argv}")))
        .child(Label::new(if request.gui { "Guest window enabled" } else { "Guest window disabled" }))
        .child(Label::new(format!("Snapshot {}", summary.snapshot_digest)))
        .child(Label::new("Approved files and source paths"))
        .children(summary.files.iter().map(|path| {
            let ordinary = dunce::simplified(path);
            if ordinary == path.as_path() {
                Label::new(path.display().to_string())
            } else {
                Label::new(format!("{} · {}", ordinary.display(), path.display()))
            }
        }))
}

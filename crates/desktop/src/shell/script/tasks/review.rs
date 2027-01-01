use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::command::{Command, CommandItem};
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Request, Stage, TaskSelection};
use super::super::{ScriptOutput, launch_form::render_summary};
use crate::workspace::keymap_actions::{MenuCommand, workbench};

impl ScriptOutput {
    pub(in crate::shell) fn render_project_tasks(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let revision = self.project_tasks.revision;
        let cancel = Button::new("cancel-project-task").small().ghost().label("Cancel")
            .on_click(cx.listener(|this, _, window, cx| this.dismiss_project_task(window, cx)));
        let back = Button::new("project-task-list").small().ghost().label("Task List")
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(read_context) = this.project_tasks.read_context.clone() {
                    this.open_project_tasks(TaskSelection::Catalog, read_context, window, cx);
                }
            }));
        let controls = h_flex().flex_shrink_0().flex_wrap().gap_2().pt_2().border_t_1().border_color(cx.theme().border)
            .child(cancel);
        let (content, controls, scroll) = match &self.project_tasks.stage {
            Stage::Idle => return None,
            Stage::Loading => (v_flex().gap_2().child(Label::new("Reading project task…")), controls, false),
            Stage::Message(message) => (v_flex().gap_2().child(Label::new(message.clone())), controls.child(back), true),
            Stage::Catalog { catalog, command } => {
                let entity = cx.weak_entity();
                let entries = catalog.entries.iter().map(|entry| {
                    let error = entry.definition.as_ref().err().cloned();
                    let label = entry.label.clone();
                    CommandItem::new().label(label.clone()).disabled(error.is_some()).child(move |_, cx| {
                        h_flex().gap_2().min_w_0()
                            .child(div().truncate().child(label.clone()))
                            .when_some(error.as_ref(), |row, error| row.child(div().flex_1().min_w_0().truncate()
                                .text_xs().text_color(cx.theme().muted_foreground).child(error.clone())))
                    })
                });
                let menu = command.clone();
                let content = v_flex().gap_2().key_context(workbench::command_menu_context("ProjectTaskPicker"))
                    .on_action(cx.listener(move |this, action: &MenuCommand, window, cx| {
                        if this.project_tasks.revision != revision { return }
                        if *action == MenuCommand::Cancel && menu.read(cx).focus_handle(cx).contains_focused(window, cx)
                            && !workbench::input_is_composing(window, cx)
                        {
                            this.dismiss_project_task(window, cx);
                        } else {
                            workbench::command_menu(&menu, *action, window, cx);
                        }
                    }))
                    .child(Label::new(revers_views::display_path(&catalog.root.join(super::TASK_FILE))))
                    .child(Command::new(command).small().aria_label("Project tasks").placeholder("Find a project task")
                        .items(entries).on_confirm(move |index, window, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                if this.project_tasks.revision == revision {
                                    this.review_project_task(index.row, None, window, cx);
                                }
                            });
                        }));
                (content, controls, false)
            }
            Stage::Review(review) => {
                let run = |label: String| Button::new("confirm-project-task").small().label(label)
                    .disabled(self.project_tasks.busy).on_click(cx.listener(|this, _, window, cx| {
                        this.confirm_project_task(window, cx);
                    }));
                let content = v_flex().gap_2().child(Label::new("Review Project Task").text_lg())
                    .child(Label::new(review.definition.label.clone()))
                    .child(Label::new(revers_views::display_path(&review.identity.root.join(super::TASK_FILE))))
                    .when(!review.definition.ignored.is_empty(), |content| {
                        content.child(Label::new(format!("Zed-only fields: {}", review.definition.ignored.join(", "))))
                    });
                match &review.request {
                    Request::Local(task) => (content
                        .when(task.label != review.definition.label, |content| content.child(Label::new(task.label.clone())))
                        .child(Label::new("Local (host) · Runs with your account permissions"))
                        .child(Label::new(format!("GNU Bash: {} · {}", revers_views::display_path(&task.bash), task.bash_version)))
                        .child(Label::new(format!("Working directory: {}", revers_views::display_path(&task.cwd))))
                        .child(review_text("Bash command", &task.program))
                        .child(review_text("Arguments", &serde_json::json!(task.args).to_string()))
                        .child(review_text("Environment overrides", &serde_json::json!(task.overrides).to_string()))
                        .child(review_text("Source variables", &serde_json::json!(task.variables).to_string())),
                        controls.child(back).child(run("Run Task".into())), true),
                    Request::Isolated(task) => {
                        let name = &task.profile.summary().name;
                        let content = content.child(Label::new(format!("Isolated · {name}")))
                            .child(Label::new(format!("Configured guest Bash: {}", task.bash)))
                            .child(Label::new(format!("Staged script: {}", revers_views::display_path(&task.target))))
                            .child(Label::new(format!("Staged working directory: {}", if task.cwd.as_os_str().is_empty() {
                                ".".into()
                            } else { revers_views::display_path(&task.cwd) })))
                            .child(review_text("Arguments", &serde_json::json!(task.args).to_string()));
                        if let Some(staged) = &review.staged {
                            (content.child(render_summary(staged.summary())),
                                controls.child(back).child(run(format!("Run in {name}"))), true)
                        } else {
                            let files = review.files.iter().enumerate().map(|(index, file)| h_flex().gap_2()
                                .child(Label::new(revers_views::display_path(file)))
                                .child(Button::new(("remove-task-input", index)).small().ghost().label("Remove")
                                    .disabled(self.project_tasks.busy).on_click(cx.listener(move |this, _, _, cx| {
                                        if let Stage::Review(review) = &mut this.project_tasks.stage && index < review.files.len() {
                                            review.files.remove(index);
                                            cx.notify();
                                        }
                                    }))));
                            let content = content.child(Label::new("Only the script and selected files are copied to the guest."))
                                .children(files);
                            let controls = controls.child(back)
                                    .child(Button::new("add-task-inputs").small().ghost().label("Add files…")
                                        .disabled(self.project_tasks.busy).on_click(cx.listener(|this, _, window, cx| {
                                            this.pick_task_files(window, cx);
                                        })))
                                    .child(Button::new("stage-project-task").small().label("Review Staging")
                                        .disabled(self.project_tasks.busy).on_click(cx.listener(|this, _, window, cx| {
                                            this.stage_project_task(window, cx);
                                        })));
                            (content, controls, true)
                        }
                    }
                }
            }
        };
        let body = div().id("project-task-content").min_h_0().min_w_0().flex_1().child(content);
        let body = if scroll { body.overflow_y_scrollbar().into_any_element() } else { body.into_any_element() };
        Some(v_flex().id("project-tasks").min_h_0().flex_1().px_2().py_2().gap_2().overflow_hidden()
            .when(self.project_tasks.busy, |panel| panel.child(Label::new("Checking task…")))
            .child(body)
            .child(controls).into_any_element())
    }
}

fn review_text(label: &'static str, text: &str) -> impl IntoElement {
    v_flex().gap_1().child(Label::new(label).text_sm()).child(div().text_sm().child(text.to_owned()))
}

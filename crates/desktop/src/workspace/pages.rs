use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::extensions::ExtensionsPage;
use crate::settings::{SettingsChange, SettingsPage, SettingsStatus, StartupView, WorkspaceSettings};

use super::{Mode, Workspace, palette::WorkbenchCommand};

pub(super) const PAGES_PANEL: &str = "Workspace Pages";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkspacePage {
    Welcome,
    Settings,
    Extensions,
}

const PAGES: [WorkspacePage; 3] = [WorkspacePage::Welcome, WorkspacePage::Settings, WorkspacePage::Extensions];
const PAGE_NAMES: [&str; 3] = ["Welcome", "Settings", "Extensions"];

pub(super) struct ReturnPoint {
    pub(super) center: &'static str,
    pub(super) focus: Option<WeakFocusHandle>,
}

pub(super) struct PageHost {
    workspace: WeakEntity<Workspace>,
    settings: Entity<WorkspaceSettings>,
    settings_page: Entity<SettingsPage>,
    extensions: Entity<ExtensionsPage>,
    pub(super) current: WorkspacePage,
    focus: FocusHandle,
    message: Option<String>,
    _observe: Subscription,
}

impl PageHost {
    pub(super) fn new(
        workspace: WeakEntity<Workspace>, settings: Entity<WorkspaceSettings>, window: &mut Window, cx: &mut Context<Self>,
    ) -> Self {
        let settings_page = cx.new(|cx| SettingsPage::new(settings.clone(), window, cx));
        let extensions = cx.new(|cx| ExtensionsPage::new(settings.clone(), window, cx));
        let observe = cx.observe(&settings, |_, _, cx| cx.notify());
        Self {
            workspace, settings, settings_page, extensions, current: WorkspacePage::Welcome,
            focus: cx.focus_handle(), message: None, _observe: observe,
        }
    }

    fn welcome(&self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let rows = |choices: [(_, _, _, _); 5]| choices.into_iter()
            .map(move |(id, label, icon, command)| self.welcome_row(id, label, icon, command, window, cx));
        let folder = self.workspace.upgrade().map(|workspace| {
            let root = &workspace.read(cx).root;
            root.file_name().map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| revers_views::display_path(root))
        }).unwrap_or_default();
        let status = self.settings.read(cx).status();
        let preference = Checkbox::new("welcome-startup").label("Show Welcome on startup")
            .checked(self.settings.read(cx).startup_view() == StartupView::Welcome)
            .disabled(!self.settings.read(cx).can_write())
            .on_change({
                let settings = self.settings.clone();
                move |checked, _, cx| settings.update(cx, |settings, cx| {
                    let startup = if *checked { StartupView::Welcome } else { StartupView::Editor };
                    settings.submit(SettingsChange::Startup(startup), cx);
                })
            });
        let workspace = self.workspace.clone();
        let section = |label| div().font_family(cx.theme().mono_font_family.clone())
            .text_size(px(11.)).text_color(cx.theme().muted_foreground).child(label);
        v_flex().size_full().overflow_y_scrollbar()
            .child(v_flex().w_full().min_h(relative(1.)).items_center().justify_center().p_3()
                .child(v_flex().w_full().max_w(px(448.)).flex_shrink_0().gap_6()
                    .child(v_flex().items_center().min_w_0()
                        .child(h_flex().gap_3().items_center()
                            .child(Icon::new(IconName::Cpu).size(px(44.)))
                            .child(div().text_size(px(18.)).child("Welcome to Revers")))
                        .child(div().max_w_full().truncate().text_sm()
                            .text_color(cx.theme().muted_foreground).child(folder)))
                    .child(v_flex().child(section("GET STARTED")).children(rows([
                        ("welcome-new", "New File", IconName::Plus, WorkbenchCommand::NewSource),
                        ("welcome-file", "Open File…", IconName::File, WorkbenchCommand::OpenSource),
                        ("welcome-folder", "Open Folder…", IconName::FolderOpen, WorkbenchCommand::OpenFolder),
                        ("welcome-binary", "Open Binary…", IconName::Cpu, WorkbenchCommand::OpenBinary),
                        ("welcome-palette", "Open Command Palette", IconName::Search, WorkbenchCommand::Palette),
                    ])))
                    .child(v_flex().child(section("CONFIGURE"))
                        .child(self.welcome_row("welcome-settings", "Open Settings", IconName::Settings,
                            WorkbenchCommand::Settings, window, cx))
                        .child(self.welcome_row("welcome-extensions", "Explore Extensions", IconName::PanelRight,
                            WorkbenchCommand::Extensions, window, cx)))
                    .child(v_flex().gap_2()
                        .child(Button::new("welcome-agent").outline().w_full().label("Open Agent Panel")
                            .icon(IconName::ArrowRight).on_click(move |_, window, cx| {
                                let _ = workspace.update(cx, |workspace, cx| {
                                    workspace.execute(WorkbenchCommand::Agent, window, cx);
                                });
                            }))
                        .child(preference)
                        .when_some(match status {
                            SettingsStatus::Error(message) => Some(message.clone()),
                            SettingsStatus::Saving => Some("Saving startup preference…".into()),
                            SettingsStatus::Ready => None,
                        }, |this, message| this.child(div().text_sm()
                            .text_color(cx.theme().muted_foreground).child(message))))))
    }

    fn welcome_row(
        &self, id: &'static str, label: &'static str, icon: IconName, command: WorkbenchCommand,
        window: &Window, cx: &App,
    ) -> Button {
        let workspace = self.workspace.clone();
        let enabled = workspace.upgrade().is_some_and(|workspace| workspace.read(cx).command_enabled(command, cx));
        let shortcut = enabled.then(|| super::keymap_actions::shortcut(command, Some(&self.focus), window, cx)).flatten();
        Button::new(id).ghost().small().h(px(28.)).w_full().justify_start().disabled(!enabled)
            .accessibility_label(label).child(h_flex().w_full().gap_2().items_center()
                .child(Icon::new(icon).size(px(14.)))
                .child(div().min_w_0().flex_1().truncate().text_size(px(14.)).child(label))
                .when_some(shortcut, |row, shortcut| row.child(div().text_xs()
                    .text_color(cx.theme().muted_foreground).child(shortcut))))
            .on_click(move |_, window, cx| {
                let _ = workspace.update(cx, |workspace, cx| workspace.execute(command, window, cx));
            })
    }
}

impl Render for PageHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let back = self.workspace.clone();
        let select = self.workspace.clone();
        let starting = self.current == WorkspacePage::Welcome
            && self.workspace.upgrade().is_some_and(|workspace| workspace.read(cx).pristine_startup);
        let contents = match self.current {
            WorkspacePage::Welcome => self.welcome(window, cx).into_any_element(),
            WorkspacePage::Settings => self.settings_page.clone().into_any_element(),
            WorkspacePage::Extensions => self.extensions.clone().into_any_element(),
        };
        let is_welcome = self.current == WorkspacePage::Welcome;
        let new_source = self.workspace.clone();
        let open_source = self.workspace.clone();
        let return_workspace = self.workspace.clone();
        v_flex().size_full().track_focus(&self.focus)
            .key_context(match self.current {
                WorkspacePage::Welcome => "WorkbenchPages WelcomePage",
                WorkspacePage::Settings => "WorkbenchPages SettingsPage",
                WorkspacePage::Extensions => "WorkbenchPages",
            })
            .when(is_welcome, |page| {
                page.on_action(move |_: &crate::editor::NewSource, window, cx| {
                    let _ = new_source.update(cx, |workspace, cx| {
                        workspace.execute(WorkbenchCommand::NewSource, window, cx);
                    });
                })
                .on_action(move |_: &crate::editor::OpenSource, window, cx| {
                    let _ = open_source.update(cx, |workspace, cx| {
                        workspace.execute(WorkbenchCommand::OpenSource, window, cx);
                    });
                })
            })
            .on_action(move |_: &super::ReturnWorkspace, window, cx| {
                let _ = return_workspace.update(cx, |workspace, cx| workspace.return_to_workspace(window, cx));
            })
            .child(h_flex().h(px(32.)).flex_shrink_0().gap_1().px_1()
                .child(Button::new("workspace-page-back").small().ghost().icon(IconName::ArrowLeft)
                    .accessibility_label("Back to Workspace").tooltip("Back to Workspace")
                    .when(starting, |button| button.label("Continue to Editor"))
                    .on_click(move |_, window, cx| {
                        let _ = back.update(cx, |workspace, cx| workspace.return_to_workspace(window, cx));
                    }))
                .child(div().min_w_0().flex_1().child(TabBar::new("workspace-pages").h(px(32.)).menu(true)
                    .children(PAGE_NAMES.map(|name| Tab::new().rounded_none().label(name)))
                    .selected_index(self.current as usize)
                    .on_click(move |index, window, cx| {
                        if let Some(page) = PAGES.get(*index) {
                            let _ = select.update(cx, |workspace, cx| workspace.show_page(*page, window, cx));
                        }
                    }))))
            .when_some(self.message.as_ref(), |this, message| {
                this.child(div().px_2().text_sm().text_color(cx.theme().danger).child(message.clone()))
            })
            .child(div().flex_1().min_h_0().child(contents))
    }
}

impl Focusable for PageHost {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Workspace {
    pub(super) fn open_keyboard_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(WorkspacePage::Settings, window, cx);
        let revision = self.page_revision;
        let workspace = cx.weak_entity();
        window.on_next_frame(move |window, cx| {
            let settings = workspace.upgrade().and_then(|workspace| {
                let workspace = workspace.read(cx);
                if workspace.closing || workspace.page_revision != revision || workspace.page_return.is_none() {
                    return None;
                }
                let host = workspace.pages.read(cx);
                (host.current == WorkspacePage::Settings).then(|| host.settings_page.clone())
            });
            if let Some(settings) = settings && window.active_dialog(cx).is_none() {
                settings.update(cx, |page, cx| page.open_keyboard(window, cx));
            }
        });
    }

    pub(super) fn show_page(&mut self, page: WorkspacePage, window: &mut Window, cx: &mut Context<Self>) {
        if self.page_return.is_some() && self.pages.read(cx).current == page {
            return;
        }
        if self.page_return.is_none() {
            let center = self.layout().active_center(cx).unwrap_or(self.primary_panel());
            let focus = if self.focus.contains_focused(window, cx) {
                window.focused(cx).map(|handle| handle.downgrade())
            } else {
                self.focused[self.mode as usize].clone()
            };
            self.page_return = Some(ReturnPoint { center, focus });
        }
        self.page_revision = self.page_revision.wrapping_add(1);
        self.pages.update(cx, |host, cx| {
            host.current = page;
            host.message = None;
            cx.notify();
        });
        self.layout().select(PAGES_PANEL, false, window, cx);
        let view = self.pages.read(cx);
        let focus = if page == WorkspacePage::Extensions {
            view.extensions.read(cx).focus_handle(cx)
        } else {
            view.focus.clone()
        };
        self.restore_after_page(Some(focus.downgrade()), None, window, cx);
    }

    fn primary_panel(&self) -> &'static str {
        match self.mode {
            Mode::Ide => "Source",
            Mode::Ade => "Agent",
        }
    }

    pub(super) fn dismiss_page(&mut self, window: &mut Window, cx: &mut App) -> Option<ReturnPoint> {
        let point = self.page_return.take()?;
        self.page_revision = self.page_revision.wrapping_add(1);
        if !self.layout().has_in_center(point.center, cx) {
            self.layout().select(self.primary_panel(), false, window, cx);
        }
        self.layout().select(point.center, false, window, cx);
        Some(point)
    }

    pub(super) fn return_to_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(point) = self.dismiss_page(window, cx) {
            self.pristine_startup = false;
            self.restore_after_page(point.focus, Some(point.center), window, cx);
        }
    }

    pub(super) fn restore_after_page(
        &self, focus: Option<WeakFocusHandle>, fallback: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        let revision = self.page_revision;
        let workspace = cx.weak_entity();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    if workspace.page_revision != revision || !workspace.focus.is_focused(window) {
                        return;
                    }
                    if let Some(focus) = focus.and_then(|focus| focus.upgrade()).filter(|f| f.is_rendered(window)) {
                        focus.focus(window, cx);
                    } else if let Some(fallback) = fallback {
                        match fallback {
                            "Source" => workspace.show_source(window, cx),
                            "Agent" => workspace.agents.read(cx).focus_handle(cx).focus(window, cx),
                            _ => workspace.layout().select(fallback, true, window, cx),
                        }
                    }
                });
            });
        });
    }

    pub(super) fn pick_from_page(&mut self, command: WorkbenchCommand, window: &mut Window, cx: &mut Context<Self>) {
        if self.page_picker.is_some() {
            return;
        }
        let revision = self.page_revision;
        self.page_picker = Some(revision);
        self.pages.update(cx, |page, cx| {
            page.message = None;
            cx.notify();
        });
        let workspace = cx.weak_entity();
        match command {
            WorkbenchCommand::OpenFolder => {
                let handle = window.window_handle();
                self.files.update(cx, |files, cx| files.choose_with_result(move |result, cx| {
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            let _ = workspace.update(cx, |workspace, cx| {
                                if workspace.finish_page_picker(revision, result, cx) {
                                    workspace.return_to_workspace(window, cx);
                                }
                            });
                        });
                    });
                }, cx));
            }
            WorkbenchCommand::OpenBinary => self.analysis.update(cx, |analysis, cx| {
                analysis.pick_with_result(window, cx, move |result, window, cx| {
                    window.defer(cx, move |window, cx| {
                        let _ = workspace.update(cx, |workspace, cx| {
                            if workspace.finish_page_picker(revision, result, cx) {
                                workspace.show_analysis(window, cx);
                            }
                        });
                    });
                });
            }),
            WorkbenchCommand::OpenSource | WorkbenchCommand::OpenFiles => {
                let multiple = matches!(command, WorkbenchCommand::OpenFiles);
                let picker = cx.prompt_for_paths(PathPromptOptions {
                    files: true, directories: false, multiple,
                    prompt: Some(if multiple { "Open files" } else { "Open a file" }.into()),
                });
                cx.spawn_in(window, async move |this, cx| {
                    let result = match picker.await {
                        Ok(Ok(paths)) => Ok(paths.filter(|paths| !paths.is_empty())),
                        Ok(Err(error)) => Err(error.to_string()),
                        Err(_) => Ok(None),
                    };
                    let _ = this.update_in(cx, |workspace, window, cx| {
                        let ready = result.as_ref().map(Option::is_some).map_err(Clone::clone);
                        if workspace.finish_page_picker(revision, ready, cx) && let Ok(Some(paths)) = result {
                            workspace.show_source(window, cx);
                            workspace.sources.update(cx, |sources, cx| sources.open_paths(paths, None, window, cx));
                        }
                    });
                }).detach();
            }
            _ => unreachable!("only file pickers start from a page"),
        }
    }

    pub(super) fn pick_files_or_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page_picker.is_some() || !self.files.read(cx).can_choose_root() {
            return;
        }
        let revision = self.page_revision;
        let root = self.root.clone();
        self.page_picker = Some(revision);
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: true, multiple: true, prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    cx.background_executor().spawn(async move { classify_open_paths(paths) }).await.map(Some)
                }
                Ok(Err(error)) => Err(error.to_string()),
                _ => Ok(None),
            };
            let current = this.clone();
            let _ = this.update_in(cx, |workspace, window, cx| {
                if workspace.page_picker != Some(revision) {
                    return;
                }
                if workspace.closing || workspace.page_revision != revision || workspace.root != root
                    || window.active_dialog(cx).is_some()
                {
                    workspace.page_picker = None;
                    return;
                }
                match result {
                    Ok(Some(OpenSelection::Folder(folder))) => {
                        let handle = window.window_handle();
                        let owner = current.clone();
                        workspace.files.update(cx, |files, cx| files.open_selected_root(folder, move |cx| {
                            current.upgrade().is_some_and(|current| {
                                let workspace = current.read(cx);
                                workspace.page_picker == Some(revision) && workspace.page_revision == revision
                                    && workspace.root == root && !workspace.closing
                            })
                        }, move |result, cx| {
                            cx.defer(move |cx| {
                                let _ = handle.update(cx, |_, window, cx| {
                                    let _ = owner.update(cx, |workspace, cx| {
                                        workspace.page_picker = None;
                                        if workspace.page_revision == revision {
                                            match result {
                                                Ok(true) => workspace.return_to_workspace(window, cx),
                                                Err(error) => window.push_notification(error, cx),
                                                Ok(false) => {}
                                            }
                                        }
                                    });
                                });
                            });
                        }, cx));
                    }
                    Ok(Some(OpenSelection::Files(paths))) => {
                        workspace.page_picker = None;
                        workspace.show_source(window, cx);
                        workspace.sources.update(cx, |sources, cx| sources.open_paths(paths, None, window, cx));
                    }
                    outcome => {
                        workspace.page_picker = None;
                        if let Err(error) = outcome {
                            window.push_notification(error, cx);
                        }
                    }
                }
            });
        }).detach();
    }

    fn finish_page_picker(&mut self, revision: u64, result: Result<bool, String>, cx: &mut Context<Self>) -> bool {
        if self.page_picker != Some(revision) {
            return false;
        }
        self.page_picker = None;
        let current = self.page_return.is_some() && self.page_revision == revision;
        self.pages.update(cx, |page, cx| {
            if current && let Err(message) = &result {
                page.message = Some(message.clone());
            }
            cx.notify();
        });
        current && matches!(result, Ok(true))
    }
}

enum OpenSelection {
    Folder(PathBuf),
    Files(Vec<PathBuf>),
}

fn classify_open_paths(paths: Vec<PathBuf>) -> Result<OpenSelection, String> {
    for path in &paths {
        let kind = std::fs::metadata(path).map_err(|error| format!("Cannot open the selected path: {error}"))?;
        if kind.is_dir() {
            return if paths.len() == 1 {
                Ok(OpenSelection::Folder(path.clone()))
            } else {
                Err("Choose one project folder or select only files.".into())
            };
        }
        if !kind.is_file() {
            return Err("Select a regular file or project folder.".into());
        }
    }
    Ok(OpenSelection::Files(paths))
}

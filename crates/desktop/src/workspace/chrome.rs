use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, IconName, Selectable, Sizable, TITLE_BAR_HEIGHT, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use crate::editor::{Sources, file_tabs};
use crate::layout::Layout;

use super::{Bottom, Left, Mode, Right, Workspace, palette::{COMMANDS, WorkbenchCommand}};

pub(super) struct DocumentPane {
    view: AnyView,
    sources: Entity<Sources>,
    analysis_active: bool,
    _observe: Subscription,
}

impl DocumentPane {
    pub(super) fn new(
        view: AnyView, sources: Entity<Sources>, analysis_active: bool, cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&sources, |_, _, cx| cx.notify());
        Self { view, sources, analysis_active, _observe: observe }
    }
}

impl Render for DocumentPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().size_full()
            .child(file_tabs(&self.sources, self.analysis_active, cx))
            .child(div().flex_1().min_h_0().child(self.view.clone()))
    }
}

impl Workspace {
    pub(super) fn uses_title_toolbar(layout: &Layout, window: &Window, cx: &App) -> bool {
        window.viewport_size().width >= px(900.) && Self::title_toolbar_width(layout, cx) >= px(140.)
            && layout.visible("Threads", cx)
    }

    fn title_toolbar_width(layout: &Layout, cx: &App) -> Pixels {
        let dock = layout.area.read(cx).dock_size(Right).unwrap_or_default();
        let controls = if cfg!(target_os = "windows") { TITLE_BAR_HEIGHT * 3. } else { px(0.) };
        dock - controls
    }

    pub(super) fn sync_threads_toolbar(&self, window: &Window, cx: &mut Context<Self>) {
        let external = Self::uses_title_toolbar(self.layout(), window, cx);
        self.threads.update(cx, |threads, cx| threads.set_toolbar_external(external, cx));
        cx.notify();
    }

    pub(super) fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace = cx.weak_entity();
        let close_target = workspace.clone();
        let comparison = self.sources.read(cx).comparison_focused(window, cx);
        let subject = window.focused(cx);
        let name = self.root.file_name().filter(|name| !name.is_empty())
            .map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| revers_views::display_path(&self.root));
        let menu = Button::new("workspace-menu").xsmall().compact().size(px(24.)).ghost().icon(IconName::Menu)
            .accessibility_label("Workspace menu")
            .tooltip("Workspace menu")
            .dropdown_menu(move |menu, window, cx| {
                let Some(workspace) = workspace.upgrade() else { return menu };
                [(1, "File"), (5, "Edit"), (2, "View"), (3, "Run")].into_iter().fold(menu, |menu, (group, title)| {
                    let submenu = PopupMenu::build(window, cx, |menu, window, cx| {
                        COMMANDS.iter().filter(|entry| entry.group == group).fold(menu, |menu, entry| {
                            let enabled = workspace.read(cx).command_enabled_in_scope(entry.command, comparison, cx);
                            let this = workspace.downgrade();
                            let shortcut = enabled.then(|| {
                                super::keymap_actions::shortcut(entry.command, subject.as_ref(), window, cx)
                            }).flatten();
                            let item = if shortcut.is_some() {
                                PopupMenuItem::element(move |_, cx| entry.row(shortcut.clone(), cx))
                                    .accessibility_label(entry.label)
                            } else {
                                PopupMenuItem::new(entry.label)
                            };
                            menu.item(item.disabled(!enabled).on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.execute_in_scope(entry.command, comparison, window, cx));
                            }))
                        })
                    });
                    menu.item(PopupMenuItem::submenu(title, submenu))
                }).separator().item(PopupMenuItem::new("Close Workspace").on_click({
                    let workspace = workspace.downgrade();
                    move |_, window, cx| {
                        let _ = workspace.update(cx, |this, cx| this.execute(WorkbenchCommand::Close, window, cx));
                    }
                }))
            });
        let background = if window.is_window_active() {
            // Kit Root already paints the same Espresso backdrop across the window.
            transparent_black()
        } else {
            rgb(crate::theme::INACTIVE_TITLE).into()
        };
        let bar = TitleBar::new().bg(background);
        let bar = if cfg!(target_os = "windows") { bar.pl(px(6.)) } else { bar };
        bar
            .on_close_window(move |_, window, cx| {
                if close_target.update(cx, |this, cx| this.request_close(window, cx)).unwrap_or(true) {
                    window.remove_window();
                }
            })
            .child(h_flex().gap(px(2.)).flex_1().min_w_0().child(menu)
                .child(Button::new("workspace-root").xsmall().compact().ghost().label(name).text_size(px(12.))
                    .min_w_0().truncate().tooltip(revers_views::display_path(&self.root))
                    .on_click(cx.listener(|this, _, window, cx| this.execute(WorkbenchCommand::OpenFolder, window, cx))))
                .child(div().flex_1().min_w_0())
                .when(Self::uses_title_toolbar(self.layout(), window, cx), |row| {
                    // Occlude the surrounding native caption hitbox inside this interactive child.
                    row.child(div().id("title-threads-toolbar").test_support().occlude().flex_shrink_0()
                        .w(Self::title_toolbar_width(self.layout(), cx))
                        .child(self.threads_toolbar.clone()))
                }))
    }

    pub(super) fn status_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let area = self.layout().area.read(cx);
        let mut status = h_flex().h(px(30.)).flex_shrink_0().px_1().gap_1().items_center()
            .border_t_1().border_color(cx.theme().status_bar_border)
            .child(Button::new("files-dock").xsmall().ghost().icon(IconName::PanelLeft)
                .accessibility_label("Toggle left dock").tooltip("Toggle left dock").selected(area.is_dock_open(Left))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_dock(Left, window, cx))))
            .child(Button::new("status-mode").xsmall().ghost().label(match self.mode { Mode::Ide => "IDE", Mode::Ade => "ADE" })
                .tooltip(match self.mode { Mode::Ide => "Switch to ADE", Mode::Ade => "Switch to IDE" })
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.mode == Mode::Ide {
                        this.show_agent(window, cx);
                    } else {
                        this.switch(Mode::Ide, window, cx);
                    }
                })))
            .when(self.mode == Mode::Ade, |row| row.child(Button::new("status-agent").xsmall().ghost()
                .label("Agent").tooltip("Show Agent").on_click(cx.listener(|this, _, window, cx| this.show_agent(window, cx)))))
            .child(div().flex_1());
        if let Some(keys) = window.pending_input_keystrokes() {
            let os = cx.platform_info().os;
            let keys = keys.iter().map(|key| key.display(os).to_string()).collect::<Vec<_>>().join(" ");
            status = status.child(div().id("pending-shortcut").max_w(px(180.)).truncate().text_xs()
                .text_color(cx.theme().muted_foreground).child(format!("{keys} …")));
        }
        if self.layout().visible("Source", cx) && let Some(editor) = self.sources.read(cx).editor_status(cx) {
            status = status.child(div().px_1().text_xs().text_color(cx.theme().muted_foreground)
                .child(format!("{}:{}    {}", editor.line, editor.column, editor.language)));
        }
        status
            .child(Button::new("status-terminal").xsmall().ghost().icon(Icon::new(IconName::PanelBottom).path("icons/terminal.svg"))
                .accessibility_label("Show Bash").tooltip("Show Bash").selected(self.layout().visible("Bash", cx))
                .on_click(cx.listener(|this, _, window, cx| this.show_bash(window, cx))))
            .child(Button::new("status-debug").xsmall().ghost().icon(Icon::new(IconName::PanelBottom).path("icons/bug.svg"))
                .accessibility_label("Show Debug").tooltip("Show Debug").selected(self.layout().visible("Debug", cx))
                .on_click(cx.listener(|this, _, window, cx| this.layout().show("Debug", window, cx))))
            .child(Button::new("bottom-dock").xsmall().ghost().icon(IconName::PanelBottom)
                .accessibility_label("Toggle bottom dock").tooltip("Toggle bottom dock").selected(area.is_dock_open(Bottom))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_dock(Bottom, window, cx))))
            .child(Button::new("right-dock").xsmall().ghost().icon(IconName::PanelRight)
                .accessibility_label("Toggle right dock").tooltip("Toggle right dock").selected(area.is_dock_open(Right))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_dock(Right, window, cx))))
    }
}

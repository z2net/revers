use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Bottom, Left, Mode, Right, Workspace, WorkspacePage};
use super::keymap_actions::{MenuCommand, workbench};
use crate::editor::{EditorCommand, LanguageServerCommand, ProjectSearchMode};

#[derive(Clone, Copy)]
pub(super) enum WorkbenchCommand {
    OpenFolder,
    OpenPath,
    NewSource,
    OpenSource,
    OpenFiles,
    OpenBinary,
    FindFile,
    FindProjectText,
    EditSource(EditorCommand),
    RecentTabs(bool),
    SourceLanguageServer(LanguageServerCommand),
    ToggleBreakpoint,
    Palette,
    Welcome,
    Settings,
    KeyboardShortcuts,
    Extensions,
    SaveSource,
    SaveSourceAs,
    CloseSource,
    AttachSource,
    Ide,
    Ade,
    Agent,
    Source,
    Analysis,
    Threads,
    Navigate,
    Changes,
    GitChanges,
    ToggleGitFocus,
    ToggleFilesFocus,
    ToggleAgentFocus,
    ToggleDebugFocus,
    RefreshGit,
    Bash,
    ToggleTerminal,
    RunScript,
    RunProjectTask,
    RepeatProjectTask,
    Debug,
    DebugControl(revers_debug_ui::DebugKeyCommand),
    Run,
    StopRun,
    UseAnalysisInDebug,
    ToggleLeft,
    ToggleRight,
    ToggleBottom,
    Close,
}

use WorkbenchCommand::*;

pub(super) struct CommandEntry {
    pub command: WorkbenchCommand,
    pub label: &'static str,
    pub group: u8,
}

impl CommandEntry {
    pub(super) fn row(&self, shortcut: Option<String>, cx: &App) -> impl IntoElement + use<> {
        h_flex().h(px(20.)).flex_1().min_w_0().items_center().gap_3()
            .child(div().flex_1().truncate().child(self.label))
            .when_some(shortcut, |row, key| row.child(div().text_xs().text_color(cx.theme().muted_foreground).child(key)))
    }
}

macro_rules! commands {
    ($($group:literal => [$($command:ident $(($argument:expr))? : $label:literal);+ $(;)?]),+ $(,)?) => {
        &[$($(CommandEntry {
            command: $command $(($argument))?, label: $label, group: $group,
        },)+)+]
    };
}

pub(super) const COMMANDS: &[CommandEntry] = commands![
    1 => [
        OpenFolder: "Open Folder";
        NewSource: "New Source";
        OpenSource: "Open Source";
        OpenBinary: "Open Binary";
        FindFile: "Go to File";
        FindProjectText: "Search Project";
        RecentTabs(false): "Switch Recent Source Tabs";
        SaveSource: "Save Source";
        SaveSourceAs: "Save Source As";
        CloseSource: "Close Source";
        AttachSource: "Attach Selection";
    ],
    2 => [
        Ide: "Show IDE";
        Ade: "Show ADE";
        Welcome: "Welcome";
        Settings: "Settings";
        Extensions: "Extensions";
        Agent: "Show Agent";
        Source: "Show Source";
        Analysis: "Show Analysis";
        Threads: "Show Threads";
        Navigate: "Show Navigation";
        Changes: "Show Binary Changes";
        GitChanges: "Show Git Changes";
        RefreshGit: "Refresh Git Changes";
        ToggleLeft: "Toggle Left Dock";
        ToggleRight: "Toggle Right Dock";
        ToggleBottom: "Toggle Bottom Dock";
    ],
    3 => [
        Bash: "Show Bash";
        RunScript: "Run Bash Script";
        RunProjectTask: "Run Project Task…";
        RepeatProjectTask: "Repeat Last Project Task…";
        Debug: "Show Debug";
        Run: "Show Run Output";
        StopRun: "Stop Run";
        DebugControl(revers_debug_ui::DebugKeyCommand::Start): "Start Debugging";
        DebugControl(revers_debug_ui::DebugKeyCommand::Continue): "Continue Debugging";
        DebugControl(revers_debug_ui::DebugKeyCommand::Pause): "Pause Debugging";
        DebugControl(revers_debug_ui::DebugKeyCommand::StepOver): "Debug Step Over";
        DebugControl(revers_debug_ui::DebugKeyCommand::StepInto): "Debug Step Into";
        DebugControl(revers_debug_ui::DebugKeyCommand::StepOut): "Debug Step Out";
        DebugControl(revers_debug_ui::DebugKeyCommand::Stop): "Stop Debugging";
        UseAnalysisInDebug: "Use Analysis Program in Debug";
    ],
    4 => [
        Close: "Close Workspace";
    ],
    5 => [
        EditSource(EditorCommand::Find): "Find in Source";
        EditSource(EditorCommand::Replace): "Replace in Source";
        EditSource(EditorCommand::GoToPosition): "Go to Line or Column";
        EditSource(EditorCommand::Cut): "Cut Source Selection";
        EditSource(EditorCommand::Copy): "Copy Source Selection";
        EditSource(EditorCommand::Paste): "Paste in Source";
        EditSource(EditorCommand::SelectAll): "Select All Source";
        EditSource(EditorCommand::Undo): "Undo Source Edit";
        EditSource(EditorCommand::Redo): "Redo Source Edit";
        EditSource(EditorCommand::DuplicateLinesUp): "Duplicate Lines Up";
        EditSource(EditorCommand::DuplicateLinesDown): "Duplicate Lines Down";
        EditSource(EditorCommand::MoveLinesUp): "Move Lines Up";
        EditSource(EditorCommand::MoveLinesDown): "Move Lines Down";
        EditSource(EditorCommand::ToggleComments): "Toggle Line Comments";
        EditSource(EditorCommand::PreviousTab): "Previous Source Tab";
        EditSource(EditorCommand::NextTab): "Next Source Tab";
    ],
    6 => [
        SourceLanguageServer(LanguageServerCommand::Connect): "Connect Language Server…";
        SourceLanguageServer(LanguageServerCommand::Stop): "Stop Language Server";
        SourceLanguageServer(LanguageServerCommand::Diagnostics): "Language Server Diagnostics";
        SourceLanguageServer(LanguageServerCommand::Definition): "Go to Definition";
        SourceLanguageServer(LanguageServerCommand::References): "Find References";
        SourceLanguageServer(LanguageServerCommand::Hover): "Show Symbol Hover";
        SourceLanguageServer(LanguageServerCommand::Complete): "Complete Symbol";
        SourceLanguageServer(LanguageServerCommand::Rename): "Rename Symbol…";
    ],
];

impl Workspace {
    pub(super) fn command_enabled_in_scope(&self, command: WorkbenchCommand, comparison: bool, cx: &App) -> bool {
        self.command_enabled(command, cx)
            && (!comparison || !matches!(command, EditSource(action) if !action.available_in_comparison()))
            && (!comparison || !matches!(command, SourceLanguageServer(_)))
    }

    pub(super) fn command_enabled(&self, command: WorkbenchCommand, cx: &App) -> bool {
        match command {
            OpenFolder | OpenPath | OpenSource | OpenFiles | OpenBinary => self.page_picker.is_none(),
            FindFile | FindProjectText => self.root.is_absolute() && self.page_picker.is_none(),
            EditSource(command) => self.layout().visible("Source", cx)
                && self.sources.read(cx).editor_command_enabled(command),
            RecentTabs(_) => self.layout().visible("Source", cx) && self.sources.read(cx).can_switch_recent_tabs(),
            SourceLanguageServer(command) => self.layout().visible("Source", cx)
                && self.sources.read(cx).language_server_command_enabled(command, cx),
            ToggleBreakpoint => self.layout().visible("Source", cx) && self.sources.read(cx).path().is_some(),
            SaveSource | SaveSourceAs | CloseSource | AttachSource => self.sources.read(cx).editor_status(cx).is_some(),
            RunScript => self.layout().visible("Source", cx) && self.sources.read(cx).runnable(cx).is_ok(),
            RunProjectTask => !self.closing && self.root.is_absolute() && !self.script.read(cx).running(),
            RepeatProjectTask => !self.closing && self.script.read(cx).can_repeat_project_task(),
            RefreshGit => self.layout().visible(super::git::PANEL, cx),
            StopRun => self.script.read(cx).running(),
            DebugControl(command) => !self.closing && self.debug.read(cx).key_command_enabled(command),
            UseAnalysisInDebug => self.analysis.read(cx).path().is_some(),
            _ => true,
        }
    }

    pub(super) fn execute(&mut self, command: WorkbenchCommand, window: &mut Window, cx: &mut Context<Self>) {
        if !self.command_enabled(command, cx) {
            return;
        }
        if self.page_return.is_some() && matches!(command, OpenFolder | OpenSource | OpenFiles | OpenBinary) {
            self.pick_from_page(command, window, cx);
            return;
        }
        match command {
            OpenFolder => self.files.update(cx, |files, cx| files.choose(cx)),
            OpenPath => self.pick_files_or_folder(window, cx),
            FindFile | FindProjectText => {
                let mode = if matches!(command, FindFile) { ProjectSearchMode::Files } else { ProjectSearchMode::Text };
                let workspace = cx.weak_entity();
                self.sources.update(cx, |sources, cx| {
                    sources.open_project_search(mode, move |window, cx| {
                        let _ = workspace.update(cx, |this, cx| this.execute(OpenBinary, window, cx));
                    }, window, cx);
                });
            }
            EditSource(command) => {
                let comparison = self.sources.read(cx).comparison_focused(window, cx);
                self.sources.update(cx, |sources, cx| sources.editor_command(command, comparison, window, cx));
            }
            RecentTabs(select_last) => self.sources.update(cx, |sources, cx| sources.open_recent_tabs(select_last, window, cx)),
            SourceLanguageServer(command) => self.sources.update(cx, |sources, cx| {
                sources.focus_handle(cx).focus(window, cx);
                sources.language_server_command(command, window, cx);
            }),
            ToggleBreakpoint => self.toggle_source_breakpoint(window, cx),
            NewSource => {
                let reuse_untitled = self.pristine_startup && self.sources.read(cx).path().is_none()
                    && !self.sources.read(cx).dirty();
                self.show_source(window, cx);
                if !reuse_untitled {
                    self.sources.update(cx, |sources, cx| sources.new_source(window, cx));
                }
            }
            OpenSource | SaveSource | SaveSourceAs | CloseSource | AttachSource => {
                self.show_source(window, cx);
                self.sources.update(cx, |sources, cx| match command {
                    OpenSource => sources.choose(window, cx),
                    SaveSource | SaveSourceAs => sources.save(matches!(command, SaveSourceAs), window, cx),
                    CloseSource => sources.close(window, cx),
                    AttachSource => sources.attach(cx),
                    _ => unreachable!(),
                });
            }
            OpenFiles => {
                self.show_source(window, cx);
                self.sources.update(cx, |sources, cx| sources.choose_source(true, window, cx));
            }
            Welcome => self.show_page(WorkspacePage::Welcome, window, cx),
            Palette => self.open_commands(window, cx),
            Settings => self.show_page(WorkspacePage::Settings, window, cx),
            KeyboardShortcuts => self.open_keyboard_shortcuts(window, cx),
            Extensions => self.show_page(WorkspacePage::Extensions, window, cx),
            OpenBinary => {
                self.show_analysis(window, cx);
                self.analysis.update(cx, |analysis, cx| analysis.pick(window, cx));
            }
            Ide => self.switch(Mode::Ide, window, cx),
            Ade => self.switch(Mode::Ade, window, cx),
            Agent => self.show_agent(window, cx),
            Source => self.show_source(window, cx),
            Analysis => self.show_analysis(window, cx),
            Threads => self.layout().show("Threads", window, cx),
            Navigate => self.layout().show("Navigate", window, cx),
            Changes => self.layout().show("Changes", window, cx),
            GitChanges => self.show_git_changes(window, cx),
            ToggleGitFocus if self.layout().panel_focused(super::git::PANEL, window, cx) => self.show_source(window, cx),
            ToggleGitFocus => self.show_git_changes(window, cx),
            ToggleFilesFocus => {
                let focus = self.files.read(cx).focus_handle(cx);
                if focus.contains_focused(window, cx) {
                    self.show_source(window, cx);
                } else {
                    self.layout().select("Files", false, window, cx);
                    focus.focus(window, cx);
                }
            }
            ToggleAgentFocus if self.layout().panel_focused("Agent", window, cx) => self.show_source(window, cx),
            ToggleAgentFocus => self.show_agent(window, cx),
            ToggleDebugFocus if self.layout().panel_focused("Debug", window, cx) => self.show_source(window, cx),
            ToggleDebugFocus => self.layout().show("Debug", window, cx),
            RefreshGit => self.git.update(cx, |git, cx| git.refresh(cx)),
            Bash => self.show_bash(window, cx),
            ToggleTerminal => {
                if self.layout().visible("Bash", cx) {
                    self.toggle_dock(Bottom, window, cx);
                } else {
                    self.show_bash(window, cx);
                }
            }
            RunScript => self.sources.update(cx, |sources, cx| sources.run(cx)),
            RunProjectTask => self.show_project_tasks(false, window, cx),
            RepeatProjectTask => self.show_project_tasks(true, window, cx),
            Debug => self.layout().show("Debug", window, cx),
            DebugControl(command) => {
                if matches!(command, revers_debug_ui::DebugKeyCommand::Start) {
                    self.layout().show("Debug", window, cx);
                }
                self.debug.update(cx, |debug, cx| debug.key_command(command, window, cx));
            }
            Run => self.layout().show("Run", window, cx),
            StopRun => self.script.update(cx, |script, cx| script.stop(cx)),
            UseAnalysisInDebug => self.use_analysis_in_debug(window, cx),
            ToggleLeft => self.toggle_dock(Left, window, cx),
            ToggleRight => self.toggle_dock(Right, window, cx),
            ToggleBottom => self.toggle_dock(Bottom, window, cx),
            Close => {
                if self.request_close(window, cx) {
                    window.remove_window();
                }
            }
        }
    }

    pub(super) fn execute_in_scope(
        &mut self, command: WorkbenchCommand, comparison: bool, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if !self.command_enabled_in_scope(command, comparison, cx) {
            return;
        }
        if let EditSource(action) = command {
            self.sources.update(cx, |sources, cx| sources.editor_command(action, comparison, window, cx));
        } else {
            self.execute(command, window, cx);
        }
    }

    pub(super) fn open_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = cx.new(|cx| CommandState::new(window, cx));
        let focus = state.clone();
        let this = cx.weak_entity();
        let comparison = self.sources.read(cx).comparison_focused(window, cx);
        let subject = window.focused(cx);
        let rows: Vec<_> = COMMANDS.iter().map(|entry| {
            let enabled = self.command_enabled_in_scope(entry.command, comparison, cx);
            let shortcut = enabled.then(|| super::keymap_actions::shortcut(entry.command, subject.as_ref(), window, cx))
                .flatten();
            CommandItem::new().label(entry.label).disabled(!enabled).child(move |_, cx| entry.row(shortcut.clone(), cx))
        }).collect();
        let id = window.open_dialog(cx, move |dialog, window, _| {
            let this = this.clone();
            let menu = state.clone();
            let width = px(610.).min((window.viewport_size().width - px(24.)).max(px(0.)));
            dialog.width(width).p_2().close_button(false).child(v_flex()
                .key_context(workbench::command_menu_context("CommandPalette"))
                .on_action(move |action: &MenuCommand, window, cx| workbench::command_menu(&menu, *action, window, cx))
                .child(Command::new(&state).small()
                    .aria_label("Command palette").placeholder("Find a command").items(rows.iter().cloned())
                    .on_confirm(move |index, window, cx| {
                        if let Some(entry) = COMMANDS.get(index.row) {
                            window.close_dialog(cx);
                            let _ = this.update(cx, |this, cx| {
                                this.execute_in_scope(entry.command, comparison, window, cx);
                            });
                        }
                    })))
        });
        window.on_next_frame(move |window, cx| {
            if window.active_dialog(cx) == Some(id) {
                focus.update(cx, |state, cx| state.focus(window, cx));
            }
        });
    }
}

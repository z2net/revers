use std::fmt;
use std::sync::Arc;

use gpui_kit::base::actions::{Confirm, SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::component::WindowExt;
use gpui_kit::*;
use serde_json::Value;

use crate::editor::{EditorCommand, LanguageServerCommand};

use super::{Workspace, palette::WorkbenchCommand};

pub(crate) mod agent;
mod analysis;
pub(crate) mod debug;
pub(super) mod git;
mod lsp;
mod menus;
mod run;
mod sequence;
pub(crate) mod terminal;
mod unavailable;
pub(crate) mod workbench;
pub(crate) use menus::{MenuCommand, PickerQueryEdit, SearchCommand};
#[cfg(test)]
mod tests;

pub(crate) fn init(cx: &mut App) {
    use super::ReturnWorkspace;
    use crate::keymaps::install;

    let protected = [
        KeyBinding::new("escape", ReturnWorkspace, Some("WorkbenchPages")),
        KeyBinding::new("up", SelectUp, Some("ProjectFiles")),
        KeyBinding::new("down", SelectDown, Some("ProjectFiles")),
        KeyBinding::new("left", SelectLeft, Some("ProjectFiles")),
        KeyBinding::new("right", SelectRight, Some("ProjectFiles")),
        KeyBinding::new("enter", Confirm { secondary: false }, Some("ProjectFiles")),
    ];
    install::init(protected, cx);
}

pub(crate) fn default_bindings(profile: bool, cx: &App) -> Vec<KeyBinding> {
    use super::{OpenCommands, ShowAde, ShowExtensions, ShowIde, ShowSettings};
    use crate::editor::{CloseSource, NewSource, OpenSource, SaveSource};
    use crate::keymaps::install::FALLBACK_RANK;
    const WORKBENCH: &str = "Workbench";
    let keys: [(&str, Box<dyn Action>, &str); 11] = [
        ("secondary-shift-p", Box::new(OpenCommands), WORKBENCH),
        ("secondary-shift-1", Box::new(ShowIde), WORKBENCH),
        ("secondary-shift-2", Box::new(ShowAde), WORKBENCH),
        ("secondary-,", Box::new(ShowSettings), WORKBENCH),
        ("secondary-shift-x", Box::new(ShowExtensions), WORKBENCH),
        ("secondary-s", Box::new(SaveSource), "SourceEditor"),
        ("secondary-o", Box::new(OpenSource), "SourceEditor"),
        ("secondary-n", Box::new(NewSource), "SourceEditor"),
        ("secondary-w", Box::new(CloseSource), "SourceEditor"),
        ("secondary-n", Box::new(NewSource), "WelcomePage"),
        ("secondary-o", Box::new(OpenSource), "WelcomePage"),
    ];
    let binding = |key: &str, action, context: &str, use_key_equivalents| {
        let context = if profile {
            format!("{context} && !(Terminal || AgentCompose || Hex || SettingsPage || SearchPanel || (Input && mode != editor))")
        } else {
            String::from(context)
        };
        KeyBinding::load(key, action, Some(KeyBindingContextPredicate::parse(&context).expect("default context").into()),
            use_key_equivalents, None, cx).expect("default key").with_meta(KeyBindingMetaIndex(FALLBACK_RANK))
    };
    let mut defaults: Vec<_> = keys.into_iter().map(|(key, action, context)| binding(key, action, context, false)).collect();
    if cfg!(target_os = "windows") {
        defaults.push(binding("secondary-,", Box::new(ShowSettings), WORKBENCH, true));
    }
    if !profile {
        defaults.extend(crate::keymaps::install::hex_bindings());
    }
    defaults
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum BindingReason {
    UnknownAction,
    Unsupported(&'static str),
    InvalidArgument(&'static str),
    UnrepresentableContext(Arc<str>),
    UnreachableContext(Arc<str>),
    ProtectedContext(&'static str),
    InvalidKeystroke(String),
}

impl fmt::Display for BindingReason {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownAction => out.write_str("No matching Revers action"),
            Self::Unsupported(reason) | Self::InvalidArgument(reason) | Self::ProtectedContext(reason) => {
                out.write_str(reason)
            }
            Self::UnrepresentableContext(context) => write!(out, "Unsupported context: {context}"),
            Self::UnreachableContext(context) => write!(out, "Context cannot activate in Revers: {context}"),
            Self::InvalidKeystroke(keys) => write!(out, "Invalid keystroke: {keys}"),
        }
    }
}

impl std::error::Error for BindingReason {}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum BindingScope {
    Workbench,
    WorkbenchOrTerminal,
    Source,
    SourceBuffer,
    SourceSearch,
    ProjectFiles,
    ProjectSearch,
    Picker,
    PickerQuery,
    FileFinder,
    Settings,
    KeymapSettings,
    Git,
    Debug,
    Run,
    BashPanel,
    Terminal,
    Agent,
    AgentCompose,
    AgentThreads,
    Analysis,
    AnalysisOrHexGrid,
    AnalysisAddress,
    AnalysisFilter,
    Changes,
    Hex,
    HexCommand,
    HexSearch,
    HexFindField,
    HexOffset,
    HexEdit,
    Menu(MenuCommand),
    Search(SearchCommand),
}

impl BindingScope {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Workbench => "Workbench",
            Self::WorkbenchOrTerminal => "Workbench or Terminal",
            Self::Source => "Source editor",
            Self::SourceBuffer => "Editable Source",
            Self::SourceSearch => "Source search",
            Self::ProjectFiles => "Files",
            Self::ProjectSearch => "Project search",
            Self::Picker => "Picker",
            Self::PickerQuery => "File picker query",
            Self::FileFinder => "File Finder",
            Self::Settings => "Settings or Extensions",
            Self::KeymapSettings => "Keyboard Shortcuts",
            Self::Git => "Git Changes",
            Self::Debug => "Debug",
            Self::Run => "Run",
            Self::BashPanel => "Bash panel",
            Self::Terminal => "Terminal",
            Self::Agent => "Agent",
            Self::AgentCompose => "Agent composer",
            Self::AgentThreads => "Agent threads",
            Self::Analysis => "Analysis",
            Self::AnalysisOrHexGrid => "Analysis or Hex grid",
            Self::AnalysisAddress => "Analysis address",
            Self::AnalysisFilter => "Analysis filter",
            Self::Changes => "Binary Changes",
            Self::Hex => "Hex grid",
            Self::HexCommand => "Hex grid or field",
            Self::HexSearch => "Hex grid or Find",
            Self::HexFindField => "Hex Find field",
            Self::HexOffset => "Hex offset field",
            Self::HexEdit => "Hex edit field",
            Self::Menu(_) => "Local menu",
            Self::Search(_) => "Local search",
        }
    }
}

pub(crate) struct WorkbenchBinding {
    pub(crate) action: Box<dyn Action>,
    pub(crate) scope: BindingScope,
    pub(crate) confirmation: bool,
}

pub(crate) fn task_unbind_targets(name: &str) -> Option<[&'static str; 2]> {
    run::unbind_actions(name).map(|actions| actions.map(|binding| binding.action.name()))
}

pub(crate) fn resolve_picker_query_edit(
    name: &str, argument: Option<&Value>,
) -> Option<Result<WorkbenchBinding, BindingReason>> {
    menus::resolve_picker_query_edit(name, argument)
}

pub(crate) fn asset_unavailable_reason(name: &str) -> Option<&'static str> {
    unavailable::asset_action(name)
}

macro_rules! routes {
    ($($action:ident => $command:ident $(($parameter:path))?),+ $(,)?) => {
        gpui_kit::actions!(revers_keymap, [$($action),+]);

        pub(super) fn routed_action(command: WorkbenchCommand) -> Option<Box<dyn Action>> {
            match command {
                $(WorkbenchCommand::$command $(($parameter))? => Some(Box::new($action)),)+
                _ => None,
            }
        }

        fn own_command(name: &str) -> Option<WorkbenchCommand> {
            match name {
                $(concat!("revers_keymap::", stringify!($action)) => Some(WorkbenchCommand::$command $(($parameter))?),)+
                _ => None,
            }
        }

        pub(super) fn routes<T: InteractiveElement>(root: T, cx: &Context<Workspace>) -> T {
            analysis::routes(run::routes(debug::routes(root, cx), cx), cx)
                .on_action(cx.listener(|workspace, sequence: &sequence::SourceSequence, window, cx| {
                    if workspace.sources.read(cx).focused_editor_is_composing(window, cx) {
                        cx.propagate();
                    } else {
                        sequence.dispatch(window, cx);
                    }
                }))
                .on_action(cx.listener(|workspace, _: &crate::editor::RecentTabsAction, window, cx| {
                    workspace.dispatch_keymap(WorkbenchCommand::RecentTabs(false), window, cx);
                }))
                .on_action(cx.listener(|workspace, _: &crate::editor::RecentTabsLastAction, window, cx| {
                    workspace.dispatch_keymap(WorkbenchCommand::RecentTabs(true), window, cx);
                }))
                $(.on_action(cx.listener(|workspace, _: &$action, window, cx| {
                workspace.dispatch_keymap(WorkbenchCommand::$command $(($parameter))?, window, cx);
            })))+
        }
    };
}

routes!(
    OpenFolder => OpenFolder,
    OpenFiles => OpenFiles,
    OpenPath => OpenPath,
    OpenBinary => OpenBinary,
    FindFile => FindFile,
    FindProjectText => FindProjectText,
    SaveSourceAs => SaveSourceAs,
    AttachSource => AttachSource,
    Welcome => Welcome,
    OpenKeyboardShortcuts => KeyboardShortcuts,
    ShowAgent => Agent,
    ShowSource => Source,
    ShowAnalysis => Analysis,
    ShowThreads => Threads,
    ShowNavigation => Navigate,
    ShowBinaryChanges => Changes,
    ShowGitChanges => GitChanges,
    ToggleGitFocus => ToggleGitFocus,
    ToggleFilesFocus => ToggleFilesFocus,
    ToggleAgentFocus => ToggleAgentFocus,
    ToggleDebugFocus => ToggleDebugFocus,
    RefreshGit => RefreshGit,
    ToggleLeft => ToggleLeft,
    ToggleRight => ToggleRight,
    ToggleBottom => ToggleBottom,
    ShowBash => Bash,
    ToggleTerminal => ToggleTerminal,
    RunScript => RunScript,
    RunProjectTask => RunProjectTask,
    RepeatProjectTask => RepeatProjectTask,
    ShowRun => Run,
    StopRun => StopRun,
    ShowDebug => Debug,
    UseAnalysisInDebug => UseAnalysisInDebug,
    DebugStart => DebugControl(revers_debug_ui::DebugKeyCommand::Start),
    DebugContinue => DebugControl(revers_debug_ui::DebugKeyCommand::Continue),
    DebugPause => DebugControl(revers_debug_ui::DebugKeyCommand::Pause),
    DebugStepOver => DebugControl(revers_debug_ui::DebugKeyCommand::StepOver),
    DebugStepInto => DebugControl(revers_debug_ui::DebugKeyCommand::StepInto),
    DebugStepOut => DebugControl(revers_debug_ui::DebugKeyCommand::StepOut),
    DebugStop => DebugControl(revers_debug_ui::DebugKeyCommand::Stop),
    ConnectLanguageServer => SourceLanguageServer(LanguageServerCommand::Connect),
    StopLanguageServer => SourceLanguageServer(LanguageServerCommand::Stop),
    Diagnostics => SourceLanguageServer(LanguageServerCommand::Diagnostics),
    Definition => SourceLanguageServer(LanguageServerCommand::Definition),
    References => SourceLanguageServer(LanguageServerCommand::References),
    Hover => SourceLanguageServer(LanguageServerCommand::Hover),
    Complete => SourceLanguageServer(LanguageServerCommand::Complete),
    Rename => SourceLanguageServer(LanguageServerCommand::Rename),
    ToggleBreakpoint => ToggleBreakpoint,
);

pub(super) fn command_action(command: WorkbenchCommand) -> Option<Box<dyn Action>> {
    match command {
        WorkbenchCommand::NewSource => Some(Box::new(crate::editor::NewSource)),
        WorkbenchCommand::OpenSource => Some(Box::new(crate::editor::OpenSource)),
        WorkbenchCommand::SaveSource => Some(Box::new(crate::editor::SaveSource)),
        WorkbenchCommand::CloseSource => Some(Box::new(crate::editor::CloseSource)),
        WorkbenchCommand::Palette => Some(Box::new(super::OpenCommands)),
        WorkbenchCommand::Settings => Some(Box::new(super::ShowSettings)),
        WorkbenchCommand::Extensions => Some(Box::new(super::ShowExtensions)),
        WorkbenchCommand::Ide => Some(Box::new(super::ShowIde)),
        WorkbenchCommand::Ade => Some(Box::new(super::ShowAde)),
        WorkbenchCommand::Close => Some(Box::new(super::CloseWorkspace)),
        WorkbenchCommand::RecentTabs(select_last) => Some(crate::editor::recent_tabs_action(select_last)),
        WorkbenchCommand::EditSource(command) => crate::editor::keymap::editor_command_action(command),
        WorkbenchCommand::DebugControl(revers_debug_ui::DebugKeyCommand::Start) => Some(debug::review_launch_action()),
        WorkbenchCommand::RunScript => Some(run::review_script_action()),
        WorkbenchCommand::StopRun => Some(run::stop_action()),
        _ => routed_action(command),
    }
}

pub(super) fn shortcut(command: WorkbenchCommand, focus: Option<&FocusHandle>, window: &Window, cx: &App)
    -> Option<String>
{
    let action = command_action(command)?;
    let binding = window.highest_precedence_binding_for_action_in(action.as_ref(), focus?)?;
    let os = cx.platform_info().os;
    Some(binding.keystrokes().iter().map(|key| key.display(os).to_string()).collect::<Vec<_>>().join(" "))
}

pub(crate) fn resolve(name: &str, argument: Option<&Value>) -> Result<WorkbenchBinding, BindingReason> {
    use WorkbenchCommand::*;

    if sequence::is_sequence(name) {
        return sequence::resolve(argument);
    }
    if let Some(binding) = menus::resolve_menu(name, argument).or_else(|| menus::resolve_search(name, argument)) {
        return binding;
    }

    if matches!(name, "tab_switcher::Toggle" | "revers_keymap::RecentTabsAction" | "revers_keymap::RecentTabsLastAction") {
        let select_last = match argument {
            None => name == "revers_keymap::RecentTabsLastAction",
            Some(Value::Object(options)) if name == "tab_switcher::Toggle" && options.is_empty() => false,
            Some(Value::Object(options)) if name == "tab_switcher::Toggle" && options.len() == 1 => options
                .get("select_last").and_then(Value::as_bool)
                .ok_or(BindingReason::InvalidArgument("select_last must be a boolean"))?,
            _ => return Err(BindingReason::InvalidArgument("Recent source tabs accepts only select_last")),
        };
        let action = crate::editor::recent_tabs_action(select_last);
        return Ok(WorkbenchBinding { action, scope: BindingScope::Source, confirmation: false });
    }
    if let Some(binding) = workbench::resolve(name, argument) {
        return binding;
    }
    if let Some(binding) = lsp::resolve(name, argument) {
        return binding;
    }
    if let Some(binding) = git::resolve(name, argument) {
        return binding;
    }
    if let Some(binding) = debug::resolve(name, argument).or_else(|| run::resolve(name, argument)) {
        return binding;
    }
    if let Some(binding) = terminal::resolve(name, argument).or_else(|| agent::resolve(name, argument)) {
        return binding;
    }
    if let Some(binding) = analysis::resolve(name, argument) {
        return binding;
    }

    let command = own_command(name).or_else(|| Some(match name {
        "workspace::NewFile" | "editor::NewSource" => NewSource,
        "workspace::OpenFiles" => OpenFiles,
        "editor::OpenSource" => OpenSource,
        "workspace::Save" | "workspace::SaveWithoutFormat" | "editor::SaveSource" => SaveSource,
        "workspace::SaveAs" => SaveSourceAs,
        "pane::CloseActiveItem" | "editor::CloseSource" => CloseSource,
        "command_palette::Toggle" | "workspace::OpenCommands" => Palette,
        "zed::OpenSettings" | "workspace::ShowSettings" => Settings,
        "zed::OpenKeymap" => KeyboardShortcuts,
        "zed::Extensions" | "workspace::ShowExtensions" => Extensions,
        "workspace::ShowIde" => Ide,
        "workspace::ShowAde" => Ade,
        "workspace::CloseWindow" | "workspace::CloseWorkspace" => Close,
        "file_finder::Toggle" => FindFile,
        "pane::DeploySearch" => FindProjectText,
        "buffer_search::Deploy" => EditSource(EditorCommand::Find),
        "buffer_search::DeployReplace" => EditSource(EditorCommand::Replace),
        "go_to_line::Toggle" => EditSource(EditorCommand::GoToPosition),
        "pane::ActivatePreviousItem" => EditSource(EditorCommand::PreviousTab),
        "pane::ActivateNextItem" => EditSource(EditorCommand::NextTab),
        "git_panel::Refresh" => RefreshGit,
        "git_panel::ToggleFocus" => ToggleGitFocus,
        "project_panel::ToggleFocus" => ToggleFilesFocus,
        "agent::ToggleFocus" => ToggleAgentFocus,
        "debug_panel::ToggleFocus" => ToggleDebugFocus,
        "workspace::ToggleLeftDock" => ToggleLeft,
        "workspace::ToggleRightDock" => ToggleRight,
        "workspace::ToggleBottomDock" => ToggleBottom,
        "terminal_panel::Toggle" => ToggleTerminal,
        "editor::ToggleBreakpoint" => ToggleBreakpoint,
        "task::Spawn" => RunProjectTask,
        "task::Rerun" => RepeatProjectTask,
        "debugger::Start" => DebugControl(revers_debug_ui::DebugKeyCommand::Start),
        "debugger::Continue" => DebugControl(revers_debug_ui::DebugKeyCommand::Continue),
        "debugger::Pause" => DebugControl(revers_debug_ui::DebugKeyCommand::Pause),
        "debugger::StepOver" => DebugControl(revers_debug_ui::DebugKeyCommand::StepOver),
        "debugger::StepInto" => DebugControl(revers_debug_ui::DebugKeyCommand::StepInto),
        "debugger::StepOut" => DebugControl(revers_debug_ui::DebugKeyCommand::StepOut),
        "debugger::Stop" => DebugControl(revers_debug_ui::DebugKeyCommand::Stop),
        _ => return None,
    }));
    if let Some(command) = command {
        if !(argument.is_none() || name == "pane::CloseActiveItem" && argument.is_some_and(|argument| {
            argument.as_object().is_some_and(|object| object.len() == 1
                && object.get("close_pinned").and_then(Value::as_bool) == Some(false))
        })) {
            return Err(BindingReason::InvalidArgument("The Revers action does not support these arguments"));
        }
        let scope = match command {
            SaveSource | SaveSourceAs | CloseSource | AttachSource | EditSource(_) | SourceLanguageServer(_)
            | RunScript | ToggleBreakpoint => {
                BindingScope::Source
            }
            RefreshGit => BindingScope::Git,
            ToggleTerminal => BindingScope::WorkbenchOrTerminal,
            _ => BindingScope::Workbench,
        };
        let confirmation = matches!(command, Close | CloseSource | RunScript | RunProjectTask | RepeatProjectTask
            | DebugControl(revers_debug_ui::DebugKeyCommand::Start)
            | SourceLanguageServer(LanguageServerCommand::Connect | LanguageServerCommand::Rename));
        let action = command_action(command).ok_or(BindingReason::Unsupported("The owning panel does not expose this action"))?;
        return Ok(WorkbenchBinding { action, scope, confirmation });
    }
    if let Some(binding) = crate::editor::keymap::resolve_editor_action(name, argument) {
        return binding.map(|binding| {
            let scope = if binding.available_in_comparison() { BindingScope::Source } else { BindingScope::SourceBuffer };
            WorkbenchBinding { action: binding.into_action(), scope, confirmation: false }
        });
    }
    if let Some(reason) = unavailable::action(name) {
        return Err(BindingReason::Unsupported(reason));
    }
    Err(BindingReason::UnknownAction)
}

impl Workspace {
    pub(super) fn toggle_source_breakpoint(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, base, line)) = self.sources.read(cx).breakpoint_candidate(window, cx) else { return };
        let root = self.root.clone();
        let verified = base.clone();
        let check = cx.background_spawn(async move { verified.check_saved_version().is_ok() });
        cx.spawn_in(window, async move |workspace, cx| {
            if !check.await {
                return;
            }
            let _ = workspace.update_in(cx, |workspace, window, cx| {
                if workspace.closing || workspace.root != root || window.active_dialog(cx).is_some() {
                    return;
                }
                let current = workspace.sources.read(cx).breakpoint_candidate(window, cx);
                if current.is_some_and(|(current_id, current, current_line)| {
                    current_id == id && current_line == line && current.path == base.path
                        && Arc::ptr_eq(&current.text, &base.text)
                }) {
                    workspace.debug.update(cx, |debug, cx| debug.toggle_source_breakpoint(base.path, line, cx));
                }
            });
        }).detach();
    }

    pub(super) fn keymap_context(&self, cx: &App) -> KeyContext {
        let mut context = KeyContext::new_with_defaults(cx.platform_info().os);
        context.add("Workbench");
        context.set("workbench_mode", match self.mode { super::Mode::Ide => "ide", super::Mode::Ade => "ade" });
        let (session, running, stopped) = self.debug.read(cx).keyboard_phase();
        if session { context.add("debugger_session"); }
        if running { context.add("debugger_running"); }
        if stopped { context.add("debugger_stopped"); }
        context
    }

    pub(super) fn dispatch_keymap(&mut self, command: WorkbenchCommand, window: &mut Window, cx: &mut Context<Self>) {
        if self.sources.read(cx).focused_editor_is_composing(window, cx) {
            cx.propagate();
            return;
        }
        if self.closing || window.active_dialog(cx).is_some() {
            return;
        }
        let comparison = self.sources.read(cx).comparison_focused(window, cx);
        self.execute_in_scope(command, comparison, window, cx);
    }
}

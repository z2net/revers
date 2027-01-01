use std::fmt;
use std::sync::Arc;

use gpui_kit::base::actions::{Confirm, SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::component::WindowExt;
use gpui_kit::*;
use serde_json::Value;

use crate::editor::{EditorCommand, LanguageServerCommand};

use super::{Workspace, palette::WorkbenchCommand};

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
    defaults
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum BindingReason {
    UnknownAction,
    Unsupported(&'static str),
    InvalidArgument(&'static str),
    UnrepresentableContext(Arc<str>),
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
    Git,
    Terminal,
}

pub(crate) struct WorkbenchBinding {
    pub(crate) action: Box<dyn Action>,
    pub(crate) scope: BindingScope,
    pub(crate) confirmation: bool,
}

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = revers_keymap, no_json)]
struct SourceSequence(Vec<SourceSequenceStep>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SourceSequenceStep {
    SelectAll,
    Copy,
    Undo,
    Redo,
    ToggleComments,
}

impl SourceSequenceStep {
    fn command(self) -> EditorCommand {
        match self {
            Self::SelectAll => EditorCommand::SelectAll,
            Self::Copy => EditorCommand::Copy,
            Self::Undo => EditorCommand::Undo,
            Self::Redo => EditorCommand::Redo,
            Self::ToggleComments => EditorCommand::ToggleComments,
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "editor::SelectAll" => Self::SelectAll,
            "editor::Copy" => Self::Copy,
            "editor::Undo" => Self::Undo,
            "editor::Redo" => Self::Redo,
            "editor::ToggleComments" => Self::ToggleComments,
            _ => return None,
        })
    }
}

fn dispatch_sequence(sequence: &SourceSequence, window: &mut Window, cx: &mut App) {
    let Some(focus) = window.focused(cx) else { return };
    if window.active_dialog(cx).is_some() || !window.context_stack().iter().any(|context| context.contains("SourceBuffer")) {
        return;
    }
    for step in &sequence.0 {
        if window.focused(cx).as_ref() != Some(&focus) || window.active_dialog(cx).is_some() {
            break;
        }
        if let Some(action) = crate::editor::keymap::editor_command_action(step.command()) {
            focus.dispatch_action(action.as_ref(), window, cx);
        }
    }
    cx.stop_propagation();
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
            root.on_action(cx.listener(|workspace, sequence: &SourceSequence, window, cx| {
                    if workspace.sources.read(cx).focused_editor_is_composing(window, cx) {
                        cx.propagate();
                    } else {
                        dispatch_sequence(sequence, window, cx);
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

    if name == "action::Sequence" {
        let steps = argument.and_then(Value::as_array).filter(|steps| !steps.is_empty())
            .ok_or(BindingReason::InvalidArgument("Sequence requires a nonempty array of actions"))?;
        let steps = steps.iter().map(|step| step.as_str().and_then(SourceSequenceStep::parse)
            .filter(|step| crate::editor::keymap::editor_command_action(step.command()).is_some())
            .ok_or(BindingReason::Unsupported("Every sequence step must be a supported synchronous source edit")))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(WorkbenchBinding { action: Box::new(SourceSequence(steps)),
            scope: BindingScope::Source, confirmation: false });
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

    let terminal: Option<Box<dyn Action>> = match name {
        "terminal::Copy" => Some(Box::new(boltz_terminal::Copy)),
        "terminal::Paste" => Some(Box::new(boltz_terminal::Paste)),
        "terminal::Clear" => Some(Box::new(boltz_terminal::Clear)),
        "terminal::SelectAll" => Some(Box::new(boltz_terminal::SelectAll)),
        "terminal::ScrollLineUp" => Some(Box::new(boltz_terminal::ScrollLineUp)),
        "terminal::ScrollLineDown" => Some(Box::new(boltz_terminal::ScrollLineDown)),
        "terminal::ScrollPageUp" => Some(Box::new(boltz_terminal::ScrollPageUp)),
        "terminal::ScrollPageDown" => Some(Box::new(boltz_terminal::ScrollPageDown)),
        "terminal::ScrollToTop" => Some(Box::new(boltz_terminal::ScrollToTop)),
        "terminal::ScrollToBottom" => Some(Box::new(boltz_terminal::ScrollToBottom)),
        "terminal::ScrollToPreviousCommand" => Some(Box::new(boltz_terminal::ScrollToPreviousCommand)),
        "terminal::ScrollToNextCommand" => Some(Box::new(boltz_terminal::ScrollToNextCommand)),
        "terminal::ToggleViMode" => Some(Box::new(boltz_terminal::ToggleViMode)),
        _ => None,
    };
    if let Some(action) = terminal {
        if argument.is_some() {
            return Err(BindingReason::InvalidArgument("The terminal action does not support these arguments"));
        }
        return Ok(WorkbenchBinding { action, scope: BindingScope::Terminal, confirmation: false });
    }

    let command = own_command(name).or_else(|| Some(match name {
        "workspace::NewFile" | "editor::NewSource" => NewSource,
        "workspace::OpenFiles" => OpenFiles,
        "workspace::Open" if cfg!(target_os = "windows") => OpenFolder,
        "editor::OpenSource" => OpenSource,
        "workspace::Save" | "editor::SaveSource" => SaveSource,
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
        "diagnostics::Deploy" => SourceLanguageServer(LanguageServerCommand::Diagnostics),
        "editor::GoToDefinition" => SourceLanguageServer(LanguageServerCommand::Definition),
        "editor::FindAllReferences" => SourceLanguageServer(LanguageServerCommand::References),
        "editor::Hover" => SourceLanguageServer(LanguageServerCommand::Hover),
        "editor::ShowCompletions" => SourceLanguageServer(LanguageServerCommand::Complete),
        "editor::Rename" => SourceLanguageServer(LanguageServerCommand::Rename),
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
        return binding.map(|binding| WorkbenchBinding { action: binding.into_action(), scope: BindingScope::Source,
            confirmation: false });
    }
    if name == "workspace::Open" {
        return Err(BindingReason::Unsupported("Revers has separate file and folder pickers"));
    }
    if name.starts_with("git::") || name.starts_with("git_panel::")
        || name.starts_with("debugger::") || name.starts_with("task::")
        || name.starts_with("terminal::") || name.starts_with("agent::") || name == "workspace::SendKeystrokes"
        || name.starts_with("terminal_panel::") || name == "project_search::ToggleFocus"
    {
        return Err(BindingReason::Unsupported("No equivalent guarded operation in this panel"));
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

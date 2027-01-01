use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Result, ensure};
use gpui_kit::*;

use crate::workspace::keymap_actions::{self, BindingReason, BindingScope, MenuCommand};

use super::catalog::{BindingCandidate, BindingIntent, BindingOrigin, SourceId};

type Predicate = KeyBindingContextPredicate;

#[cfg(test)]
mod coverage;
#[cfg(test)]
pub(crate) use coverage::CoverageMap;

// GPUI gives an unmarked library binding rank zero. Imported nulls may only affect managed bindings.
pub(crate) const FALLBACK_RANK: u32 = 5;

struct LiveBindings {
    generation: u64,
    start: usize,
    current: Vec<KeyBinding>,
    defaults: Vec<KeyBinding>,
    fallbacks: Vec<KeyBinding>,
    active: MapSource,
    layout_changed: bool,
}

impl Global for LiveBindings {}

pub(crate) struct PreparedBindings {
    generation: u64,
    bindings: Vec<KeyBinding>,
    outcomes: Vec<BindingOutcome>,
    source: MapSource,
}

#[derive(Clone)]
enum MapSource {
    Defaults,
    Profile { candidates: Rc<[BindingCandidate]>, include_revers_defaults: bool },
}

impl PreparedBindings {
    pub(crate) fn outcomes(&self) -> &[BindingOutcome] {
        &self.outcomes
    }

    pub(crate) fn keystrokes(&self, outcome: &BindingOutcome) -> Option<&[KeybindingKeystroke]> {
        outcome.binding_index.and_then(|index| self.bindings.get(index)).map(KeyBinding::keystrokes)
    }
}

pub(crate) struct BindingOutcome {
    pub origin: BindingOrigin,
    pub canonical: Option<&'static str>,
    pub alternate_target: Option<&'static str>,
    pub scope: Option<BindingScope>,
    pub outcome: BindingDisposition,
    binding_index: Option<usize>,
}

pub(crate) enum BindingDisposition {
    Bound { confirmation: bool },
    Null,
    Unbind,
    Unsupported(BindingReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ApplyState {
    Applied,
    WaitingForPendingInput,
}

pub(crate) fn init(protected: impl IntoIterator<Item = KeyBinding>, cx: &mut App) {
    if cx.try_global::<LiveBindings>().is_some() {
        return;
    }
    if cfg!(any(target_os = "windows", target_os = "linux")) {
        let terminal = Predicate::parse("Terminal").expect("boltz terminal context");
        let copy = KeyBinding::new("ctrl-c", boltz_terminal::Copy, Some("Terminal && selection"));
        let mut baseline = cx.key_bindings().borrow().bindings().cloned().collect::<Vec<_>>();
        if let Some(binding) = baseline.iter_mut().find(|binding| {
            binding.action().name() == "terminal::Copy" && binding.predicate().as_deref() == Some(&terminal)
                && binding.keystrokes() == copy.keystrokes()
        }) {
            *binding = copy;
            cx.clear_key_bindings();
            cx.bind_keys(baseline);
        }
    }
    cx.bind_keys(protected);
    let defaults = keymap_actions::default_bindings(false, cx);
    let fallbacks = keymap_actions::default_bindings(true, cx);
    let start = cx.key_bindings().borrow().bindings().count();
    cx.bind_keys(defaults.iter().cloned());
    cx.set_global(LiveBindings { generation: 0, start, current: defaults.clone(), defaults, fallbacks,
        active: MapSource::Defaults, layout_changed: false });
    cx.on_keyboard_layout_change(|cx| {
        let defaults = keymap_actions::default_bindings(false, cx);
        let fallbacks = keymap_actions::default_bindings(true, cx);
        let live = cx.global_mut::<LiveBindings>();
        live.defaults = defaults;
        live.fallbacks = fallbacks;
        live.generation += 1;
        live.layout_changed = true;
        if let Some(window) = cx.windows().into_iter().next() {
            let _ = window.update(cx, |_, window, cx| rebind_layout(window, cx));
        }
    }).detach();
}

pub(crate) fn prepare_default(cx: &App) -> Result<PreparedBindings> {
    let live = cx.try_global::<LiveBindings>().ok_or_else(|| anyhow::anyhow!("Revers keybindings are not initialized"))?;
    Ok(PreparedBindings { generation: live.generation, bindings: live.defaults.clone(), outcomes: Vec::new(),
        source: MapSource::Defaults })
}

pub(crate) fn prepare(candidates: &[BindingCandidate], include_revers_defaults: bool, cx: &App)
    -> Result<PreparedBindings>
{
    let live = cx.try_global::<LiveBindings>().ok_or_else(|| anyhow::anyhow!("Revers keybindings are not initialized"))?;
    let mut bindings = hex_bindings();
    if include_revers_defaults {
        bindings.extend(live.fallbacks.iter().cloned());
    }
    let mut outcomes = Vec::with_capacity(candidates.len());
    let mut contexts = HashMap::new();
    for candidate in candidates {
        let context = contexts.entry(candidate.context.as_deref())
            .or_insert_with(|| translate_context(candidate.context.as_ref(), candidate.predicate.as_deref()));
        let result = context.as_ref().map_err(Clone::clone)
            .and_then(|context| prepare_candidate(candidate, context.clone(), cx));
        let canonical = result.as_ref().ok().and_then(|(_, canonical, _, _)| *canonical);
        let scope = result.as_ref().ok().and_then(|(_, _, _, scope)| *scope);
        if include_revers_defaults && !matches!(&candidate.intent, BindingIntent::Unbind(_)) {
            if let Ok(context) = context {
                // A recognized source row reserves its effective key, even when its command is unavailable.
                // This guard only masks a Revers fallback, leaving all imported and library actions intact.
                let context = match &result {
                    Ok((binding, _, _, _)) => binding.predicate(),
                    Err(_) => Some(Rc::new(protect_workbench(context.clone()))),
                };
                if let Ok(guard) = load(candidate, Box::new(NoAction), context.clone(), FALLBACK_RANK, cx) {
                    for fallback in live.fallbacks.iter().filter(|fallback| {
                        Some(fallback.action().name()) != canonical
                            && guard.keystrokes().len() == fallback.keystrokes().len()
                            && (guard.match_keystrokes(fallback.keystrokes()) == Some(false)
                                || fallback.match_keystrokes(guard.keystrokes()) == Some(false))
                    }) {
                        if let (Some(fallback), Some(context)) = (fallback.predicate(), &context) {
                            let predicate = Predicate::And(
                                Box::new(fallback.as_ref().clone()), Box::new(any_scope(context.as_ref().clone())),
                            );
                            bindings.push(load(candidate, Box::new(NoAction), Some(Rc::new(predicate)), FALLBACK_RANK, cx)
                                .expect("already parsed keystroke"));
                        }
                    }
                }
            }
        }
        let binding_index = result.is_ok().then_some(bindings.len());
        let mut alternate_target = None;
        let outcome = match result {
            Ok((binding, _, outcome, _)) => {
                if let BindingIntent::Unbind(action) = &candidate.intent
                    && let Some(targets) = keymap_actions::task_unbind_targets(&action.name)
                    && let Some(target) = targets.into_iter().find(|&target| Some(target) != canonical)
                {
                    let rank = candidate.source_rank.unwrap_or(0).saturating_add(1);
                    let extra = load(candidate, Box::new(Unbind(target.into())), binding.predicate(), rank, cx)
                        .expect("already parsed task unbind keystroke");
                    alternate_target = Some(target);
                    bindings.push(binding);
                    bindings.push(extra);
                } else {
                    bindings.push(binding);
                }
                outcome
            }
            Err(reason) => BindingDisposition::Unsupported(reason),
        };
        outcomes.push(BindingOutcome { origin: candidate.origin.clone(), canonical, alternate_target, scope, outcome, binding_index });
    }
    Ok(PreparedBindings { generation: live.generation, bindings, outcomes,
        source: MapSource::Profile { candidates: candidates.into(), include_revers_defaults } })
}

pub(crate) fn rebind_layout(window: &mut Window, cx: &mut App) {
    let Some(live) = cx.try_global::<LiveBindings>().filter(|live| live.layout_changed) else { return };
    let prepared = match &live.active {
        MapSource::Defaults => prepare_default(cx),
        MapSource::Profile { candidates, include_revers_defaults } => prepare(candidates, *include_revers_defaults, cx),
    };
    if let Ok(mut prepared) = prepared {
        let _ = apply(&mut prepared, window, cx, || Ok(()));
    }
}
fn prepare_candidate(candidate: &BindingCandidate, context: Predicate, cx: &App)
    -> Result<(KeyBinding, Option<&'static str>, BindingDisposition, Option<BindingScope>), BindingReason>
{
    let rank = candidate.source_rank.unwrap_or(0).saturating_add(1);
    let explicitly_modal = requires_editor_mode(&context);
    let picker_query = matches!(candidate.predicate.as_deref(),
        Some(Predicate::Descendant(parent, child))
            if matches!(parent.as_ref(), Predicate::Identifier(name) if name.as_ref() == "Picker")
                && matches!(child.as_ref(), Predicate::Identifier(name) if name.as_ref() == "Editor"));
    let (action, context, canonical, outcome, scope): (Box<dyn Action>, _, _, _, _) = match &candidate.intent {
        BindingIntent::Null => {
            // A null keeps its original scope and can also cancel imported actions at the deeper Kit editor node.
            let scope = if picker_query { BindingScope::PickerQuery } else { override_scope(&context) };
            let context = if scope == BindingScope::Workbench {
                let context = protect_workbench(context);
                let editor = at_kit_source_editor(context.clone(), "SourceBuffer || SourceComparison");
                Predicate::Or(Box::new(context), Box::new(editor))
            } else {
                qualify_context(context, scope)
            };
            (Box::new(NoAction), context, None, BindingDisposition::Null, scope)
        }
        BindingIntent::Bind(spec) | BindingIntent::Unbind(spec) => {
            let argument = spec.argument.as_ref();
            let scoped_binding = if requires_context(&context, "FileFinder") {
                keymap_actions::workbench::resolve_file_finder_cycle(&spec.name, argument)
            } else if picker_query {
                keymap_actions::resolve_picker_query_edit(&spec.name, argument)
            } else {
                None
            };
            let binding = scoped_binding.unwrap_or_else(|| keymap_actions::resolve(&spec.name, argument))
                .map_err(|reason| {
                    if matches!(reason, BindingReason::UnknownAction) && matches!(spec.origin.source, SourceId::Asset(_))
                        && let Some(message) = keymap_actions::asset_unavailable_reason(&spec.name)
                    {
                        return BindingReason::Unsupported(message);
                    }
                    reason
                })?;
            if spec.name == "project_search::ToggleFocus" && !requires_context(&context, "ProjectSearchBar")
                && !requires_context(&context, "ProjectSearchResults")
            {
                return Err(BindingReason::Unsupported("Revers can switch focus only within an open project search"));
            }
            if matches!(spec.name.as_str(), "search::ToggleReplace" | "search::ToggleRegex")
                && (requires_context(&context, "ProjectSearchBar") || requires_context(&context, "ProjectSearchResults"))
            {
                return Err(BindingReason::Unsupported("Project search has no replace or regular expression control"));
            }
            if matches!(&candidate.intent, BindingIntent::Unbind(_)) && binding.scope == BindingScope::Terminal
                && !requires_context(&context, "Terminal")
            {
                return Err(BindingReason::ProtectedContext("Terminal unbinds require an explicit Terminal context"));
            }
            if requires_context(&context, "Terminal")
                && !matches!(binding.scope, BindingScope::BashPanel | BindingScope::Terminal | BindingScope::WorkbenchOrTerminal)
                || requires_context(&context, "AgentPanel") && binding.scope == BindingScope::Source
            {
                return Err(BindingReason::ProtectedContext("The focused panel owns this shortcut"));
            }
            let context = if picker_query && matches!(binding.scope, BindingScope::Menu(
                MenuCommand::Cancel | MenuCommand::SelectNext | MenuCommand::SelectPrevious
                | MenuCommand::SelectFirst | MenuCommand::SelectLast
            )) {
                file_finder_query()
            } else if binding.action.name() == "action::Sequence"
                || binding.action.as_any().downcast_ref::<crate::editor::keymap::EditorBinding>()
                    .is_some_and(|binding| !binding.is_modal() && binding.is_native_edit())
                    && !explicitly_modal
            {
                Predicate::And(Box::new(context), Box::new(Predicate::Not(Box::new(
                    Predicate::Identifier("SourceCommandMode".into()),
                ))))
            } else {
                context
            };
            let context = qualify_context(context, binding.scope);
            let canonical = Some(binding.action.name());
            if matches!(&candidate.intent, BindingIntent::Unbind(_)) {
                // Zed validates the whole action and then targets its canonical name.
                // GPUI evaluates targeted unbinds and binds in the same focus traversal.
                (Box::new(Unbind(binding.action.name().into())), context, canonical, BindingDisposition::Unbind, binding.scope)
            } else {
                (binding.action, context, canonical, BindingDisposition::Bound { confirmation: binding.confirmation }, binding.scope)
            }
        }
    };
    let mut binding = load(candidate, action, Some(Rc::new(context.clone())), rank, cx)?;
    if let Some(first) = binding.keystrokes().first().map(AsKeystroke::as_keystroke) {
        let modifiers = &first.modifiers;
        if matches!(scope, BindingScope::Agent | BindingScope::AgentCompose)
            && !modifiers.control && !modifiers.platform && !modifiers.alt && !modifiers.function
        {
            return Err(BindingReason::ProtectedContext("Agent commands require a modified shortcut"));
        }
        if (first.key.chars().count() == 1 || first.key == "space") && !modifiers.control && !modifiers.platform
            && !modifiers.alt && !modifiers.function
        {
            let modal = explicitly_modal
                && (matches!(scope, BindingScope::Source | BindingScope::SourceBuffer) || canonical.is_none());
            let command_surface = matches!(scope, BindingScope::Menu(_) | BindingScope::ProjectFiles | BindingScope::Git
                | BindingScope::Picker | BindingScope::Analysis | BindingScope::Hex);
            if !modal && !command_surface {
                return Err(BindingReason::ProtectedContext("Text keys are reserved for the focused input"));
            }
            let guard = if modal {
                let context = Predicate::parse("SourceBuffer && (VimControl || helix_mode)").expect("modal source context");
                any_scope(context)
            } else {
                Predicate::parse("!Input && !Terminal && !AgentCompose && !PopupMenu").expect("command surface text protection")
            };
            let context = Predicate::And(Box::new(context), Box::new(guard));
            binding = load(candidate, binding.action().boxed_clone(), Some(Rc::new(context)), rank, cx)?;
        }
    }
    Ok((binding, canonical, outcome, canonical.map(|_| scope)))
}

pub(crate) fn hex_bindings() -> Vec<KeyBinding> {
    revers_views::keymap::hex_default_bindings().into_iter()
        .map(|binding| binding.with_meta(KeyBindingMetaIndex(FALLBACK_RANK))).collect()
}

fn load(candidate: &BindingCandidate, action: Box<dyn Action>, context: Option<Rc<Predicate>>, rank: u32,
    cx: &App) -> Result<KeyBinding, BindingReason>
{
    if candidate.keys.trim().is_empty() {
        return Err(BindingReason::InvalidKeystroke(candidate.keys.clone()));
    }
    KeyBinding::load(&candidate.keys, action, context, candidate.use_key_equivalents, None, cx)
        .map(|binding| binding.with_meta(KeyBindingMetaIndex(rank)))
        .map_err(|_| BindingReason::InvalidKeystroke(candidate.keys.clone()))
}

fn any_scope(scope: Predicate) -> Predicate {
    // Double negation tests presence anywhere in GPUI's context stack without moving the matching depth.
    Predicate::Not(Box::new(Predicate::Not(Box::new(scope))))
}

fn at_kit_source_editor(context: Predicate, owner: &str) -> Predicate {
    let owner = Predicate::parse(owner).expect("source contexts");
    let owner = Predicate::And(Box::new(owner), Box::new(any_scope(context)));
    let kit_editor = Predicate::parse("Input && mode == editor").expect("Kit editor context");
    Predicate::Descendant(Box::new(owner), Box::new(kit_editor))
}

fn file_finder_query() -> Predicate {
    Predicate::parse("FileFinder > (PickerQuery > Input)").expect("file-picker query context")
}

fn requires_context(context: &Predicate, identity: &str) -> bool {
    match context {
        Predicate::Identifier(name) => name.as_ref() == identity,
        Predicate::And(left, right) | Predicate::Descendant(left, right) => {
            requires_context(left, identity) || requires_context(right, identity)
        }
        Predicate::Or(left, right) => requires_context(left, identity) && requires_context(right, identity),
        _ => false,
    }
}

fn requires_editor_mode(context: &Predicate) -> bool {
    match context {
        Predicate::Identifier(name) => matches!(name.as_ref(), "VimControl" | "helix_mode" | "VimCount"),
        Predicate::Equal(key, _) => matches!(key.as_ref(), "vim_mode" | "helix_mode" | "vim_operator"),
        Predicate::And(left, right) | Predicate::Descendant(left, right) => {
            requires_editor_mode(left) || requires_editor_mode(right)
        }
        Predicate::Or(left, right) => requires_editor_mode(left) && requires_editor_mode(right),
        _ => false,
    }
}

fn override_scope(context: &Predicate) -> BindingScope {
    let scopes = [
        ("SearchPanel", BindingScope::SourceSearch),
        ("ProjectSearchBar", BindingScope::ProjectSearch),
        ("ProjectSearchResults", BindingScope::ProjectSearch),
        ("CommandPalette", BindingScope::Picker),
        ("FileFinder", BindingScope::Picker),
        ("LspResults", BindingScope::Picker),
        ("ProjectTaskPicker", BindingScope::Picker),
        ("KeymapPicker", BindingScope::Picker),
        ("RecentSourceTabs", BindingScope::Picker),
        ("KeymapSettings", BindingScope::KeymapSettings),
        ("SettingsPage", BindingScope::Settings),
        ("ExtensionsPage", BindingScope::Settings),
        ("AgentCompose", BindingScope::AgentCompose),
        ("HexFindInput", BindingScope::HexFindField),
        ("HexOffsetInput", BindingScope::HexOffset),
        ("HexEditInput", BindingScope::HexEdit),
        ("Hex", BindingScope::Hex),
    ];
    scopes.into_iter().find(|(owner, _)| requires_context(context, owner))
        .map_or(BindingScope::Workbench, |(_, scope)| scope)
}

fn qualify_context(context: Predicate, owner: BindingScope) -> Predicate {
    let context = if !matches!(owner, BindingScope::BashPanel | BindingScope::Terminal | BindingScope::WorkbenchOrTerminal) {
        Predicate::And(Box::new(context), Box::new(Predicate::Not(Box::new(Predicate::Identifier("Terminal".into())))))
    } else {
        context
    };
    let (domain, protected) = match owner {
        BindingScope::Workbench | BindingScope::WorkbenchOrTerminal => return protect_workbench(context),
        // Kit's own bindings match its focus node. Match the same depth so GPUI's normal registration
        // ordering can choose the imported action while the source predicates still read their original nodes.
        BindingScope::Source => {
            return at_kit_source_editor(protect_workbench(context), "SourceBuffer || SourceComparison");
        }
        BindingScope::SourceBuffer => {
            return at_kit_source_editor(protect_workbench(context), "SourceBuffer");
        }
        BindingScope::Git => ("GitPanel", true),
        BindingScope::BashPanel => ("BashPanel", true),
        BindingScope::Terminal => ("Terminal", true),
        BindingScope::SourceSearch => ("SearchPanel", false),
        BindingScope::ProjectFiles => ("ProjectFiles", true),
        BindingScope::ProjectSearch => ("ProjectSearchBar || ProjectSearchResults", false),
        BindingScope::Picker => ("KeymapPicker || RecentSourceTabs || CommandPalette || FileFinder || LspResults || ProjectTaskPicker", false),
        BindingScope::PickerQuery => return file_finder_query(),
        BindingScope::FileFinder => return Predicate::And(Box::new(file_finder_query()), Box::new(any_scope(context))),
        BindingScope::Settings => ("SettingsPage || ExtensionsPage", false),
        BindingScope::KeymapSettings => ("KeymapSettings", false),
        BindingScope::Debug => ("DebugPanel", true),
        BindingScope::Run => ("Run", true),
        BindingScope::Agent => ("AgentPanel", false),
        BindingScope::AgentCompose => ("AgentCompose", false),
        BindingScope::AgentThreads => ("AgentThreads", false),
        BindingScope::Analysis => ("AnalysisPanel || NavigatePanel || ChangesPanel", true),
        BindingScope::AnalysisOrHexGrid => {
            let owner = Predicate::parse("(AnalysisPanel || NavigatePanel || Hex) && !Input && !PopupMenu")
                .expect("analysis command context");
            return Predicate::And(Box::new(owner), Box::new(any_scope(context)));
        }
        BindingScope::AnalysisAddress => ("AnalysisAddress", false),
        BindingScope::AnalysisFilter => ("AnalysisFilter", false),
        BindingScope::Changes => {
            let owner = Predicate::parse("(ChangesPanel || Hex) && !Input && !PopupMenu").expect("change command context");
            return Predicate::And(Box::new(owner), Box::new(any_scope(context)));
        }
        BindingScope::Hex => ("Hex", false),
        BindingScope::HexCommand => ("Hex || HexFindInput || HexOffsetInput || HexEditInput", false),
        BindingScope::HexSearch => ("Hex || HexFindInput", false),
        BindingScope::HexFindField => ("HexFindInput", false),
        BindingScope::HexOffset => ("HexOffsetInput", false),
        BindingScope::HexEdit => ("HexEditInput", false),
        BindingScope::Menu(command) => (command.context(), false),
        BindingScope::Search(command) => (command.context(), false),
    };
    let scope = Predicate::parse(domain).expect("owner context");
    if protected {
        Predicate::And(Box::new(protect_workbench(context)), Box::new(any_scope(scope)))
    } else {
        let leaf = Predicate::parse(if matches!(owner, BindingScope::Menu(_) | BindingScope::Picker) {
            "Input || List"
        } else {
            "Input"
        }).expect("Kit focus contexts");
        let descendant = Predicate::Descendant(Box::new(scope.clone()), Box::new(leaf));
        let owner = Predicate::Or(Box::new(scope), Box::new(descendant));
        Predicate::And(Box::new(owner), Box::new(any_scope(context)))
    }
}

fn translate_context(source: Option<&Arc<str>>, predicate: Option<&Predicate>) -> Result<Predicate, BindingReason> {
    match source {
        None => Ok(Predicate::parse(concat!(
            "Workbench || SourcePane || SourceEditor || SourceBuffer || SourceComparison || ProjectFiles || GitPanel || ",
            "DebugPanel || WelcomePage || BashPanel || Terminal || Run || SearchPanel || ProjectSearchBar || ProjectSearchResults || ",
            "RecentSourceTabs || KeymapPicker || CommandPalette || FileFinder || LspResults || ProjectTaskPicker || ",
            "SettingsPage || ExtensionsPage || KeymapSettings || AgentPanel || ",
            "AgentCompose || AgentThreads || AnalysisPanel || NavigatePanel || ChangesPanel || ",
            "AnalysisAddress || AnalysisFilter || Hex || HexFindInput || HexOffsetInput || HexEditInput",
        )).expect("Revers contexts")),
        Some(source) => {
            let mut context = predicate.cloned().ok_or_else(|| BindingReason::UnrepresentableContext(source.clone()))?;
            let project_query = requires_context(&context, "ProjectSearchBar");
            let availability = translate_predicate(&mut context, project_query)
                .map_err(|_| BindingReason::UnrepresentableContext(source.clone()))?;
            if availability == ContextAvailability::Never {
                return Err(BindingReason::UnreachableContext(source.clone()));
            }
            Ok(context)
        }
    }
}

fn protect_workbench(context: Predicate) -> Predicate {
    let protected = Predicate::parse("AgentCompose || Hex || PopupMenu || (WorkbenchPages && !WelcomePage) || SearchPanel || (Input && mode != editor)")
        .expect("protected contexts");
    Predicate::And(Box::new(context), Box::new(Predicate::Not(Box::new(protected))))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContextAvailability { Always, Dynamic, Never }

fn translate_predicate(predicate: &mut Predicate, project_query: bool) -> Result<ContextAvailability, ()> {
    use ContextAvailability::{Always, Dynamic, Never};

    Ok(match predicate {
        Predicate::Identifier(name) if name.as_ref() == "Editor" => {
            *predicate = Predicate::parse("SourceBuffer || SourceComparison || Input || AgentCompose").expect("editor contexts");
            Dynamic
        }
        Predicate::Identifier(name) if unavailable_zed_context(name.as_ref())
            || (project_query && name.as_ref() == "in_replace") =>
        {
            *predicate = Predicate::parse("os == windows && os == linux").expect("unavailable context");
            Never
        }
        Predicate::Identifier(name) => {
            *name = match name.as_ref() {
                "Workspace" => "Workbench",
                "SettingsWindow" => "SettingsPage",
                "Welcome" => "WelcomePage",
                "Pane" => "SourcePane",
                "Terminal" => "Terminal",
                "AcpThread" => "AgentPanel",
                "AgentPanel" => "AgentPanel",
                "ProjectSearchBar" => "ProjectSearchBar",
                "ProjectSearchView" => "ProjectSearchResults",
                "BufferSearchBar" => "SearchPanel",
                "FileFinder" => "FileFinder",
                "Picker" => "KeymapPicker",
                "TasksModal" => "ProjectTaskPicker",
                "TabSwitcher" => "RecentSourceTabs",
                "CommandPalette" => "CommandPalette",
                "KeymapEditor" => "KeymapSettings",
                "menu" => "menu",
                "showing_completions" => "showing_completions",
                "showing_signature_help" => "showing_signature_help",
                "ProjectPanel" => "ProjectFiles",
                "GitPanel" => "GitPanel",
                "ChangesList" => "ChangesList",
                "Debugger" => "DebugPanel",
                "VimControl" => "VimControl",
                "helix_mode" => "helix_mode",
                "VimCount" => "VimCount",
                "selection_mode" => "selection_mode",
                "debugger_running" => "debugger_running",
                "debugger_stopped" => "debugger_stopped",
                "debugger_session" => "debugger_session",
                "Workbench" | "SourcePane" | "SourceEditor" | "SourceBuffer" | "SourceComparison" | "ProjectFiles"
                | "WorkbenchPages" | "WelcomePage" | "SettingsPage" | "ExtensionsPage" | "KeymapSettings"
                | "ProjectSearchResults" | "KeymapPicker" | "RecentSourceTabs" | "SearchPanel"
                | "DebugPanel" | "Run" | "AgentCompose" | "AnalysisPanel" | "NavigatePanel" | "ChangesPanel"
                | "Hex" | "Input" | "PopupMenu" | "LspResults" | "ProjectTaskPicker" | "List"
                | "BashPanel" | "AgentThreads" | "selection" | "use_modifier_to_send" => return Ok(Dynamic),
                "not_editing" => return Ok(Dynamic),
                "AnalysisAddress" | "AnalysisFilter" | "HexFindInput" | "HexOffsetInput" | "HexEditInput"
                | "HexFieldOpen" => return Ok(Dynamic),
                _ => return Err(()),
            }.into();
            Dynamic
        }
        Predicate::Equal(key, _) | Predicate::NotEqual(key, _) => {
            if !matches!(key.as_ref(), "os" | "mode" | "workbench_mode" | "vim_mode" | "vim_operator" | "helix_mode") {
                return Err(());
            }
            Dynamic
        }
        Predicate::And(left, right) => match (translate_predicate(left, project_query)?, translate_predicate(right, project_query)?) {
            (Never, _) | (_, Never) => Never,
            (Always, Always) => Always,
            _ => Dynamic,
        },
        Predicate::Or(left, right) => match (translate_predicate(left, project_query)?, translate_predicate(right, project_query)?) {
            (Always, _) | (_, Always) => Always,
            (Never, Never) => Never,
            _ => Dynamic,
        },
        Predicate::Descendant(left, right) => match (translate_predicate(left, project_query)?, translate_predicate(right, project_query)?) {
            (Never, _) | (_, Never) => Never,
            _ => Dynamic,
        },
        Predicate::Not(inner) => match translate_predicate(inner, project_query)? {
            Always => Never,
            Dynamic => Dynamic,
            Never => Always,
        }
    })
}

fn unavailable_zed_context(name: &str) -> bool {
    matches!(name, "HistoryList" | "GitBranchSelector" | "GitRepositorySelector" | "GitPicker" | "GitGraph"
        | "GitGraphSearchBar" | "StashList" | "StashDiff" | "WorktreePicker" | "CollabPanel" | "ChannelModal"
        | "ThreadsArchiveView" | "NotebookEditor" | "MarkdownPreview" | "TableView" | "SkillCreator" | "ZedPredictModal"
        | "OutlinePanel" | "InlineAssistant" | "CommitEditor" | "GitCommit" | "multibuffer"
        | "ConfigureContextServerModal" | "OnboardingAiConfigurationModal" | "EditPredictionContext"
        | "edit_prediction" | "DebuggerHover" | "DebuggerHoverMenu" | "DebugConsole" | "ToolchainSelector")
}

pub(crate) fn apply(prepared: &mut PreparedBindings, window: &mut Window, cx: &mut App,
    persist: impl FnOnce() -> Result<()>) -> Result<ApplyState>
{
    if window.has_pending_keystrokes() {
        return Ok(ApplyState::WaitingForPendingInput);
    }
    let current_window = window.window_handle().window_id();
    for handle in cx.windows() {
        if handle.window_id() != current_window
            && handle.update(cx, |_, window, _| window.has_pending_keystrokes())?
        {
            return Ok(ApplyState::WaitingForPendingInput);
        }
    }

    let live = cx.try_global::<LiveBindings>().ok_or_else(|| anyhow::anyhow!("Revers keybindings are not initialized"))?;
    ensure!(live.generation == prepared.generation, "Review this profile again after the keymap changed");
    let start = live.start;
    let end = start + live.current.len();
    let map = cx.key_bindings();
    let mut replacement: Vec<_> = map.borrow().bindings().cloned().collect();
    let installed = replacement.get(start..end).ok_or_else(|| anyhow::anyhow!("Revers keybindings changed"))?;
    ensure!(installed.iter().zip(&live.current).all(|(left, right)| {
        left.keystrokes() == right.keystrokes() && left.predicate() == right.predicate() && left.meta() == right.meta()
            && left.action().partial_eq(right.action())
    }), "Revers keybindings changed");
    replacement.splice(start..end, prepared.bindings.iter().cloned());
    let current = prepared.bindings.clone();

    persist()?;
    cx.clear_key_bindings();
    cx.bind_keys(replacement);
    let live = cx.global_mut::<LiveBindings>();
    live.generation += 1;
    live.current = current;
    live.active = prepared.source.clone();
    live.layout_changed = false;
    Ok(ApplyState::Applied)
}

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Result, ensure};
use gpui_kit::*;

use crate::workspace::keymap_actions::{self, BindingReason, BindingScope};

use super::catalog::{BindingCandidate, BindingIntent, BindingOrigin};

type Predicate = KeyBindingContextPredicate;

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
}

pub(crate) struct BindingOutcome {
    pub origin: BindingOrigin,
    pub canonical: Option<&'static str>,
    pub outcome: BindingDisposition,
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
    let mut bindings = if include_revers_defaults { live.fallbacks.clone() } else { Vec::new() };
    let mut outcomes = Vec::with_capacity(candidates.len());
    let mut contexts = HashMap::new();
    let mut bound_ranks = HashMap::new();
    let mut unbinds = Vec::new();
    for candidate in candidates {
        let context = contexts.entry(candidate.context.as_deref())
            .or_insert_with(|| translate_context(candidate.context.as_ref(), candidate.predicate.as_deref()));
        let result = context.as_ref().map_err(Clone::clone)
            .and_then(|context| prepare_candidate(candidate, context.clone(), cx));
        let canonical = result.as_ref().ok().and_then(|(_, canonical, _)| *canonical);
        if include_revers_defaults && !matches!(&candidate.intent, BindingIntent::Unbind(_)) {
            if let Ok(context) = context {
                // A recognized source row reserves its effective key, even when its command is unavailable.
                // This guard only masks a Revers fallback, leaving all imported and library actions intact.
                let context = match &result {
                    Ok((binding, _, _)) => binding.predicate(),
                    Err(_) => Some(Rc::new(context.clone())),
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
        let outcome = match result {
            Ok((binding, _, outcome)) => {
                if let Some(canonical) = canonical {
                    let rank = binding.meta().expect("imported binding has source rank").0;
                    let keys: Vec<_> = binding.keystrokes().iter().map(|key| key.as_keystroke().clone()).collect();
                    match outcome {
                        BindingDisposition::Bound { .. } => {
                            let strongest = bound_ranks.entry((keys, canonical)).or_insert(rank);
                            *strongest = (*strongest).min(rank);
                        }
                        BindingDisposition::Unbind => unbinds.push((keys, canonical, rank, bindings.len(), outcomes.len())),
                        _ => {}
                    }
                }
                bindings.push(binding);
                outcome
            }
            Err(reason) => BindingDisposition::Unsupported(reason),
        };
        outcomes.push(BindingOutcome { origin: candidate.origin.clone(), canonical, outcome });
    }
    let mut rejected = HashSet::new();
    for (keys, action, rank, binding, outcome) in unbinds {
        // GPUI's targeted unbind uses contextual depth and name, and has no independent source-rank check.
        if bound_ranks.get(&(keys, action)).is_some_and(|strongest| *strongest < rank) {
            rejected.insert(binding);
            outcomes[outcome].outcome = BindingDisposition::Unsupported(BindingReason::ProtectedContext(
                "This unbind could remove a higher-priority shortcut for the same action",
            ));
        }
    }
    let bindings = bindings.into_iter().enumerate()
        .filter_map(|(index, binding)| (!rejected.contains(&index)).then_some(binding)).collect();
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
    -> Result<(KeyBinding, Option<&'static str>, BindingDisposition), BindingReason>
{
    let rank = candidate.source_rank.unwrap_or(0).saturating_add(1);
    let (action, context, canonical, outcome, scope): (Box<dyn Action>, _, _, _, _) = match &candidate.intent {
        BindingIntent::Null => {
            // A null keeps its original scope and can also cancel imported actions at the deeper Kit editor node.
            let editor_context = at_kit_source_editor(context.clone());
            (Box::new(NoAction), Predicate::Or(Box::new(context), Box::new(editor_context)), None,
                BindingDisposition::Null, BindingScope::Workbench)
        }
        BindingIntent::Bind(spec) | BindingIntent::Unbind(spec) => {
            let binding = keymap_actions::resolve(&spec.name, spec.argument.as_ref())?;
            if requires_context(&context, "Terminal") && !matches!(binding.scope, BindingScope::Terminal | BindingScope::WorkbenchOrTerminal)
                || requires_context(&context, "AgentPanel") && binding.scope == BindingScope::Source
            {
                return Err(BindingReason::ProtectedContext("The focused panel owns this shortcut"));
            }
            let context = if binding.action.as_any().downcast_ref::<crate::editor::keymap::EditorBinding>()
                .is_some_and(|binding| !binding.is_modal() && binding.is_native_edit())
                && !requires_editor_mode(&context)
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
                if binding.scope == BindingScope::Terminal {
                    return Err(BindingReason::ProtectedContext("The terminal's built-in shortcuts stay available"));
                }
                if spec.argument.is_some() {
                    return Err(BindingReason::InvalidArgument("This unbind would also affect other arguments"));
                }
                (Box::new(Unbind(binding.action.name().into())), context, canonical, BindingDisposition::Unbind, binding.scope)
            } else {
                (binding.action, context, canonical, BindingDisposition::Bound { confirmation: binding.confirmation }, binding.scope)
            }
        }
    };
    let mut binding = load(candidate, action, Some(Rc::new(context.clone())), rank, cx)?;
    if let Some(first) = binding.keystrokes().first().map(AsKeystroke::as_keystroke) {
        let modifiers = &first.modifiers;
        if (first.key.chars().count() == 1 || first.key == "space") && !modifiers.control && !modifiers.platform
            && !modifiers.alt && !modifiers.function
        {
            let modal = (scope == BindingScope::Source || canonical.is_none()) && candidate.context.as_deref()
                .is_some_and(|context| {
                    context.contains("vim_mode") || context.contains("helix_mode")
                        || context.contains("VimControl")
            });
            if !modal {
                return Err(BindingReason::ProtectedContext("Text keys are reserved for the focused input"));
            }
            let modal_context = Predicate::parse("SourceBuffer && (VimControl || helix_mode)")
                .expect("modal source context");
            let context = Predicate::And(Box::new(context), Box::new(any_scope(modal_context)));
            binding = load(candidate, binding.action().boxed_clone(), Some(Rc::new(context)), rank, cx)?;
        }
    }
    Ok((binding, canonical, outcome))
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

fn at_kit_source_editor(context: Predicate) -> Predicate {
    let owner = Predicate::parse("SourceBuffer || SourceComparison").expect("source contexts");
    let owner = Predicate::And(Box::new(owner), Box::new(any_scope(context)));
    let kit_editor = Predicate::parse("Input && mode == editor").expect("Kit editor context");
    Predicate::Descendant(Box::new(owner), Box::new(kit_editor))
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

fn qualify_context(context: Predicate, owner: BindingScope) -> Predicate {
    let context = if !matches!(owner, BindingScope::Terminal | BindingScope::WorkbenchOrTerminal) {
        Predicate::And(Box::new(context), Box::new(Predicate::Not(Box::new(Predicate::Identifier("Terminal".into())))))
    } else {
        context
    };
    let domain = match owner {
        BindingScope::Workbench | BindingScope::WorkbenchOrTerminal => return context,
        // Kit's own bindings match its focus node. Match the same depth so GPUI's normal registration
        // ordering can choose the imported action while the source predicates still read their original nodes.
        BindingScope::Source => return at_kit_source_editor(context),
        BindingScope::Git => "GitPanel",
        BindingScope::Terminal => "Terminal",
    };
    let scope = Predicate::parse(domain).expect("owner context");
    Predicate::And(Box::new(context), Box::new(any_scope(scope)))
}

fn translate_context(source: Option<&Arc<str>>, predicate: Option<&Predicate>) -> Result<Predicate, BindingReason> {
    let active = Predicate::parse(
        "Workbench || SourcePane || SourceEditor || SourceBuffer || SourceComparison || ProjectFiles || GitPanel || DebugPanel || WelcomePage || Terminal",
    ).expect("Revers contexts");
    let context = match source {
        None => active,
        Some(source) => {
            let mut context = predicate.cloned().ok_or_else(|| BindingReason::UnrepresentableContext(source.clone()))?;
            translate_predicate(&mut context)
                .map_err(|_| BindingReason::UnrepresentableContext(source.clone()))?;
            context
        }
    };
    let protected = Predicate::parse("AgentCompose || Hex || (WorkbenchPages && !WelcomePage) || SearchPanel || (Input && mode != editor)")
        .expect("protected contexts");
    Ok(Predicate::And(Box::new(context), Box::new(Predicate::Not(Box::new(protected)))))
}

fn translate_predicate(predicate: &mut Predicate) -> Result<(), ()> {
    match predicate {
        Predicate::Identifier(name) => {
            *name = match name.as_ref() {
                "Workspace" => "Workbench",
                "SettingsWindow" => "SettingsPage",
                "Welcome" => "WelcomePage",
                "Pane" => "SourcePane",
                "Editor" => "SourceBuffer",
                "Terminal" => "Terminal",
                "AcpThread" => "AgentPanel",
                "AgentPanel" => "AgentPanel",
                "ProjectSearchBar" => "ProjectSearchBar",
                "BufferSearchBar" => "SearchPanel",
                "menu" => "menu",
                "showing_completions" => "showing_completions",
                "showing_signature_help" => "showing_signature_help",
                "ProjectPanel" => "ProjectFiles",
                "GitPanel" => "GitPanel",
                "Debugger" => "DebugPanel",
                "VimControl" => "VimControl",
                "helix_mode" => "helix_mode",
                "VimCount" => "VimCount",
                "selection_mode" => "selection_mode",
                "debugger_running" => "debugger_running",
                "debugger_stopped" => "debugger_stopped",
                "debugger_session" => "debugger_session",
                _ => return Err(()),
            }.into();
        }
        Predicate::Equal(key, _) | Predicate::NotEqual(key, _) => {
            if !matches!(key.as_ref(), "os" | "mode" | "vim_mode" | "vim_operator" | "helix_mode") {
                return Err(());
            }
        }
        Predicate::And(left, right) | Predicate::Or(left, right) | Predicate::Descendant(left, right) => {
            translate_predicate(left)?;
            translate_predicate(right)?;
        }
        Predicate::Not(inner) => translate_predicate(inner)?,
    }
    Ok(())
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

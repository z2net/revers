use std::collections::BTreeMap;

use gpui_kit::component::input::EditorState;
use gpui_kit::{App, Global, KeyContext, OperatingSystem};

use crate::keymaps::catalog::{ProfileChoice, ZedBase};
use super::block::Block;
use super::macros::{Macros, Recording};
use super::modal_actions::{Find, Operator, Target};
use super::motion::{DisplayMotion, Motion};
use super::objects::TextObject;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum EditorModeProfile {
    #[default]
    Default,
    Vim,
    Helix,
    Emacs,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ClipboardPolicy {
    #[default]
    Always,
    Never,
    OnYank,
}

#[derive(Clone, Copy, Default)]
pub(in crate::editor) struct ActiveEditorProfile {
    pub(in crate::editor) mode: EditorModeProfile,
    pub(in crate::editor) clipboard: ClipboardPolicy,
}

impl Global for ActiveEditorProfile {}

impl EditorModeProfile {
    pub(crate) fn from_choice(choice: &ProfileChoice) -> Self {
        if choice.helix { Self::Helix }
        else if choice.vim { Self::Vim }
        else if choice.base == ZedBase::Emacs { Self::Emacs }
        else { Self::Default }
    }
}

pub(crate) fn activate_editor_profile(profile: EditorModeProfile, clipboard: ClipboardPolicy, cx: &mut App) {
    cx.set_global(ActiveEditorProfile { mode: profile, clipboard });
}

pub(in crate::editor) fn active_profile(cx: &App) -> ActiveEditorProfile {
    cx.try_global::<ActiveEditorProfile>().copied().unwrap_or_default()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Mode {
    Default,
    VimNormal,
    VimInsert,
    VimVisual,
    VimVisualLine,
    VimVisualBlock,
    HelixNormal,
    HelixSelect,
    Emacs,
}

impl From<EditorModeProfile> for Mode {
    fn from(profile: EditorModeProfile) -> Self {
        match profile {
            EditorModeProfile::Default => Self::Default,
            EditorModeProfile::Vim => Self::VimNormal,
            EditorModeProfile::Helix => Self::HelixNormal,
            EditorModeProfile::Emacs => Self::Emacs,
        }
    }
}

impl Mode {
    pub(super) fn vim_control(self) -> bool {
        matches!(self, Self::VimNormal | Self::VimVisual | Self::VimVisualLine | Self::VimVisualBlock
            | Self::HelixNormal | Self::HelixSelect)
    }

    pub(super) fn is_helix(self) -> bool {
        matches!(self, Self::HelixNormal | Self::HelixSelect)
    }

    pub(super) fn visual(self) -> bool {
        matches!(self, Self::VimVisual | Self::VimVisualLine | Self::VimVisualBlock)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Waiting {
    Find(Find),
    Mark,
    Jump { line: bool },
    Register,
    Replace,
    Record,
    Replay,
}

#[derive(Clone, Copy)]
pub(super) enum RepeatTarget {
    Direct(Target),
    Motion(Motion),
    Display(DisplayMotion),
    Object { around: bool, object: TextObject },
    Find { options: Find, character: char },
}

pub(super) enum Change {
    Operate(Operator, RepeatTarget, Option<usize>),
    Paste { before: bool, helix: bool, value: Register, count: usize },
    Insert { placement: super::modal_actions::Insert, text: String, count: usize },
    ChangeInsert { target: RepeatTarget, count: Option<usize>, text: String },
    Replace { character: char, count: usize },
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::editor) struct EditorSurface {
    pub(super) completion: bool,
    pub(super) code_actions: bool,
    pub(super) signatures: bool,
    pub(super) search_open: bool,
}

impl EditorSurface {
    pub(in crate::editor) fn read(editor: &EditorState) -> Self {
        Self {
            completion: editor.completion_menu_state().open,
            code_actions: editor.code_action_menu_state().open,
            signatures: editor.signature_help().is_some(),
            search_open: editor.search_session().open,
        }
    }

    pub(super) fn menu(self) -> bool {
        self.completion || self.code_actions
    }
}

pub(in crate::editor) fn editor_context(name: &'static str, cx: &App) -> KeyContext {
    let mut context = KeyContext::default();
    context.add(name);
    if let Some(os) = match cx.platform_info().os {
        OperatingSystem::Windows => Some("windows"),
        OperatingSystem::Mac => Some("macos"),
        OperatingSystem::Linux | OperatingSystem::FreeBsd => Some("linux"),
        _ => None,
    } {
        context.set("os", os);
    }
    context
}

pub(super) struct Insertion {
    pub(super) placement: super::modal_actions::Insert,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) group: bool,
    pub(super) valid: bool,
    pub(super) count: usize,
    pub(super) skip_edit_batch: bool,
    pub(super) change: Option<(RepeatTarget, Option<usize>)>,
}

#[derive(Clone)]
pub(super) struct Register {
    pub(super) text: String,
    pub(super) linewise: bool,
    pub(super) blockwise: bool,
}

#[derive(Default)]
pub(in crate::editor) struct EditorRegisters {
    pub(super) unnamed: Option<Register>,
    pub(super) named: BTreeMap<char, Register>,
    pub(super) emacs_kill: String,
    pub(super) clipboard: ClipboardPolicy,
    pub(super) last_clipboard: Option<blake3::Hash>,
    pub(super) macros: Macros,
}

impl EditorRegisters {
    pub(in crate::editor) fn new(clipboard: ClipboardPolicy) -> Self {
        Self { clipboard, ..Self::default() }
    }
}

pub(in crate::editor) struct BufferKeymap {
    pub(super) mode: Mode,
    pub(super) count: Option<usize>,
    pub(super) operator: Option<(Operator, Option<usize>)>,
    pub(super) object: Option<bool>,
    pub(super) waiting: Option<Waiting>,
    pub(super) last_find: Option<(Find, char)>,
    pub(super) marks: BTreeMap<char, usize>,
    pub(super) register: Option<char>,
    pub(super) last_change: Option<Change>,
    pub(super) insertion: Option<Insertion>,
    pub(super) visual_anchor: Option<usize>,
    pub(super) block: Option<Block>,
    pub(super) emacs_mark: Option<usize>,
    pub(super) last_kill_at: Option<usize>,
    pub(super) recording: Option<Recording>,
}

impl BufferKeymap {
    pub(in crate::editor) fn new(profile: EditorModeProfile) -> Self {
        Self {
            mode: profile.into(), count: None, operator: None, object: None, waiting: None, last_find: None,
            marks: BTreeMap::new(), register: None, last_change: None, insertion: None, visual_anchor: None,
            block: None, emacs_mark: None, last_kill_at: None, recording: None,
        }
    }

    pub(in crate::editor) fn clear_pending(&mut self) {
        self.count = None;
        self.operator = None;
        self.object = None;
        self.waiting = None;
        self.register = None;
    }

    pub(in crate::editor) fn blocks_native_mutations(&self) -> bool {
        self.mode.vim_control()
    }

    pub(in crate::editor) fn take_undo_group(&mut self) -> bool {
        self.insertion.take().is_some_and(|insert| insert.group)
    }

    pub(in crate::editor) fn context(&self, surface: EditorSurface, cx: &App) -> KeyContext {
        let mut context = editor_context("SourceBuffer", cx);
        context.set("mode", "full");
        if surface.menu() {
            context.add("menu");
        }
        if surface.completion {
            context.add("showing_completions");
        }
        if surface.signatures {
            context.add("showing_signature_help");
        }
        if surface.search_open {
            use crate::workspace::keymap_actions::SearchCommand::{SelectNextMatch, SelectPreviousMatch};
            context.add(SelectNextMatch.context());
            context.add(SelectPreviousMatch.context());
        }
        if self.emacs_mark.is_some() {
            context.add("selection_mode");
        }
        if self.mode.vim_control() {
            context.add("SourceCommandMode");
        }
        let mode = if self.waiting.is_some() {
            "waiting"
        } else if self.operator.is_some() || self.object.is_some() {
            "operator"
        } else { match self.mode {
            Mode::Default | Mode::Emacs => return context,
            Mode::VimNormal => "normal",
            Mode::VimInsert => "insert",
            Mode::VimVisual | Mode::VimVisualLine | Mode::VimVisualBlock => "visual",
            Mode::HelixNormal => "helix_normal",
            Mode::HelixSelect => "helix_select",
        }};
        context.set("vim_mode", mode);
        if matches!(self.mode, Mode::HelixNormal | Mode::HelixSelect) {
            context.add("helix_mode");
        }
        if self.mode.vim_control() && self.waiting.is_none() {
            context.add("VimControl");
        }
        if self.count.is_some() {
            context.add("VimCount");
        }
        let operator = if self.waiting.is_some() {
            "none"
        } else if let Some(around) = self.object {
            if around { "a" } else { "i" }
        } else {
            self.operator.map_or("none", |(operator, _)| operator.context())
        };
        context.set("vim_operator", operator);
        context
    }
}

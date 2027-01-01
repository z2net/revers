use std::ops::Range;
use std::sync::Arc;

use gpui_kit::KeyBindingContextPredicate;
use serde::{Deserialize, Serialize};

pub(crate) const VERSION: &str = "1.33.0";
pub(crate) const REVISION: &str = "3b41dc26161f439597e42a189131869c46775d8c";
pub(super) const IMPORT_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum TargetOs {
    #[default]
    Windows,
    Linux,
    MacOs,
}

impl TargetOs {
    pub(crate) const ALL: [Self; 3] = [Self::Windows, Self::Linux, Self::MacOs];

    pub(crate) fn host() -> Self {
        if cfg!(target_os = "windows") { Self::Windows }
        else if cfg!(target_os = "macos") { Self::MacOs }
        else { Self::Linux }
    }

    pub(crate) fn label(self) -> &'static str {
        match self { Self::Windows => "Windows", Self::Linux => "Linux", Self::MacOs => "macOS" }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ZedBase {
    Zed,
    #[default]
    VSCode,
    JetBrains,
    SublimeText,
    Atom,
    Emacs,
    Cursor,
    TextMate,
    None,
}

impl ZedBase {
    pub(crate) const ALL: [Self; 9] = [Self::Zed, Self::VSCode, Self::JetBrains, Self::SublimeText,
        Self::Atom, Self::Emacs, Self::Cursor, Self::TextMate, Self::None];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Zed => "Zed", Self::VSCode => "VS Code", Self::JetBrains => "JetBrains",
            Self::SublimeText => "Sublime Text", Self::Atom => "Atom", Self::Emacs => "Emacs",
            Self::Cursor => "Cursor", Self::TextMate => "TextMate", Self::None => "None",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProfileChoice {
    pub os: TargetOs,
    pub base: ZedBase,
    pub vim: bool,
    pub helix: bool,
    pub disable_ai: bool,
    pub include_revers_defaults: bool,
}

impl Default for ProfileChoice {
    fn default() -> Self {
        Self { os: TargetOs::host(), base: ZedBase::VSCode, vim: false, helix: false,
            disable_ai: false, include_revers_defaults: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SourceId {
    Asset(&'static str),
    UserKeymap,
    UserSettings,
}

impl SourceId {
    pub(crate) fn path(self) -> &'static str {
        match self { Self::Asset(path) => path, Self::UserKeymap => "keymap.json", Self::UserSettings => "settings.json" }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BindingOrigin {
    pub source: SourceId,
    pub section: usize,
    pub order: usize,
    pub span: Range<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ActionSpec {
    pub name: String,
    pub argument: Option<serde_json::Value>,
    pub origin: BindingOrigin,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BindingIntent {
    Bind(ActionSpec),
    Null,
    Unbind(ActionSpec),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BindingCandidate {
    pub origin: BindingOrigin,
    pub keys: String,
    pub context: Option<Arc<str>>,
    pub predicate: Option<Arc<KeyBindingContextPredicate>>,
    pub use_key_equivalents: bool,
    pub source_rank: Option<u32>,
    pub intent: BindingIntent,
}

#[derive(Clone, Copy)]
pub(crate) struct Asset {
    pub path: &'static str,
    kind: AssetKind,
}

#[derive(Clone, Copy)]
enum AssetKind {
    Default(TargetOs),
    Overlay(ZedBase, bool),
    Modal,
    Overrides(bool),
}

impl Asset {
    pub(crate) fn layer(self, choice: ProfileChoice) -> Option<usize> {
        if choice.base == ZedBase::None { return None }
        let mac = choice.os == TargetOs::MacOs;
        match self.kind {
            AssetKind::Default(os) if choice.os == os => Some(0),
            AssetKind::Overlay(base, for_mac) if choice.base == base && mac == for_mac => Some(1),
            AssetKind::Modal if choice.vim || choice.helix => Some(2),
            AssetKind::Overrides(for_mac) if mac == for_mac => Some(3),
            _ => None,
        }
    }

    pub(crate) fn rank(self) -> Option<u32> {
        match self.kind {
            AssetKind::Default(_) => Some(3), AssetKind::Overlay(..) => Some(2),
            AssetKind::Modal => Some(1), AssetKind::Overrides(_) => Some(3),
        }
    }

    pub(crate) fn url(self) -> String {
        format!("https://raw.githubusercontent.com/zed-industries/zed/{REVISION}/assets/keymaps/{}", self.path)
    }
}

use AssetKind::{Modal, Overlay, Overrides};
use TargetOs::{Linux, MacOs, Windows};
use ZedBase::{Atom, Cursor, Emacs, JetBrains, SublimeText, TextMate, VSCode};

pub(crate) const ASSETS: [Asset; 19] = [
    Asset { path: "default-windows.json", kind: AssetKind::Default(Windows) },
    Asset { path: "default-linux.json", kind: AssetKind::Default(Linux) },
    Asset { path: "default-macos.json", kind: AssetKind::Default(MacOs) },
    Asset { path: "linux/vscode.json", kind: Overlay(VSCode, false) },
    Asset { path: "linux/jetbrains.json", kind: Overlay(JetBrains, false) },
    Asset { path: "linux/sublime_text.json", kind: Overlay(SublimeText, false) },
    Asset { path: "linux/atom.json", kind: Overlay(Atom, false) },
    Asset { path: "linux/emacs.json", kind: Overlay(Emacs, false) },
    Asset { path: "linux/cursor.json", kind: Overlay(Cursor, false) },
    Asset { path: "macos/vscode.json", kind: Overlay(VSCode, true) },
    Asset { path: "macos/jetbrains.json", kind: Overlay(JetBrains, true) },
    Asset { path: "macos/sublime_text.json", kind: Overlay(SublimeText, true) },
    Asset { path: "macos/atom.json", kind: Overlay(Atom, true) },
    Asset { path: "macos/emacs.json", kind: Overlay(Emacs, true) },
    Asset { path: "macos/cursor.json", kind: Overlay(Cursor, true) },
    Asset { path: "macos/textmate.json", kind: Overlay(TextMate, true) },
    Asset { path: "vim.json", kind: Modal },
    Asset { path: "specific-overrides.json", kind: Overrides(false) },
    Asset { path: "specific-overrides-macos.json", kind: Overrides(true) },
];

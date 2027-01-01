use gpui_kit::Action;
use serde_json::Value;

use super::super::EditorCommand;
use super::emacs::{self, EmacsAction};
use super::modal_actions::{self, ModalAction};
use super::motion::LineBoundary;
use crate::workspace::keymap_actions::BindingReason;

mod kit {
    pub use gpui_kit::base::actions::{SelectDown, SelectLeft, SelectRight, SelectUp};
    pub use gpui_kit::component::input::*;

    pub const NEWLINE: Enter = Enter { secondary: false, shift: false };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EditorBinding {
    id: &'static str,
    pub(super) operation: Operation,
}

impl EditorBinding {
    pub(crate) fn canonical_id(self) -> &'static str {
        self.id
    }

    pub(crate) fn into_action(self) -> Box<dyn Action> {
        Box::new(self)
    }

    pub(crate) fn is_modal(self) -> bool {
        matches!(self.operation, Operation::Modal(_))
    }

    pub(crate) fn available_in_comparison(self) -> bool {
        match self.operation {
            Operation::Command(command) => command.available_in_comparison(),
            Operation::Native(native) => native.is_navigation(),
            Operation::LineBoundary { .. } | Operation::SplitSelection { .. } | Operation::Fold(_) | Operation::UnfoldAll => true,
            Operation::Modal(_) | Operation::Emacs(_) | Operation::DeleteLineBoundary(_) | Operation::ToggleSoftWrap
            | Operation::NewlineAdjacent { .. } | Operation::ToggleComments { .. } | Operation::DeletePreviousWord => false,
        }
    }

    pub(crate) fn is_synchronous_source_sequence_step(self) -> bool {
        use EditorCommand::*;
        match self.operation {
            Operation::Command(command) => matches!(command, Cut | Copy | Paste | SelectAll | Undo | Redo
                | DuplicateLinesUp | DuplicateLinesDown | MoveLinesUp | MoveLinesDown | ToggleComments),
            Operation::Native(native) => !matches!(native, Native::CharacterPalette | Native::Escape),
            Operation::LineBoundary { .. } | Operation::DeleteLineBoundary(_) | Operation::SplitSelection { .. }
            | Operation::NewlineAdjacent { .. } | Operation::ToggleComments { .. } | Operation::DeletePreviousWord => true,
            Operation::Modal(_) | Operation::Emacs(_) | Operation::Fold(_) | Operation::UnfoldAll | Operation::ToggleSoftWrap => false,
        }
    }

    pub(crate) fn is_native_edit(self) -> bool {
        use EditorCommand::*;
        match self.operation {
            Operation::Command(command) => matches!(command, Cut | Paste | Undo | Redo | DuplicateLinesUp
                | DuplicateLinesDown | MoveLinesUp | MoveLinesDown | ToggleComments),
            Operation::Native(native) => native.is_edit(),
            Operation::DeleteLineBoundary(_) | Operation::NewlineAdjacent { .. }
            | Operation::ToggleComments { .. } | Operation::DeletePreviousWord => true,
            _ => false,
        }
    }
}

impl Action for EditorBinding {
    fn boxed_clone(&self) -> Box<dyn Action> {
        Box::new(*self)
    }

    fn partial_eq(&self, action: &dyn Action) -> bool {
        action.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn name(&self) -> &'static str {
        self.id
    }

    fn name_for_type() -> &'static str {
        "revers_editor::Dispatch"
    }

    fn build(_: Value) -> anyhow::Result<Box<dyn Action>> {
        anyhow::bail!("Source editor actions require a resolved binding");
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Operation {
    Command(EditorCommand),
    Native(Native),
    Modal(ModalAction),
    Emacs(EmacsAction),
    LineBoundary { boundary: LineBoundary, extend: bool, soft_wraps: bool },
    DeleteLineBoundary(LineBoundary),
    DeletePreviousWord,
    SplitSelection { keep_selections: bool },
    ToggleSoftWrap,
    NewlineAdjacent { above: bool },
    ToggleComments { advance_downwards: bool, ignore_indent: bool, comment_empty_lines: bool },
    Fold(Option<u32>),
    UnfoldAll,
}

macro_rules! native_actions {
    ($($name:ident => $action:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub(super) enum Native { $($name),+ }

        impl Native {
            pub(super) fn action(self) -> &'static dyn Action {
                match self { $(Self::$name => &kit::$action),+ }
            }
        }
    };
}

native_actions! {
    Left => MoveLeft,
    Right => MoveRight,
    Up => MoveUp,
    Down => MoveDown,
    DocumentStart => MoveToStart,
    DocumentEnd => MoveToEnd,
    PageUp => MovePageUp,
    PageDown => MovePageDown,
    PreviousWord => MoveToPreviousWord,
    NextWord => MoveToNextWord,
    SelectDocumentStart => SelectToStart,
    SelectDocumentEnd => SelectToEnd,
    SelectPreviousWord => SelectToPreviousWordStart,
    SelectNextWord => SelectToNextWordEnd,
    SelectAllMatches => SelectAllOccurrences,
    SelectNext => SelectNextOccurrence,
    SelectLeft => SelectLeft,
    SelectRight => SelectRight,
    SelectUp => SelectUp,
    SelectDown => SelectDown,
    Backspace => Backspace,
    Delete => Delete,
    DeleteLine => DeleteLine,
    DeleteNextWord => DeleteToNextWordEnd,
    Indent => Indent,
    Outdent => Outdent,
    Tab => IndentInline,
    Backtab => OutdentInline,
    Newline => NEWLINE,
    CharacterPalette => ShowCharacterPalette,
    Escape => Escape,
}

impl Native {
    pub(super) fn is_navigation(self) -> bool {
        use Native::*;
        matches!(self, Left | Right | Up | Down | DocumentStart | DocumentEnd | PageUp | PageDown | PreviousWord
            | NextWord | SelectDocumentStart | SelectDocumentEnd | SelectPreviousWord | SelectNextWord
            | SelectAllMatches | SelectNext | SelectLeft | SelectRight | SelectUp | SelectDown)
    }

    fn is_edit(self) -> bool {
        matches!(self, Self::Delete | Self::Backspace | Self::DeleteLine
            | Self::DeleteNextWord | Self::Indent | Self::Outdent | Self::Tab
            | Self::Backtab | Self::Newline)
    }
}

fn command_binding(command: EditorCommand) -> EditorBinding {
    use EditorCommand::*;
    let id = match command {
        Find => "buffer_search::Deploy",
        Replace => "buffer_search::DeployReplace",
        GoToPosition => "go_to_line::Toggle",
        Cut => "editor::Cut",
        Copy => "editor::Copy",
        Paste => "editor::Paste",
        SelectAll => "editor::SelectAll",
        Undo => "editor::Undo",
        Redo => "editor::Redo",
        DuplicateLinesUp => "editor::DuplicateLineUp",
        DuplicateLinesDown => "editor::DuplicateLineDown",
        MoveLinesUp => "editor::MoveLineUp",
        MoveLinesDown => "editor::MoveLineDown",
        ToggleComments => "editor::ToggleComments",
        PreviousTab => "pane::ActivatePreviousItem",
        NextTab => "pane::ActivateNextItem",
    };
    EditorBinding { id, operation: Operation::Command(command) }
}

pub(crate) fn editor_command_action(command: EditorCommand) -> Option<Box<dyn Action>> {
    Some(command_binding(command).into_action())
}

pub(crate) fn resolve_editor_action(name: &str, argument: Option<&Value>) -> Option<Result<EditorBinding, BindingReason>> {
    use EditorCommand::*;

    if name == "editor::ToggleComments" {
        return Some(flags(argument, [("advance_downwards", false), ("ignore_indent", false), ("comment_empty_lines", true)])
            .map(|[advance_downwards, ignore_indent, comment_empty_lines]| EditorBinding {
                id: "editor::ToggleComments",
                operation: Operation::ToggleComments { advance_downwards, ignore_indent, comment_empty_lines },
            }));
    }

    const FOLD_LEVELS: [&str; 9] = [
        "editor::FoldAtLevel_1", "editor::FoldAtLevel_2", "editor::FoldAtLevel_3", "editor::FoldAtLevel_4",
        "editor::FoldAtLevel_5", "editor::FoldAtLevel_6", "editor::FoldAtLevel_7", "editor::FoldAtLevel_8",
        "editor::FoldAtLevel_9",
    ];
    if let Some((index, &id)) = FOLD_LEVELS.iter().enumerate().find(|(_, id)| **id == name) {
        return Some(no_options(argument).map(|()| EditorBinding {
            id, operation: Operation::Fold(Some(index as u32 + 1)),
        }));
    }

    let fold = match name {
        "editor::FoldAll" => Some(no_options(argument).map(|()| EditorBinding {
            id: "editor::FoldAll", operation: Operation::Fold(None),
        })),
        "editor::FoldAtLevel" => Some(argument.and_then(Value::as_u64).and_then(|value| u32::try_from(value).ok())
            .map(|level| EditorBinding { id: "editor::FoldAtLevel", operation: Operation::Fold(Some(level)) })
            .ok_or(BindingReason::InvalidArgument("FoldAtLevel requires an unsigned nesting level"))),
        "editor::UnfoldAll" => Some(no_options(argument).map(|()| EditorBinding {
            id: "editor::UnfoldAll", operation: Operation::UnfoldAll,
        })),
        _ => None,
    };
    if fold.is_some() {
        return fold;
    }

    let line_boundary = match name {
        "editor::MoveToBeginningOfLine" => Some(("editor::MoveToBeginningOfLine", true, false)),
        "editor::MoveToEndOfLine" => Some(("editor::MoveToEndOfLine", false, false)),
        "editor::SelectToBeginningOfLine" => Some(("editor::SelectToBeginningOfLine", true, true)),
        "editor::SelectToEndOfLine" => Some(("editor::SelectToEndOfLine", false, true)),
        _ => None,
    };
    if let Some((id, beginning, extend)) = line_boundary {
        let operation = if beginning {
            flags(argument, [("stop_at_soft_wraps", !extend), ("stop_at_indent", false)]).map(|[soft_wraps, indent]| {
                Operation::LineBoundary { boundary: LineBoundary::Start { indent }, extend, soft_wraps }
            })
        } else {
            flags(argument, [("stop_at_soft_wraps", !extend)]).map(|[soft_wraps]| {
                Operation::LineBoundary { boundary: LineBoundary::End, extend, soft_wraps }
            })
        };
        return Some(operation.map(|operation| EditorBinding { id, operation }));
    }

    if name == "editor::DeleteToBeginningOfLine" {
        return Some(flags(argument, [("stop_at_indent", false)]).map(|[indent]| EditorBinding {
            id: "editor::DeleteToBeginningOfLine", operation: Operation::DeleteLineBoundary(LineBoundary::Start { indent }),
        }));
    }
    if name == "editor::DeleteToEndOfLine" {
        return Some(no_options(argument).map(|()| EditorBinding {
            id: "editor::DeleteToEndOfLine", operation: Operation::DeleteLineBoundary(LineBoundary::End),
        }));
    }

    if name == "editor::DeleteToPreviousWordStart" {
        return Some(flags(argument, [("ignore_newlines", false), ("ignore_brackets", false)]).and_then(|options| {
            let reason = match options {
                [false, false] => return Ok(EditorBinding {
                    id: "editor::DeleteToPreviousWordStart", operation: Operation::DeletePreviousWord,
                }),
                [true, false] => "Source word deletion requires ignore_newlines to be false",
                [false, true] => "Source word deletion requires ignore_brackets to be false",
                [true, true] => "Source word deletion requires ignore_newlines and ignore_brackets to be false",
            };
            Err(BindingReason::Unsupported(reason))
        }));
    }

    if name == "editor::SplitSelectionIntoLines" {
        return Some(flags(argument, [("keep_selections", false)]).map(|[keep_selections]| EditorBinding {
            id: "editor::SplitSelectionIntoLines", operation: Operation::SplitSelection { keep_selections },
        }));
    }

    let standard = match name {
        "editor::ToggleSoftWrap" => Some(("editor::ToggleSoftWrap", Operation::ToggleSoftWrap)),
        "editor::NewlineAbove" => Some(("editor::NewlineAbove", Operation::NewlineAdjacent { above: true })),
        "editor::NewlineBelow" => Some(("editor::NewlineBelow", Operation::NewlineAdjacent { above: false })),
        _ => None,
    };
    if let Some((id, operation)) = standard {
        return Some(flags(argument, []).map(|_| EditorBinding { id, operation }));
    }

    let command = match name {
        "buffer_search::Deploy" => Some(Find),
        "buffer_search::DeployReplace" => Some(Replace),
        "go_to_line::Toggle" => Some(GoToPosition),
        "editor::Cut" => Some(Cut),
        "editor::Copy" => Some(Copy),
        "editor::Paste" => Some(Paste),
        "editor::SelectAll" => Some(SelectAll),
        "editor::Undo" => Some(Undo),
        "editor::Redo" => Some(Redo),
        "editor::DuplicateLineUp" => Some(DuplicateLinesUp),
        "editor::DuplicateLineDown" => Some(DuplicateLinesDown),
        "editor::MoveLineUp" => Some(MoveLinesUp),
        "editor::MoveLineDown" => Some(MoveLinesDown),
        "pane::ActivatePreviousItem" => Some(PreviousTab),
        "pane::ActivateNextItem" => Some(NextTab),
        _ => None,
    };
    if let Some(command) = command {
        return Some(no_options(argument).map(|()| command_binding(command)));
    }

    use Native::*;
    let (id, native) = match name {
        "editor::MoveLeft" => ("editor::MoveLeft", Left),
        "editor::MoveRight" => ("editor::MoveRight", Right),
        "editor::MoveUp" => ("editor::MoveUp", Up),
        "editor::MoveDown" => ("editor::MoveDown", Down),
        "editor::MoveToBeginning" => ("editor::MoveToBeginning", DocumentStart),
        "editor::MoveToEnd" => ("editor::MoveToEnd", DocumentEnd),
        "editor::MovePageUp" => ("editor::MovePageUp", PageUp),
        "editor::MovePageDown" => ("editor::MovePageDown", PageDown),
        "editor::MoveToPreviousWordStart" => ("editor::MoveToPreviousWordStart", PreviousWord),
        "editor::MoveToNextWordEnd" => ("editor::MoveToNextWordEnd", NextWord),
        "editor::SelectToBeginning" => ("editor::SelectToBeginning", SelectDocumentStart),
        "editor::SelectToEnd" => ("editor::SelectToEnd", SelectDocumentEnd),
        "editor::SelectToPreviousWordStart" => ("editor::SelectToPreviousWordStart", SelectPreviousWord),
        "editor::SelectToNextWordEnd" => ("editor::SelectToNextWordEnd", SelectNextWord),
        "editor::SelectAllMatches" => ("editor::SelectAllMatches", SelectAllMatches),
        "editor::SelectNext" => ("editor::SelectNext", SelectNext),
        "editor::SelectLeft" => ("editor::SelectLeft", SelectLeft),
        "editor::SelectRight" => ("editor::SelectRight", SelectRight),
        "editor::SelectUp" => ("editor::SelectUp", SelectUp),
        "editor::SelectDown" => ("editor::SelectDown", SelectDown),
        "editor::Backspace" => ("editor::Backspace", Backspace),
        "editor::Delete" => ("editor::Delete", Delete),
        "editor::DeleteLine" => ("editor::DeleteLine", DeleteLine),
        "editor::DeleteToNextWordEnd" => ("editor::DeleteToNextWordEnd", DeleteNextWord),
        "editor::Indent" => ("editor::Indent", Indent),
        "editor::Outdent" => ("editor::Outdent", Outdent),
        "editor::Tab" => ("editor::Tab", Tab),
        "editor::Backtab" => ("editor::Backtab", Backtab),
        "editor::Newline" => ("editor::Newline", Newline),
        "editor::ShowCharacterPalette" if cfg!(target_os = "macos") => ("editor::ShowCharacterPalette", CharacterPalette),
        "editor::ShowCharacterPalette" => {
            return Some(Err(BindingReason::Unsupported("The platform does not expose a character palette")));
        }
        "editor::Cancel" => ("editor::Cancel", Escape),
        _ => return modal_actions::resolve(name, argument).map(|binding| {
            binding.map(|(id, action)| EditorBinding { id, operation: Operation::Modal(action) })
        }).or_else(|| emacs::resolve(name, argument).map(|binding| {
            binding.map(|(id, action)| EditorBinding { id, operation: Operation::Emacs(action) })
        })),
    };
    let shape = match native {
        PageUp | PageDown => bool_options(argument, &[("center_cursor", false)]),
        SelectNext => bool_options(argument, &[("replace_newest", false)]),
        DeleteNextWord => bool_options(argument, &[("ignore_newlines", false), ("ignore_brackets", false)]),
        _ => no_options(argument),
    };
    Some(shape.map(|()| EditorBinding { id, operation: Operation::Native(native) }))
}

pub(super) fn no_options(argument: Option<&Value>) -> Result<(), BindingReason> {
    if argument.is_none_or(|value| value.as_object().is_some_and(|object| object.is_empty())) {
        Ok(())
    } else {
        Err(BindingReason::InvalidArgument("This source editor action takes no arguments"))
    }
}

pub(super) fn flags<const N: usize>(argument: Option<&Value>, options: [(&str, bool); N]) -> Result<[bool; N], BindingReason> {
    let mut values = options.map(|(_, default)| default);
    let Some(value) = argument else { return Ok(values) };
    let object = value.as_object().ok_or(BindingReason::InvalidArgument("Expected an object of editor options"))?;
    for (name, value) in object {
        let Some(index) = options.iter().position(|(option, _)| *option == name.as_str()) else {
            return Err(BindingReason::InvalidArgument("Unknown source editor option"));
        };
        values[index] = value.as_bool().ok_or(BindingReason::InvalidArgument("Expected a boolean editor option"))?;
    }
    Ok(values)
}

fn bool_options(argument: Option<&Value>, supported: &[(&str, bool)]) -> Result<(), BindingReason> {
    let Some(value) = argument else { return Ok(()) };
    let object = value.as_object().ok_or(BindingReason::InvalidArgument("Expected an object of editor options"))?;
    for (name, value) in object {
        let Some((_, supported_value)) = supported.iter().find(|(option, _)| *option == name.as_str()) else {
            return Err(BindingReason::InvalidArgument("Unknown source editor option"));
        };
        let value = value.as_bool().ok_or(BindingReason::InvalidArgument("Expected a boolean editor option"))?;
        if value != *supported_value {
            return Err(BindingReason::Unsupported("The editor does not implement this option"));
        }
    }
    Ok(())
}

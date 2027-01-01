use serde_json::Value;

use super::actions::{flags, no_options};
use super::motion::{DisplayMotion, Motion};
use super::objects::TextObject;
use crate::workspace::keymap_actions::BindingReason;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ModalAction {
    Move(Motion),
    Display(DisplayMotion),
    Count(u8),
    Insert(Insert),
    Normal,
    ToggleVisual { linewise: bool },
    ToggleBlock,
    NormalBefore,
    Push(Operator),
    Clear,
    CurrentLine,
    Apply { operator: Operator, target: Target },
    PushObject { around: bool },
    Object(TextObject),
    PushFind(Find),
    FindAgain { reverse: bool },
    PushMark,
    PushJump { line: bool },
    PushRegister,
    PushReplace,
    Paste { before: bool, preserve: bool, helix: bool },
    Undo,
    Redo,
    Repeat,
    ToggleRecord,
    ReplayRegister,
    ReplayLast,
    HelixLine,
    HelixGotoLine,
    HelixCollapse,
    HelixKeepNewest,
    HelixTrim,
    HelixDuplicate { down: bool },
    HelixSearch { forward: bool },
    OtherEnd,
    HelixApply { operator: Operator, keep_register: bool },
    HelixReplace,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Operator {
    Delete,
    Change,
    Yank,
    Uppercase,
    Lowercase,
    ToggleCase,
}

impl Operator {
    pub(super) fn context(self) -> &'static str {
        match self {
            Self::Delete => "d",
            Self::Change => "c",
            Self::Yank => "y",
            Self::Uppercase => "gU",
            Self::Lowercase => "gu",
            Self::ToggleCase => "g~",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Target { Right, Left, LineEnd, Line, Selection, SelectedLines }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Insert { Before, After, Indent, LineEnd, Above, Below, SelectionStart, SelectionEnd }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Find {
    pub(super) forward: bool,
    pub(super) adjacent: bool,
    pub(super) multiline: bool,
}

pub(super) fn resolve(name: &str, argument: Option<&Value>) -> Option<Result<(&'static str, ModalAction), BindingReason>> {
    use ModalAction::*;
    use Motion::*;
    use Operator::*;
    use Target::{Line, SelectedLines, Selection};

    macro_rules! action {
        ($id:ident, $operation:expr) => {
            Some(no_options(argument).map(|()| (concat!("vim::", stringify!($id)), $operation)))
        };
        ($id:ident, $options:expr, |$values:pat_param| $operation:expr) => {
            Some(flags(argument, $options).map(|$values| (concat!("vim::", stringify!($id)), $operation)))
        };
    }
    match name {
        "vim::Left" => action!(Left, Move(Left { wrap: false })),
        "vim::Right" => action!(Right, Move(Right { wrap: false })),
        "vim::WrappingLeft" => action!(WrappingLeft, Move(Left { wrap: true })),
        "vim::WrappingRight" => action!(WrappingRight, Move(Right { wrap: true })),
        "vim::Up" | "vim::Down" => Some(flags(argument, [("display_lines", false)]).map(|[display]| {
            let down = name == "vim::Down";
            let operation = if display { Display(DisplayMotion::Vertical { down }) } else { Move(Vertical { down }) };
            (if down { "vim::Down" } else { "vim::Up" }, operation)
        })),
        "vim::StartOfLine" => action!(StartOfLine, [("display_lines", false)], |[display]| {
            if display { Display(DisplayMotion::Start { indent: false }) } else { Move(LineStart { indent: false }) }
        }),
        "vim::FirstNonWhitespace" => action!(FirstNonWhitespace, [("display_lines", false)], |[display]| {
            if display { Display(DisplayMotion::Start { indent: true }) } else { Move(LineStart { indent: true }) }
        }),
        "vim::EndOfLine" => action!(EndOfLine, [("display_lines", false)], |[display]| {
            if display { Display(DisplayMotion::End) } else { Move(LineEnd) }
        }),
        "vim::StartOfDocument" => action!(StartOfDocument, Move(DocumentStart)),
        "vim::EndOfDocument" => action!(EndOfDocument, Move(DocumentEnd)),
        "vim::HelixGotoLine" => action!(HelixGotoLine, HelixGotoLine),
        "vim::NextLineStart" => action!(NextLineStart, Move(NextLine { down: true })),
        "vim::PreviousLineStart" => action!(PreviousLineStart, Move(NextLine { down: false })),
        "vim::NextWordStart" => action!(NextWordStart, [("ignore_punctuation", false)], |[big]| {
            Move(WordStart { forward: true, big })
        }),
        "vim::PreviousWordStart" => action!(PreviousWordStart, [("ignore_punctuation", false)], |[big]| {
            Move(WordStart { forward: false, big })
        }),
        "vim::NextWordEnd" => action!(NextWordEnd, [("ignore_punctuation", false)], |[big]| {
            Move(WordEnd { forward: true, big })
        }),
        "vim::PreviousWordEnd" => action!(PreviousWordEnd, [("ignore_punctuation", false)], |[big]| {
            Move(WordEnd { forward: false, big })
        }),
        "vim::StartOfParagraph" => action!(StartOfParagraph, Move(Paragraph { forward: false })),
        "vim::EndOfParagraph" => action!(EndOfParagraph, Move(Paragraph { forward: true })),
        "vim::Number" => Some(argument.and_then(Value::as_u64).filter(|number| *number < 10)
            .map(|number| ("vim::Number", Count(number as u8)))
            .ok_or(BindingReason::InvalidArgument("Expected one integer digit from 0 to 9"))),
        "vim::InsertBefore" => action!(InsertBefore, Insert(self::Insert::Before)),
        "vim::InsertAfter" => action!(InsertAfter, Insert(self::Insert::After)),
        "vim::InsertFirstNonWhitespace" => action!(InsertFirstNonWhitespace, Insert(self::Insert::Indent)),
        "vim::InsertEndOfLine" => action!(InsertEndOfLine, Insert(self::Insert::LineEnd)),
        "vim::InsertLineAbove" => action!(InsertLineAbove, Insert(self::Insert::Above)),
        "vim::InsertLineBelow" => action!(InsertLineBelow, Insert(self::Insert::Below)),
        "vim::HelixInsert" => action!(HelixInsert, Insert(self::Insert::SelectionStart)),
        "vim::HelixAppend" => action!(HelixAppend, Insert(self::Insert::SelectionEnd)),
        "vim::HelixInsertEndOfLine" => action!(HelixInsertEndOfLine, Insert(self::Insert::LineEnd)),
        "vim::SwitchToNormalMode" => action!(SwitchToNormalMode, Normal),
        "vim::SwitchToHelixNormalMode" => action!(SwitchToHelixNormalMode, Normal),
        "vim::NormalBefore" => action!(NormalBefore, NormalBefore),
        "vim::ToggleVisual" => action!(ToggleVisual, ToggleVisual { linewise: false }),
        "vim::ToggleVisualLine" => action!(ToggleVisualLine, ToggleVisual { linewise: true }),
        "vim::ToggleVisualBlock" => action!(ToggleVisualBlock, ToggleBlock),
        "vim::PushDelete" => action!(PushDelete, Push(Delete)),
        "vim::PushChange" => action!(PushChange, Push(Change)),
        "vim::PushYank" => action!(PushYank, Push(Yank)),
        "vim::PushUppercase" => action!(PushUppercase, Push(Uppercase)),
        "vim::PushLowercase" => action!(PushLowercase, Push(Lowercase)),
        "vim::PushOppositeCase" => action!(PushOppositeCase, Push(ToggleCase)),
        "vim::ClearOperators" => action!(ClearOperators, Clear),
        "vim::CurrentLine" => action!(CurrentLine, CurrentLine),
        "vim::DeleteRight" => action!(DeleteRight, Apply { operator: Delete, target: Target::Right }),
        "vim::DeleteLeft" => action!(DeleteLeft, Apply { operator: Delete, target: Target::Left }),
        "vim::DeleteToEndOfLine" => action!(DeleteToEndOfLine, Apply { operator: Delete, target: Target::LineEnd }),
        "vim::ChangeToEndOfLine" => action!(ChangeToEndOfLine, Apply { operator: Change, target: Target::LineEnd }),
        "vim::YankLine" => action!(YankLine, Apply { operator: Yank, target: Line }),
        "vim::VisualDelete" => action!(VisualDelete, Apply { operator: Delete, target: Selection }),
        "vim::VisualYank" => action!(VisualYank, Apply { operator: Yank, target: Selection }),
        "vim::VisualDeleteLine" => action!(VisualDeleteLine, Apply { operator: Delete, target: SelectedLines }),
        "vim::VisualYankLine" => action!(VisualYankLine, Apply { operator: Yank, target: SelectedLines }),
        "vim::Substitute" => action!(Substitute, Apply { operator: Change, target: Target::Right }),
        "vim::SubstituteLine" => action!(SubstituteLine, Apply { operator: Change, target: Line }),
        "vim::ConvertToUpperCase" => action!(ConvertToUpperCase, Apply { operator: Uppercase, target: Selection }),
        "vim::ConvertToLowerCase" => action!(ConvertToLowerCase, Apply { operator: Lowercase, target: Selection }),
        "vim::ChangeCase" => action!(ChangeCase, Apply { operator: ToggleCase, target: Target::Right }),
        "vim::PushObject" => action!(PushObject, [("around", false)], |[around]| PushObject { around }),
        "vim::Word" => action!(Word, [("ignore_punctuation", false)], |[big]| Object(TextObject::Word { big })),
        "vim::Paragraph" => action!(Paragraph, Object(TextObject::Paragraph)),
        "vim::EntireFile" => action!(EntireFile, Object(TextObject::File)),
        "vim::Quotes" => action!(Quotes, Object(TextObject::Quote('\''))),
        "vim::BackQuotes" => action!(BackQuotes, Object(TextObject::Quote('`'))),
        "vim::DoubleQuotes" => action!(DoubleQuotes, Object(TextObject::Quote('"'))),
        "vim::VerticalBars" => action!(VerticalBars, Object(TextObject::Quote('|'))),
        "vim::Parentheses" => pair_object("vim::Parentheses", argument, '(', ')'),
        "vim::SquareBrackets" => pair_object("vim::SquareBrackets", argument, '[', ']'),
        "vim::CurlyBrackets" => pair_object("vim::CurlyBrackets", argument, '{', '}'),
        "vim::AngleBrackets" => pair_object("vim::AngleBrackets", argument, '<', '>'),
        "vim::PushFindForward" => action!(PushFindForward, [("before", false), ("multiline", false)],
            |[adjacent, multiline]| PushFind(Find { forward: true, adjacent, multiline })),
        "vim::PushFindBackward" => action!(PushFindBackward, [("after", false), ("multiline", false)],
            |[adjacent, multiline]| PushFind(Find { forward: false, adjacent, multiline })),
        "vim::RepeatFind" => action!(RepeatFind, FindAgain { reverse: false }),
        "vim::RepeatFindReversed" => action!(RepeatFindReversed, FindAgain { reverse: true }),
        "vim::PushMark" => action!(PushMark, PushMark),
        "vim::PushJump" => action!(PushJump, [("line", false)], |[line]| PushJump { line }),
        "vim::PushRegister" => action!(PushRegister, PushRegister),
        "vim::PushReplace" => action!(PushReplace, PushReplace),
        "vim::Paste" => action!(Paste, [("before", false), ("preserve_clipboard", false)],
            |[before, preserve]| Paste { before, preserve, helix: false }),
        "vim::Undo" => action!(Undo, Undo),
        "vim::Redo" => action!(Redo, Redo),
        "vim::Repeat" => action!(Repeat, Repeat),
        "vim::ToggleRecord" => action!(ToggleRecord, ToggleRecord),
        "vim::PushReplayRegister" => action!(PushReplayRegister, ReplayRegister),
        "vim::ReplayLastRecording" => action!(ReplayLastRecording, ReplayLast),
        "vim::HelixPaste" => action!(HelixPaste, [("before", false)],
            |[before]| Paste { before, preserve: true, helix: true }),
        "vim::HelixSelectLine" => action!(HelixSelectLine, HelixLine),
        "vim::HelixCollapseSelection" => action!(HelixCollapseSelection, HelixCollapse),
        "vim::HelixKeepNewestSelection" => action!(HelixKeepNewestSelection, HelixKeepNewest),
        "vim::HelixTrimSelections" => action!(HelixTrimSelections, HelixTrim),
        "vim::HelixDuplicateAbove" => action!(HelixDuplicateAbove, HelixDuplicate { down: false }),
        "vim::HelixDuplicateBelow" => action!(HelixDuplicateBelow, HelixDuplicate { down: true }),
        "vim::HelixSelectNext" => action!(HelixSelectNext, HelixSearch { forward: true }),
        "vim::HelixSelectPrevious" => action!(HelixSelectPrevious, HelixSearch { forward: false }),
        "vim::OtherEnd" => action!(OtherEnd, OtherEnd),
        "vim::HelixDelete" => action!(HelixDelete, HelixApply { operator: Delete, keep_register: false }),
        "vim::HelixYank" => action!(HelixYank, HelixApply { operator: Yank, keep_register: false }),
        "vim::HelixSubstitute" => action!(HelixSubstitute, HelixApply { operator: Change, keep_register: false }),
        "vim::HelixSubstituteNoYank" => action!(HelixSubstituteNoYank, HelixApply { operator: Change, keep_register: true }),
        "vim::HelixReplaceWithYanked" => action!(HelixReplaceWithYanked, HelixReplace),
        "vim::ToggleReplace" | "vim::UndoReplace" => Some(Err(BindingReason::Unsupported(
            "The editor supports single-character replace, not a continuous IME-aware overwrite session",
        ))),
        "vim::HelixSelectRegex" => Some(Err(BindingReason::Unsupported(
            "The source search panel does not expose a selection-scoped regex command",
        ))),
        "vim::HelixJumpToWord" => Some(Err(BindingReason::Unsupported(
            "The source editor does not expose Helix word-jump labels",
        ))),
        "vim::Class" | "vim::Method" | "vim::Argument" | "vim::Tag" | "vim::SelectNextSyntaxNode"
        | "vim::SelectPreviousSyntaxNode" | "vim::SelectLargerSyntaxNode" | "vim::SelectSmallerSyntaxNode" => {
            Some(Err(BindingReason::Unsupported("The editor does not expose this syntax selection or object")))
        }
        _ => None,
    }
}

fn pair_object(id: &'static str, argument: Option<&Value>, left: char, right: char)
    -> Option<Result<(&'static str, ModalAction), BindingReason>>
{
    Some(flags(argument, [("opening", false)]).and_then(|[opening]| {
        if opening {
            return Err(BindingReason::Unsupported("The opening-delimiter search form has no exact Source operation"));
        }
        Ok((id, ModalAction::Object(TextObject::Pair { left, right })))
    }))
}

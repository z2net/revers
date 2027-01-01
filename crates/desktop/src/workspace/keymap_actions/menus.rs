use gpui_kit::Action;
use serde_json::Value;

use super::{BindingReason, BindingScope, WorkbenchBinding};

macro_rules! surface_actions {
    ($kind:ident, $namespace:literal, $variant:ident, $resolve:ident; $($name:ident => $scope:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub(crate) enum $kind { $($name),+ }

        impl $kind {
            pub(crate) fn context(self) -> &'static str {
                match self { $(Self::$name => $scope),+ }
            }
        }

        impl Action for $kind {
            fn boxed_clone(&self) -> Box<dyn Action> { Box::new(*self) }

            fn partial_eq(&self, action: &dyn Action) -> bool {
                action.as_any().downcast_ref::<Self>() == Some(self)
            }

            fn name(&self) -> &'static str {
                match self { $(Self::$name => concat!($namespace, "::", stringify!($name))),+ }
            }

            fn name_for_type() -> &'static str { concat!("revers_keymap::", stringify!($kind)) }

            fn build(_: Value) -> anyhow::Result<Box<dyn Action>> {
                anyhow::bail!("Resolve this action with the owning keymap scope")
            }
        }

        pub(super) fn $resolve(name: &str, argument: Option<&Value>) -> Option<Result<WorkbenchBinding, BindingReason>> {
            let command = match name {
                $(concat!($namespace, "::", stringify!($name)) => $kind::$name,)+
                _ => return None,
            };
            if argument.is_some_and(|argument| !argument.as_object().is_some_and(|object| object.is_empty())) {
                return Some(Err(BindingReason::InvalidArgument("This action takes no arguments")));
            }
            Some(Ok(WorkbenchBinding { action: Box::new(command), scope: BindingScope::$variant(command), confirmation: false }))
        }
    };
}

surface_actions!(MenuCommand, "menu", Menu, resolve_menu;
    Confirm => "KeymapMenuConfirm",
    Cancel => "KeymapMenuCancel",
    SelectNext => "KeymapMenuNext",
    SelectPrevious => "KeymapMenuPrevious",
    SelectFirst => "KeymapMenuFirst",
    SelectLast => "KeymapMenuLast",
    SelectParent => "KeymapMenuParent",
    SelectChild => "KeymapMenuChild",
);

surface_actions!(SearchCommand, "search", Search, resolve_search;
    FocusSearch => "KeymapSearchFocus",
    SelectNextMatch => "KeymapSearchNext",
    SelectPreviousMatch => "KeymapSearchPrevious",
    SelectAllMatches => "KeymapSearchAll",
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PickerQueryEdit {
    Backspace,
    DeleteToBeginningOfLine,
    DeleteToPreviousWordStart,
}

impl Action for PickerQueryEdit {
    fn boxed_clone(&self) -> Box<dyn Action> { Box::new(*self) }

    fn partial_eq(&self, action: &dyn Action) -> bool {
        action.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Backspace => "editor::Backspace",
            Self::DeleteToBeginningOfLine => "editor::DeleteToBeginningOfLine",
            Self::DeleteToPreviousWordStart => "editor::DeleteToPreviousWordStart",
        }
    }

    fn name_for_type() -> &'static str { "revers_keymap::PickerQueryEdit" }

    fn build(_: Value) -> anyhow::Result<Box<dyn Action>> {
        anyhow::bail!("Resolve this action with the owned picker query")
    }
}

pub(super) fn resolve_picker_query_edit(
    name: &str, argument: Option<&Value>,
) -> Option<Result<WorkbenchBinding, BindingReason>> {
    let action = match name {
        "editor::Backspace" => PickerQueryEdit::Backspace,
        "editor::DeleteToBeginningOfLine" => PickerQueryEdit::DeleteToBeginningOfLine,
        "editor::DeleteToPreviousWordStart" => PickerQueryEdit::DeleteToPreviousWordStart,
        _ => return None,
    };
    if argument.is_some_and(|argument| !argument.as_object().is_some_and(|object| object.is_empty())) {
        return Some(Err(BindingReason::InvalidArgument("This picker query edit takes no arguments")));
    }
    Some(Ok(WorkbenchBinding { action: Box::new(action), scope: BindingScope::PickerQuery, confirmation: false }))
}

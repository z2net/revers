use gpui_kit::Action;
use serde_json::Value;

use super::{BindingReason, BindingScope, WorkbenchBinding};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BashAction { Focus, Choose, UseDefault, Start, Stop, PasteText }

impl Action for BashAction {
    fn boxed_clone(&self) -> Box<dyn Action> { Box::new(*self) }

    fn partial_eq(&self, action: &dyn Action) -> bool {
        action.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Focus => "revers_keymap::FocusBash",
            Self::Choose => "revers_keymap::ChooseBash",
            Self::UseDefault => "revers_keymap::UseDefaultBash",
            Self::Start => "revers_keymap::StartBash",
            Self::Stop => "revers_keymap::StopBash",
            Self::PasteText => "terminal::PasteText",
        }
    }

    fn name_for_type() -> &'static str { "revers_keymap::BashAction" }

    fn build(_: Value) -> anyhow::Result<Box<dyn Action>> {
        anyhow::bail!("Resolve this action with the owning terminal scope")
    }
}

pub(super) fn resolve(name: &str, argument: Option<&Value>) -> Option<Result<WorkbenchBinding, BindingReason>> {
    use boltz_terminal as native;

    let (action, scope, confirmation): (Box<dyn Action>, BindingScope, bool) = match name {
        "terminal::Copy" => (Box::new(native::Copy), BindingScope::Terminal, false),
        "terminal::Paste" => (Box::new(native::Paste), BindingScope::Terminal, false),
        "terminal::PasteText" => (Box::new(BashAction::PasteText), BindingScope::Terminal, false),
        "terminal::Clear" => (Box::new(native::Clear), BindingScope::Terminal, false),
        "terminal::SelectAll" => (Box::new(native::SelectAll), BindingScope::Terminal, false),
        "terminal::ScrollLineUp" => (Box::new(native::ScrollLineUp), BindingScope::Terminal, false),
        "terminal::ScrollLineDown" => (Box::new(native::ScrollLineDown), BindingScope::Terminal, false),
        "terminal::ScrollPageUp" => (Box::new(native::ScrollPageUp), BindingScope::Terminal, false),
        "terminal::ScrollPageDown" => (Box::new(native::ScrollPageDown), BindingScope::Terminal, false),
        "terminal::ScrollToTop" => (Box::new(native::ScrollToTop), BindingScope::Terminal, false),
        "terminal::ScrollToBottom" => (Box::new(native::ScrollToBottom), BindingScope::Terminal, false),
        "terminal::ScrollToPreviousCommand" => (Box::new(native::ScrollToPreviousCommand), BindingScope::Terminal, false),
        "terminal::ScrollToNextCommand" => (Box::new(native::ScrollToNextCommand), BindingScope::Terminal, false),
        "terminal::ToggleViMode" => (Box::new(native::ToggleViMode), BindingScope::Terminal, false),
        "revers_keymap::FocusBash" => (Box::new(BashAction::Focus), BindingScope::BashPanel, false),
        "revers_keymap::ChooseBash" => (Box::new(BashAction::Choose), BindingScope::BashPanel, true),
        "revers_keymap::UseDefaultBash" => (Box::new(BashAction::UseDefault), BindingScope::BashPanel, true),
        "revers_keymap::StartBash" => (Box::new(BashAction::Start), BindingScope::BashPanel, true),
        "revers_keymap::StopBash" => (Box::new(BashAction::Stop), BindingScope::BashPanel, true),
        "terminal::SendText" | "terminal::SendKeystroke" => {
            return Some(Err(BindingReason::Unsupported("Terminal keymaps do not inject arbitrary terminal input")));
        }
        "workspace::NewTerminal" | "workspace::NewCenterTerminal" | "terminal::RerunTask" => {
            return Some(Err(BindingReason::Unsupported("Revers has one local Bash console and a separate Run panel")));
        }
        _ => return None,
    };
    Some(if argument.is_none_or(|value| value.as_object().is_some_and(|options| options.is_empty())) {
        Ok(WorkbenchBinding { action, scope, confirmation })
    } else {
        Err(BindingReason::InvalidArgument("This terminal action takes no arguments"))
    })
}

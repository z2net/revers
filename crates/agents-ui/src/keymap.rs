use gpui_kit::{Action, KeyContext};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentKeyAction {
    NewThread,
    AddHarness,
    FocusCompose,
    Send,
    Stop,
    FocusThreadSearch,
    NextVisibleThread,
    PreviousVisibleThread,
}

impl Action for AgentKeyAction {
    fn boxed_clone(&self) -> Box<dyn Action> { Box::new(*self) }

    fn partial_eq(&self, action: &dyn Action) -> bool {
        action.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn name(&self) -> &'static str {
        match self {
            Self::NewThread => "agent::NewThread",
            Self::AddHarness => "revers_keymap::AddAgentHarness",
            Self::FocusCompose => "revers_keymap::FocusAgentCompose",
            Self::Send => "agent::Chat",
            Self::Stop => "revers_keymap::StopAgentTurn",
            Self::FocusThreadSearch => "revers_keymap::FocusThreadSearch",
            Self::NextVisibleThread => "revers_keymap::NextVisibleThread",
            Self::PreviousVisibleThread => "revers_keymap::PreviousVisibleThread",
        }
    }

    fn name_for_type() -> &'static str { "revers_keymap::AgentKeyAction" }

    fn build(_: Value) -> anyhow::Result<Box<dyn Action>> {
        anyhow::bail!("Resolve this action with the owning agent scope")
    }
}

pub(super) fn composer_context() -> KeyContext {
    let mut context = KeyContext::default();
    context.add("AgentCompose");
    context.add("use_modifier_to_send");
    context
}

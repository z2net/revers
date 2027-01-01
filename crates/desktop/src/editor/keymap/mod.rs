mod actions;
mod block;
mod command_input;
mod comments;
mod dispatch;
mod emacs;
mod macros;
mod modal;
mod modal_actions;
mod modal_edit;
mod motion;
mod native_guard;
mod objects;
mod state;
mod word_delete;

pub(crate) use actions::{EditorBinding, editor_command_action, resolve_editor_action};
pub(super) use command_input::guard_platform_input;
#[cfg(test)]
pub(super) use command_input::simulate_platform_edit;
pub(crate) use state::{ClipboardPolicy, EditorModeProfile, activate_editor_profile};
pub(super) use state::{ActiveEditorProfile, BufferKeymap, EditorRegisters, EditorSurface, active_profile, editor_context};

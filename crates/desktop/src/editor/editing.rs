use gpui_kit::component::input::{
    Copy, CopyLineDown, CopyLineUp, Cut, MoveLineDown, MoveLineUp, Paste, Redo, SelectAll, ToggleComments,
    Undo,
};
use gpui_kit::*;

use super::Sources;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EditorCommand {
    Find,
    Replace,
    GoToPosition,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Undo,
    Redo,
    DuplicateLinesUp,
    DuplicateLinesDown,
    MoveLinesUp,
    MoveLinesDown,
    ToggleComments,
    PreviousTab,
    NextTab,
}

impl EditorCommand {
    pub(crate) fn available_in_comparison(self) -> bool {
        matches!(self, Self::Find | Self::Copy | Self::SelectAll)
    }
}

impl Sources {
    pub(crate) fn editor_command_enabled(&self, command: EditorCommand) -> bool {
        self.tabs.get(self.active).is_some()
            && (!matches!(command, EditorCommand::NextTab | EditorCommand::PreviousTab) || self.tabs.len() > 1)
    }

    pub(crate) fn editor_command(
        &mut self, command: EditorCommand, comparison: bool, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if !self.editor_command_enabled(command) {
            return;
        }
        let tab = &self.tabs[self.active];
        let code = if comparison {
            let Some((_, code)) = &tab.conflict else { return };
            if !command.available_in_comparison() {
                return;
            }
            code
        } else {
            &tab.code
        };
        let action: &dyn Action = match command {
            EditorCommand::Find | EditorCommand::Replace => {
                code.update(cx, |editor, cx| {
                    editor.focus(window, cx);
                    editor.open_search(matches!(command, EditorCommand::Replace), cx);
                });
                return;
            }
            EditorCommand::GoToPosition => {
                self.open_position(window, cx);
                return;
            }
            EditorCommand::PreviousTab | EditorCommand::NextTab => {
                let count = self.tabs.len();
                let next = if matches!(command, EditorCommand::NextTab) {
                    (self.active + 1) % count
                } else {
                    self.active.checked_sub(1).unwrap_or(count - 1)
                };
                self.select(next, None, true, window, cx);
                return;
            }
            EditorCommand::Cut => &Cut,
            EditorCommand::Copy => &Copy,
            EditorCommand::Paste => &Paste,
            EditorCommand::SelectAll => &SelectAll,
            EditorCommand::Undo => &Undo,
            EditorCommand::Redo => &Redo,
            EditorCommand::DuplicateLinesUp => &CopyLineUp,
            EditorCommand::DuplicateLinesDown => &CopyLineDown,
            EditorCommand::MoveLinesUp => &MoveLineUp,
            EditorCommand::MoveLinesDown => &MoveLineDown,
            EditorCommand::ToggleComments => &ToggleComments,
        };
        let focus = code.read(cx).focus_handle(cx);
        focus.focus(window, cx);
        self.dispatch_native_editor_action(&focus, action, window, cx);
    }

    pub(crate) fn comparison_focused(&self, window: &Window, cx: &App) -> bool {
        self.tabs.get(self.active).and_then(|tab| tab.conflict.as_ref())
            .is_some_and(|(_, code)| code.read(cx).focus_handle(cx).contains_focused(window, cx))
    }

    pub(crate) fn breakpoint_candidate(&self, window: &Window, cx: &App)
        -> Option<(EntityId, crate::source::SourceFile, u32)>
    {
        let tab = self.tabs.get(self.active)?;
        let editor = tab.code.read(cx);
        if tab.dirty || tab.saving.is_some() || tab.conflict.is_some() || editor.is_composing()
            || !editor.focus_handle(cx).is_focused(window)
        {
            return None;
        }
        let source = tab.base.clone()?;
        Some((tab.code.entity_id(), source, editor.cursor_position().line.saturating_add(1)))
    }
}

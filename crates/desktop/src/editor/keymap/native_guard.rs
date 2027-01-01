use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::input as kit;
use gpui_kit::*;

use crate::editor::Sources;
use super::state::EditorSurface;

impl Sources {
    pub(in crate::editor) fn guard_native_editor_mutations(
        &self, leaf: Div, code: &Entity<kit::EditorState>, cx: &App,
    ) -> Div {
        let guard = self.allow_native_source_mutation.clone();
        let focus = code.read(cx).focus_handle(cx);
        let code = code.downgrade();
        let block = move |window: &Window, cx: &mut App| {
            if !guard.get() && focus.is_focused(window)
                && code.upgrade().is_some_and(|code| {
                    let editor = code.read(cx);
                    !editor.is_composing() && !EditorSurface::read(editor).menu()
                })
            {
                cx.stop_propagation();
            }
        };
        macro_rules! protect {
            ($($action:ident),+ $(,)?) => {{
                let mut leaf = leaf;
                $(
                    let capture = block.clone();
                    leaf = leaf.capture_action(move |_: &kit::$action, window, cx| capture(window, cx));
                )+
                leaf
            }};
        }
        protect!(
            Enter, Backspace, Delete, DeleteLine, DeleteToBeginningOfLine, DeleteToEndOfLine,
            DeleteToPreviousWordStart, DeleteToNextWordEnd, Cut, Paste, Undo, Redo, Indent, Outdent,
            IndentInline, OutdentInline, MoveLineUp, MoveLineDown, CopyLineUp, CopyLineDown, ToggleComments,
        )
    }

    pub(in crate::editor) fn dispatch_native_editor_action(
        &self, focus: &FocusHandle, action: &dyn Action, window: &mut Window, cx: &mut App,
    ) {
        // The authorized EditorBinding can dispatch a Kit action on this focus
        // path while Sources is leased. The capture callback only sees this flag.
        let permission = NativeMutation::enter(&self.allow_native_source_mutation);
        focus.dispatch_action(action, window, cx);
        drop(permission);
    }
}

struct NativeMutation<'a> {
    enabled: &'a Cell<bool>,
    previous: bool,
}

impl<'a> NativeMutation<'a> {
    fn enter(enabled: &'a Rc<Cell<bool>>) -> Self {
        Self { enabled, previous: enabled.replace(true) }
    }
}

impl Drop for NativeMutation<'_> {
    fn drop(&mut self) {
        self.enabled.set(self.previous);
    }
}

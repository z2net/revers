use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::input::EditorState;
use gpui_kit::*;

use super::state::EditorSurface;

pub(in crate::editor) fn guard_platform_input(editor: &Entity<EditorState>, blocked: Rc<Cell<bool>>) -> Canvas<()> {
    let editor = editor.clone();
    canvas(|_, _, _| (), move |bounds, (), window, cx| {
        let state = editor.read(cx);
        let focus = state.focus_handle(cx);
        if focus.is_focused(window) && !state.is_composing() && !EditorSurface::read(state).menu() {
            let bounds = state.text_bounds().unwrap_or(bounds);
            let native = ElementInputHandler::new(bounds, editor);
            // GPUI takes the last handler for this exact focus during paint.
            window.handle_input(&focus, CommandInput { native, blocked }, cx);
        }
    }).absolute().inset_0()
}

struct CommandInput {
    native: ElementInputHandler<EditorState>,
    blocked: Rc<Cell<bool>>,
}

#[cfg(test)]
pub(in crate::editor) fn simulate_platform_edit(
    editor: Entity<EditorState>, blocked: Rc<Cell<bool>>, window: &mut Window, cx: &mut App,
) {
    let bounds = editor.read(cx).input_bounds();
    let mut handler = CommandInput { native: ElementInputHandler::new(bounds, editor), blocked };
    handler.replace_and_mark_text_in_range(None, "未", None, window, cx);
    handler.replace_text_in_range(None, "Ω", window, cx);
}

impl InputHandler for CommandInput {
    fn selected_text_range(&mut self, ignore_disabled: bool, window: &mut Window, cx: &mut App) -> Option<UTF16Selection> {
        self.native.selected_text_range(ignore_disabled, window, cx)
    }

    fn marked_text_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.native.marked_text_range(window, cx)
    }

    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, window: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        self.native.text_for_range(range, adjusted, window, cx)
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, window: &mut Window, cx: &mut App) {
        if !self.blocked.get() { self.native.replace_text_in_range(range, text, window, cx) }
    }

    fn replace_and_mark_text_in_range(
        &mut self, range: Option<Range<usize>>, text: &str, selected: Option<Range<usize>>, window: &mut Window,
        cx: &mut App,
    ) {
        if !self.blocked.get() { self.native.replace_and_mark_text_in_range(range, text, selected, window, cx) }
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut App) {
        if !self.blocked.get() { self.native.unmark_text(window, cx) }
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut App) {
        if !self.blocked.get() { self.native.paste(item, window, cx) }
    }

    fn bounds_for_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut App) -> Option<Bounds<Pixels>> {
        self.native.bounds_for_range(range, window, cx)
    }

    fn selection_bounds_for_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut App)
        -> Vec<Bounds<Pixels>> {
        self.native.selection_bounds_for_range(range, window, cx)
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, window: &mut Window, cx: &mut App) -> Option<usize> {
        self.native.character_index_for_point(point, window, cx)
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut App) {
        self.native.set_selected_text_range(range, window, cx);
    }

    fn element_bounds(&mut self, window: &mut Window, cx: &mut App) -> Option<Bounds<Pixels>> {
        self.native.element_bounds(window, cx)
    }

    fn text_length_utf16(&mut self, window: &mut Window, cx: &mut App) -> Option<usize> {
        self.native.text_length_utf16(window, cx)
    }

    fn accepts_text_input(&mut self, window: &mut Window, cx: &mut App) -> bool {
        !self.blocked.get() && self.native.accepts_text_input(window, cx)
    }

    fn prefers_ime_for_printable_keys(&mut self, window: &mut Window, cx: &mut App) -> bool {
        !self.blocked.get() && self.native.prefers_ime_for_printable_keys(window, cx)
    }

    fn text_input_configuration(&mut self, window: &mut Window, cx: &mut App) -> TextInputConfiguration {
        if self.blocked.get() { TextInputConfiguration::default() } else { self.native.text_input_configuration(window, cx) }
    }

    fn text_input_editable_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        if self.blocked.get() { None } else { self.native.text_input_editable_range(window, cx) }
    }
}

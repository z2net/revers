use gpui_kit::*;

use super::actions::{EditorBinding, Operation};
use super::modal_actions::ModalAction;
use super::modal_edit::Edit;
use super::state::{EditorSurface, Mode};
use crate::editor::Sources;

impl Sources {
    pub(crate) fn focused_editor_is_composing(&self, window: &Window, cx: &App) -> bool {
        self.tabs.get(self.active).is_some_and(|tab| {
            std::iter::once(&tab.code).chain(tab.conflict.iter().map(|(_, code)| code)).any(|code| {
                let editor = code.read(cx);
                editor.focus_handle(cx).is_focused(window) && editor.is_composing()
            })
        })
    }

    pub(in crate::editor) fn dispatch_editor_binding(
        &mut self, binding: &EditorBinding, comparison: bool, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(self.active) else {
            cx.propagate();
            return;
        };
        let code = if comparison {
            tab.conflict.as_ref().map(|(_, code)| code)
        } else {
            Some(&tab.code)
        };
        let Some(code) = code else {
            cx.propagate();
            return;
        };
        let editor = code.read(cx);
        if !editor.focus_handle(cx).is_focused(window) || editor.is_composing() {
            cx.propagate();
            return;
        }
        match binding.operation {
            Operation::Command(command)
                if (!comparison || command.available_in_comparison()) && self.editor_command_enabled(command) =>
            {
                if !comparison { self.tabs[self.active].keymap.last_kill_at = None }
                self.editor_command(command, comparison, window, cx);
            }
            Operation::Native(native) if !comparison => {
                let focus = editor.focus_handle(cx);
                let code = code.clone();
                let point = super::modal_edit::head(&editor.selections()[0]);
                let target = tab.keymap.emacs_native_target(native, editor.text(), point);
                let state = &mut self.tabs[self.active].keymap;
                state.last_kill_at = None;
                if let Some(target) = target {
                    code.update(cx, |editor, cx| {
                        let mut edit = Edit { editor, registers: &mut self.editor_registers, window, cx };
                        state.apply_emacs_motion(&mut edit, target, false);
                    });
                } else {
                    if native == super::actions::Native::Escape { state.emacs_mark = None }
                    self.dispatch_native_editor_action(&focus, native.action(), window, cx);
                }
                cx.notify();
            }
            Operation::LineBoundary { boundary, extend, soft_wraps } if !comparison => {
                let code = code.clone();
                let state = &mut self.tabs[self.active].keymap;
                state.last_kill_at = None;
                code.update(cx, |editor, cx| {
                    let selections = editor.selections().into_iter().enumerate().map(|(index, (range, reversed))| {
                        let (point, anchor) = if reversed { (range.start, range.end) } else { (range.end, range.start) };
                        let target = boundary.target(editor, point, soft_wraps);
                        let mark = (index == 0 && state.mode == Mode::Emacs).then_some(state.emacs_mark).flatten();
                        let anchor = mark.or_else(|| extend.then_some(anchor)).unwrap_or(target);
                        (anchor.min(target)..anchor.max(target), target < anchor)
                    }).collect();
                    editor.set_selections(selections, cx);
                });
            }
            Operation::Emacs(action) if !comparison && editor.is_editable() => {
                let code = code.clone();
                let state = &mut self.tabs[self.active].keymap;
                let result = code.update(cx, |editor, cx| {
                    let mut edit = Edit { editor, registers: &mut self.editor_registers, window, cx };
                    state.emacs_action(action, &mut edit)
                });
                match result {
                    Ok(true) => cx.notify(),
                    Ok(false) => cx.propagate(),
                    Err(message) => {
                        self.status = message.into();
                        cx.notify();
                    }
                }
            }
            Operation::SplitSelection if !comparison => {
                let code = code.clone();
                code.update(cx, |editor, cx| {
                    use super::motion::{grapheme, line_content, row};
                    let text = editor.text();
                    let mut result = Vec::new();
                    for (range, reversed) in editor.selections() {
                        let first = row(text, range.start);
                        let last = row(text, if range.is_empty() { range.end } else { grapheme(text, range.end, false) });
                        let rows = first..=last;
                        let active_row = if reversed { first } else { last };
                        for row in std::iter::once(active_row).chain(rows.filter(|row| *row != active_row)) {
                            let line = line_content(text, row);
                            let start = range.start.max(line.start).min(line.end);
                            let end = range.end.min(line.end).max(start);
                            result.push((start..end, reversed));
                        }
                    }
                    editor.set_selections(result, cx);
                });
            }
            Operation::Modal(action) if !comparison && editor.is_editable() => {
                let focus = editor.focus_handle(cx);
                let code = code.clone();
                if matches!(action, ModalAction::Normal | ModalAction::NormalBefore | ModalAction::Clear)
                    && editor.search_session().open
                {
                    code.update(cx, |editor, cx| editor.close_search(cx));
                    return;
                }
                if EditorSurface::read(editor).menu() {
                    cx.propagate();
                    return;
                }
                let profile = self.keymap_profile;
                let tab = &mut self.tabs[self.active];
                let state = &mut tab.keymap;
                if matches!(action, ModalAction::Undo | ModalAction::Redo) && state.mode.vim_control() {
                    state.recording = None;
                    state.clear_pending();
                    let history: &dyn Action = if action == ModalAction::Undo {
                        &gpui_kit::component::input::Undo
                    } else {
                        &gpui_kit::component::input::Redo
                    };
                    self.dispatch_native_editor_action(&focus, history, window, cx);
                    cx.notify();
                    return;
                }
                let result = code.update(cx, |editor, cx| {
                    let mut edit = Edit { editor, registers: &mut self.editor_registers, window, cx };
                    state.modal_action(action, profile, &mut edit)
                });
                tab.block_platform_input.set(state.blocks_native_mutations());
                match result {
                    Ok(true) => cx.notify(),
                    Ok(false) => cx.propagate(),
                    Err(message) => {
                        state.clear_pending();
                        self.status = message.into();
                        cx.notify();
                    }
                }
            }
            _ => cx.propagate(),
        }
    }

    pub(in crate::editor) fn capture_editor_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let editor = tab.code.read(cx);
        if !editor.focus_handle(cx).is_focused(window) || editor.is_composing() || !editor.is_editable()
            || EditorSurface::read(editor).menu()
        {
            return;
        }
        let mode = tab.keymap.mode;
        let key = &event.keystroke;
        let text = key.key_char.as_deref().or_else(|| {
            (!key.modifiers.control && !key.modifiers.platform && key.key.chars().count() == 1).then_some(key.key.as_str())
        });
        let Some(text) = text else { return };
        if text.is_empty() || text.chars().all(char::is_control) { return }
        if !mode.vim_control() {
            if mode == Mode::Emacs {
                tab.keymap.last_kill_at = None;
                tab.keymap.emacs_mark = None;
                cx.notify();
            }
            return;
        }

        cx.stop_propagation();
        let mut characters = text.chars();
        let first = characters.next().filter(|ch| !ch.is_control());
        if let Some(ch) = first.filter(|_| characters.next().is_none()) {
            let result = tab.code.update(cx, |editor, cx| {
                let mut edit = Edit { editor, registers: &mut self.editor_registers, window, cx };
                tab.keymap.pending_character(ch, &mut edit)
            });
            if let Err(message) = result { self.status = message.into() }
            tab.block_platform_input.set(tab.keymap.blocks_native_mutations());
        } else {
            tab.keymap.clear_pending();
            tab.keymap.last_kill_at = None;
            tab.keymap.emacs_mark = None;
            tab.keymap.recording = None;
        }
        cx.notify();
    }

    pub(in crate::editor) fn editor_blurred(&mut self, code: &Entity<gpui_kit::component::input::EditorState>,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| &tab.code == code) {
            tab.keymap.clear_pending();
            if tab.keymap.take_undo_group() {
                code.update(cx, |editor, _| editor.end_undo_group());
            }
            if tab.keymap.mode == Mode::VimInsert {
                tab.keymap.mode = self.keymap_profile.into();
            }
            tab.block_platform_input.set(tab.keymap.blocks_native_mutations());
            cx.notify();
        }
    }
}

use std::rc::Rc;

use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::{IndexPath, Sizable, WindowExt, v_flex};
use gpui_kit::*;

use super::Sources;
use crate::workspace::keymap_actions::{MenuCommand, workbench::{self, WorkbenchAction, WorkbenchOperation}};

gpui_kit::actions!(revers_keymap, [RecentTabsAction, RecentTabsLastAction]);

pub(crate) fn action(select_last: bool) -> Box<dyn Action> {
    if select_last { Box::new(RecentTabsLastAction) } else { Box::new(RecentTabsAction) }
}

impl Sources {
    pub(super) fn dispatch_tab_action(&mut self, action: &WorkbenchAction, window: &mut Window, cx: &mut Context<Self>) {
        use WorkbenchOperation::*;

        let Some(active) = self.tabs.get(self.active) else { cx.propagate(); return };
        let editor = active.code.read(cx);
        if !editor.focus_handle(cx).is_focused(window) || editor.is_composing() || window.active_dialog(cx).is_some() {
            cx.propagate();
            return;
        }
        let count = self.tabs.len() + usize::from(self.analysis_path.is_some());
        let target = match action.operation {
            TabAt(index) => Some(index),
            LastTab => count.checked_sub(1),
            AlternateTab => self.recent_tabs.iter().rev().filter(|id| **id != active.code.entity_id())
                .find_map(|id| self.tabs.iter().position(|tab| tab.code.entity_id() == *id)),
            AdjacentTab { forward: true, wrap } => {
                (self.active + 1 < self.tabs.len()).then_some(self.active + 1).or(wrap.then_some(0))
            }
            AdjacentTab { forward: false, wrap } => self.active.checked_sub(1)
                .or_else(|| if wrap { self.tabs.len().checked_sub(1) } else { None }),
            _ => { cx.propagate(); return }
        };
        if let Some(target) = target.filter(|&target| target < count) {
            if target == self.tabs.len() {
                self.tab_reveal.borrow_mut().take();
                cx.emit(super::SourceAction::ShowAnalysis);
                cx.notify();
            } else {
                self.select(target, None, true, window, cx);
            }
        }
    }

    pub(super) fn note_recent_tab(&mut self, index: usize) {
        let selected = self.tabs[index].code.entity_id();
        self.recent_tabs.retain(|id| *id != selected && self.tabs.iter().any(|tab| tab.code.entity_id() == *id));
        self.recent_tabs.push(selected);
    }

    pub(crate) fn can_switch_recent_tabs(&self) -> bool {
        self.tabs.len() > 1
    }

    pub(crate) fn open_recent_tabs(&self, select_last: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_switch_recent_tabs() || window.active_dialog(cx).is_some() {
            return;
        }
        let active = self.tabs.get(self.active);
        let tabs = active.into_iter().chain(self.recent_tabs.iter().rev()
            .filter_map(|id| self.tabs.iter().find(|tab| tab.code.entity_id() == *id))
            .filter(|tab| active.is_none_or(|active| active.code != tab.code)));
        let entries: Rc<[(EntityId, CommandItem)]> = tabs.map(|tab| {
            let label = tab.base.as_ref().map_or_else(|| tab.title(), |file| {
                revers_views::display_path(file.path.strip_prefix(&self.root).unwrap_or(&file.path))
            });
            (tab.code.entity_id(), CommandItem::new().label(label))
        }).collect::<Vec<_>>().into();
        let count = entries.len();
        if count < 2 { return }

        let active_modifiers = window.modifiers();
        let shortcuts: Rc<[(KeyBinding, bool)]> = if let Some(focus) = window.focused(cx) {
            [false, true].into_iter().filter_map(|last| {
                window.highest_precedence_binding_for_action_in(action(last).as_ref(), &focus)
                    .filter(|binding| binding.keystrokes().len() == 1)
                    .map(|binding| (binding, last))
            }).collect::<Vec<_>>().into()
        } else {
            Rc::from([])
        };
        let state = cx.new(|cx| CommandState::new(window, cx));
        let selection = state.clone();
        let source = cx.weak_entity();
        let initial_row = if select_last { count - 1 } else { 1 };
        let initial_target = entries[initial_row].0;
        let initial_source = source.clone();
        let id = window.open_dialog(cx, move |dialog, window, _| {
            let selected = state.clone();
            let cycling = selected.clone();
            let confirm = source.clone();
            let release = confirm.clone();
            let entries_for_confirm = entries.clone();
            let entries_for_release = entries.clone();
            let shortcuts = shortcuts.clone();
            let width = px(510.).min((window.viewport_size().width - px(24.)).max(px(0.)));
            let menu = state.clone();
            dialog.width(width).title("Recent source tabs").child(v_flex()
                .key_context(workbench::command_menu_context("RecentSourceTabs"))
                .on_action(move |action: &MenuCommand, window, cx| workbench::command_menu(&menu, *action, window, cx))
                .capture_key_down(move |event, window, cx| {
                    if let Some((_, last)) = shortcuts.iter()
                        .find(|(binding, _)| binding.match_keystrokes(std::slice::from_ref(&event.keystroke)) == Some(false))
                    {
                        cycling.update(cx, |state, cx| {
                            let row = state.selected_index().map_or(0, |selected| selected.row);
                            let row = if *last { (row + count - 1) % count } else { (row + 1) % count };
                            state.set_selected_index(Some(IndexPath::new(row)), window, cx);
                        });
                        cx.stop_propagation();
                    }
                })
                .on_modifiers_changed(move |event, window, cx| {
                    if active_modifiers.modified() && !active_modifiers.is_subset_of(&event.modifiers)
                        && let Some(index) = selected.read(cx).selected_index()
                        && let Some((id, _)) = entries_for_release.get(index.row)
                    {
                        activate(&release, *id, window, cx);
                    }
                })
                .child(Command::new(&state).small().searchable(false).aria_label("Recent source tabs")
                    .items(entries.iter().map(|(_, item)| item.clone()))
                    .on_confirm(move |index, window, cx| {
                        if let Some((id, _)) = entries_for_confirm.get(index.row) {
                            activate(&confirm, *id, window, cx);
                        }
                    })
                    .on_cancel(|window, cx| window.close_dialog(cx))))
        });
        window.on_next_frame(move |window, cx| {
            if window.active_dialog(cx) == Some(id) {
                if active_modifiers.modified() && !active_modifiers.is_subset_of(&window.modifiers()) {
                    activate(&initial_source, initial_target, window, cx);
                } else {
                    selection.update(cx, |state, cx| {
                        state.set_selected_index(Some(IndexPath::new(initial_row)), window, cx);
                        state.focus(window, cx);
                    });
                }
            }
        });
    }
}

fn activate(source: &WeakEntity<Sources>, tab_id: EntityId, window: &mut Window, cx: &mut App) {
    window.close_dialog(cx);
    let _ = source.update(cx, |source, cx| {
        if let Some(index) = source.tabs.iter().position(|tab| tab.code.entity_id() == tab_id) {
            source.select(index, None, true, window, cx);
        }
    });
}

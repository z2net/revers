use std::ops::Range;

use gpui_kit::component::button::Button;
use gpui_kit::component::input::EditorState;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Disableable, Sizable, h_flex};
use gpui_kit::*;
use revers_api::{Address, Version};
use uuid::Uuid;

use crate::{AnalysisPanel, action, navigation::format_address};

pub(super) struct CodePosition {
    pub version: Version,
    pub debug_generation: Option<Uuid>,
    selection: Range<usize>,
    reversed: bool,
    scroll: Point<Pixels>,
}

impl CodePosition {
    fn capture(version: Version, debug_generation: Option<Uuid>, editor: &EditorState) -> Self {
        Self {
            version, debug_generation, selection: editor.selected_range(), reversed: editor.is_selection_reversed(),
            scroll: editor.scroll_offset(),
        }
    }

    pub(super) fn restore(&self, text: &str, editor: &mut EditorState, cx: &mut Context<EditorState>) {
        if text.get(self.selection.clone()).is_some() {
            editor.set_selected_range_with_direction(self.selection.clone(), self.reversed, cx);
            editor.set_scroll_offset(self.scroll, cx);
        }
    }
}

impl AnalysisPanel {
    pub(super) fn remember_code_position(&mut self, cx: &App) {
        if self.query().kind == "decompile" && self.report.is_some() && let Some(document) = &self.document {
            self.navigation.remember_code(CodePosition::capture(
                document.version(), document.debug_generation(), self.code.read(cx),
            ));
        }
    }

    fn code_sources(&self, cx: &App) -> Vec<Address> {
        if self.query().kind != "decompile" {
            return Vec::new();
        }
        self.report.as_ref().map_or_else(Vec::new, |report| {
            report.source_addresses(self.code.read(cx).selected_range())
        })
    }

    fn follow_code_source(&mut self, at: Address, window: &mut Window, cx: &mut Context<Self>) {
        if self.ready() && self.code_sources(cx).contains(&at) {
            self.follow(at, window, cx);
        }
    }

    pub(super) fn code_navigation(&self, panel: &Entity<Self>, cx: &App) -> impl IntoElement {
        let addresses = self.code_sources(cx);
        let button = match addresses.as_slice() {
            [] => Button::new("pseudocode-origin").small().label("Go to Instruction").disabled(true).into_any_element(),
            [at] => {
                let at = *at;
                action(panel, "pseudocode-origin", format!("Go to {}", format_address(at)), self.ready(),
                    move |panel, window, cx| panel.follow_code_source(at, window, cx)).into_any_element()
            }
            _ => {
                let panel = panel.downgrade();
                Button::new("pseudocode-origin-menu").small().label("Go to Instruction").disabled(!self.ready())
                    .dropdown_menu(move |menu, _, _| {
                        addresses.iter().copied().fold(menu, |menu, at| {
                            let panel = panel.clone();
                            menu.item(PopupMenuItem::new(format_address(at)).on_click(move |_, window, cx| {
                                let _ = panel.update(cx, |panel, cx| panel.follow_code_source(at, window, cx));
                            }))
                        })
                    }).into_any_element()
            }
        };
        h_flex().child(button)
    }
}

#[cfg(test)]
mod tests {
    use super::{AnalysisPanel, CodePosition};
    use gpui_kit::TestAppContext;
    use revers_api::{Address, Report, TextOrigin, Version};
    use uuid::Uuid;

    #[gpui_kit::test]
    fn editor_restores_unicode_selection_and_history_keeps_the_original_query(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let version = Version { instance: Uuid::new_v4(), revision: 1 };
        let newer = Version { revision: 2, ..version };
        let window = cx.add_window(AnalysisPanel::new);
        window.update(cx, |panel, window, cx| {
            let mut query = panel.query().clone();
            query.kind = "decompile".into();
            query.at = Address::va(0x1000);
            assert!(panel.navigation.push(query.clone()));
            let text = "Ω\nvalue + 1";
            let selected = "Ω\n".len().."Ω\nvalue".len();
            let targets = vec![Address::va(0x1003), Address::va(0x1010)];
            panel.report = Some(Report {
                text: text.into(), text_origins: vec![TextOrigin {
                    start: selected.start, end: selected.end, addresses: targets.clone(),
                }], ..Report::default()
            });
            panel.code.update(cx, |editor, cx| {
                editor.set_value(text, window, cx);
                editor.set_selected_range_with_direction(selected.clone(), true, cx);
            });
            assert_eq!(panel.code_sources(cx), targets);
            panel.navigation.remember_code(CodePosition::capture(version, None, panel.code.read(cx)));

            let mut listing = query.clone();
            listing.kind = "listing".into();
            listing.at = Address::va(0x1010);
            assert!(panel.navigation.push(listing.clone()));
            assert!(panel.navigation.step(false));
            assert_eq!(panel.query(), &query);
            assert!(panel.navigation.code_position(newer, None).is_none());
            assert!(panel.navigation.code_position(version, Some(Uuid::new_v4())).is_none());
            let position = panel.navigation.code_position(version, None).unwrap();
            panel.code.update(cx, |editor, cx| {
                editor.set_value(text, window, cx);
                assert_eq!(editor.selected_range(), 0..0);
                position.restore(text, editor, cx);
                assert_eq!(editor.selected_range(), selected);
                assert!(editor.is_selection_reversed());
                assert_eq!(editor.selected_text(), "value");
            });
            assert_eq!(panel.code_sources(cx), targets);
            assert!(panel.navigation.step(true));
            assert_eq!(panel.query(), &listing);
        }).unwrap();
    }
}

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::input::{Editor, EditorState, GutterStyle};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_views::display_path;

use super::{CloseSource, LanguageServerCommand, NewSource, OpenSource, SaveSource, SourceAction, Sources};
use super::keymap::{EditorBinding, editor_context, guard_platform_input};
use crate::settings::EditorPreferences;
use crate::workspace::keymap_actions::SearchCommand;

fn action(id: &'static str, icon: IconName, label: &'static str) -> Button {
    Button::new(id).ghost().small().size(px(24.)).icon(icon).tooltip(label).accessibility_label(label)
}

fn code_view(code: &Entity<EditorState>, readonly: bool, preferences: EditorPreferences, cx: &App) -> Editor {
    let theme = cx.theme();
    let highlight = &theme.highlight_theme.style;
    Editor::new(code).appearance(false).bordered(false).readonly(readonly).xsmall().h_full()
        .aria_label(if readonly { "Disk version" } else { "Source editor" })
        .text_size(px(preferences.font_size_px)).line_height(px(preferences.font_size_px * (26. / 16.)))
        .gutter_style(GutterStyle::default().with_gap(px(18.))
            .with_line_number_color(highlight.editor_line_number.unwrap_or(theme.muted_foreground))
            .with_active_line_number_color(highlight.editor_active_line_number.unwrap_or(theme.foreground)))
}

#[derive(PartialEq)]
pub(super) struct TabReveal {
    bounds: Bounds<Pixels>,
    index: Option<usize>,
    source: Option<EntityId>,
    image: Option<std::path::PathBuf>,
}

pub(crate) fn file_tabs(sources: &Entity<Sources>, analysis_active: bool, cx: &App) -> impl IntoElement {
    let target = sources.downgrade();
    let sources = sources.read(cx);
    let codes = sources.tabs.iter().map(|tab| tab.code.clone()).collect::<Vec<_>>();
    let image = sources.analysis_path.as_ref().and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned()).or_else(|| analysis_active.then(|| "Analysis".into()));
    let has_image_tab = image.is_some();
    let image_label = image.clone();
    let document_count = codes.len() + usize::from(sources.analysis_path.is_some());
    let selected = if analysis_active { Some(codes.len()) } else { (!codes.is_empty()).then_some(sources.active) };
    let active_code = selected.and_then(|index| codes.get(index)).map(Entity::entity_id);
    let active_image = analysis_active.then(|| sources.analysis_path.clone()).flatten();
    let close_owner = target.clone();
    let tabs = sources.tabs.iter().enumerate().map(|(index, tab)| {
        let code = tab.code.clone();
        let owner = close_owner.clone();
        let caption = if tab.dirty { "Close unsaved file" } else { "Close file" };
        let close = Button::new(SharedString::from(format!("close-source-tab-{}", code.entity_id().as_u64())))
            .ghost().xsmall().compact().size(px(20.)).icon(IconName::Close).disabled(tab.saving.is_some())
            .accessibility_label(caption).tooltip(caption)
            .when(Some(index) != selected, |button| button.opacity(0.)
                .group_hover("source-tab", |style| style.opacity(1.))
                .focus_visible(|style| style.opacity(1.)))
            .on_click(move |_, window, cx| {
                let _ = owner.update(cx, |sources, cx| sources.close_tab(&code, window, cx));
            });
        let status = if tab.saving.is_some() { "…" } else if tab.dirty { "●" } else { "" };
        Tab::new().group("source-tab").rounded_none().label(tab.title()).suffix(
            h_flex().when(!status.is_empty(), |row| row.child(div().text_xs().child(status))).child(close),
        )
    }).chain(image.map(|name| Tab::new().rounded_none().label(name)));
    let new_file = target.clone();
    let menu_owner = target.clone();
    let menu_codes = codes.clone();
    let activate = std::rc::Rc::new(move |index: usize, window: &mut Window, cx: &mut App| {
        let _ = target.update(cx, |sources, cx| {
            if let Some(code) = codes.get(index) {
                if let Some(index) = sources.tabs.iter().position(|tab| tab.code == *code) {
                    sources.select(index, None, !analysis_active, window, cx);
                    if analysis_active {
                        cx.emit(SourceAction::ShowSource);
                    }
                }
            } else if index == codes.len() && has_image_tab {
                sources.tab_reveal.borrow_mut().take();
                cx.emit(SourceAction::ShowAnalysis);
                cx.notify();
            }
        });
    });
    let previous = selected.and_then(|index| index.checked_sub(1));
    let next = selected.map(|index| index + 1).filter(|&index| index < document_count);
    let go_previous = activate.clone();
    let go_next = activate.clone();
    let strip = TabBar::new("source-files").h(px(32.)).w_full().menu(true).children(tabs)
        .max_width(px(160.)).track_scroll(&sources.tab_scroll)
        .when_some(selected, |tabs, index| tabs.selected_index(index))
        .prefix(h_flex().pl(px(4.)).gap(px(3.))
            .child(action("previous-file-tab", IconName::ArrowLeft, "Previous tab").disabled(previous.is_none())
                .on_click(move |_, window, cx| {
                    if let Some(index) = previous {
                        go_previous(index, window, cx);
                    }
                }))
            .child(action("next-file-tab", IconName::ArrowRight, "Next tab").disabled(next.is_none())
                .on_click(move |_, window, cx| {
                    if let Some(index) = next {
                        go_next(index, window, cx);
                    }
                })))
        .suffix(action("new-source", IconName::Plus, "New file").on_click(move |_, window, cx| {
            let _ = new_file.update(cx, |sources, cx| {
                sources.insert(None, None, !analysis_active, window, cx);
                if analysis_active {
                    cx.emit(SourceAction::ShowSource);
                }
            });
        }))
        .on_click(move |index, window, cx| activate(*index, window, cx))
        .context_menu(move |index, menu, _, cx| {
            if let Some(code) = menu_codes.get(index) {
                text_tab_menu(menu, menu_owner.clone(), code.clone(), cx)
            } else {
                let owner = menu_owner.clone();
                menu.when_some(image_label.clone(), |menu, name| menu.label(name))
                    .item(PopupMenuItem::new("Show Source").on_click(move |_, _, cx| {
                    let _ = owner.update(cx, |_, cx| cx.emit(SourceAction::ShowSource));
                }))
            }
        });
    let reveal = sources.tab_reveal.clone();
    let scroll = sources.tab_scroll.clone();
    div().h(px(32.)).w_full().flex_shrink_0().on_prepaint(move |bounds, _, _| {
        let next = TabReveal { bounds, index: selected, source: active_code, image: active_image };
        let mut previous = reveal.borrow_mut();
        if previous.as_ref() != Some(&next) {
            *previous = Some(next);
            if let Some(index) = selected {
                scroll.scroll_to_item(index);
            }
        }
    }).child(strip)
}

fn text_tab_menu(
    menu: PopupMenu, owner: WeakEntity<Sources>, code: Entity<EditorState>, cx: &App,
) -> PopupMenu {
    let Some(sources) = owner.upgrade() else { return menu };
    let sources = sources.read(cx);
    let Some(tab) = sources.tabs.iter().find(|tab| tab.code == code) else { return menu };
    let saving = tab.saving.is_some();
    let can_save = !saving && !sources.picking_save;
    let (save, save_as) = (owner.clone(), owner.clone());
    let (save_code, save_as_code) = (code.clone(), code.clone());
    menu.label(tab.title()).item(PopupMenuItem::new("Save").disabled(!can_save).on_click(move |_, window, cx| {
        let _ = save.update(cx, |sources, cx| sources.save_tab(&save_code, false, window, cx));
    })).item(PopupMenuItem::new("Save As…").disabled(!can_save).on_click(move |_, window, cx| {
        let _ = save_as.update(cx, |sources, cx| sources.save_tab(&save_as_code, true, window, cx));
    })).separator().item(PopupMenuItem::new("Close Tab").disabled(saving).on_click(move |_, window, cx| {
        let _ = owner.update(cx, |sources, cx| sources.close_tab(&code, window, cx));
    }))
}

impl Sources {
    fn path_bar(&self, busy: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let path = self.path();
        let location = path.as_ref().map(|path| display_path(path.strip_prefix(&self.root).unwrap_or(path)))
            .unwrap_or_else(|| if self.tabs.is_empty() { String::new() } else { "untitled".into() });
        let run = self.runnable(cx);
        let run_caption = run.as_ref().map_or_else(|reason| *reason, |_| "Run saved Bash script");
        let weak = cx.weak_entity();
        let menu = action("source-actions", IconName::Ellipsis, "File actions").dropdown_menu(move |menu, _, _| {
            let (open, save, save_as) = (weak.clone(), weak.clone(), weak.clone());
            menu.item(PopupMenuItem::new("Open File…").on_click(move |_, window, cx| {
                let _ = open.update(cx, |this, cx| this.choose(window, cx));
            })).item(PopupMenuItem::new("Save").disabled(busy).on_click(move |_, window, cx| {
                let _ = save.update(cx, |this, cx| this.save(false, window, cx));
            })).item(PopupMenuItem::new("Save As…").disabled(busy).on_click(move |_, window, cx| {
                let _ = save_as.update(cx, |this, cx| this.save(true, window, cx));
            }))
        });
        h_flex().h(px(44.)).flex_shrink_0().gap_1().px_3()
            .child(div().id("source-path").min_w_0().flex_1().truncate().text_size(px(14.))
                .font_family(cx.theme().mono_font_family.clone()).text_color(cx.theme().muted_foreground)
                .child(location).when_some(path, |path, full| {
                    let full = display_path(&full);
                    path.tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                }))
            .child(action("show-analysis", IconName::Cpu, "Show Analysis")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(SourceAction::ShowAnalysis))))
            .child(action("find-source", IconName::Search, "Find in file").disabled(self.tabs.is_empty())
                .on_click(cx.listener(|this, _, window, cx| {
                    if let Some(tab) = this.tabs.get(this.active) {
                        tab.code.update(cx, |state, cx| {
                            state.focus(window, cx);
                            state.open_search(false, cx);
                        });
                    }
                })))
            .child(action("attach-selection", IconName::ArrowRight, "Attach selection to Agent")
                .disabled(self.tabs.is_empty()).on_click(cx.listener(|this, _, _, cx| this.attach(cx))))
            .child(self.language_server_menu(cx))
            .child(menu)
            .child(Button::new("run-source").ghost().small().h(px(24.)).icon(IconName::Play).label("Run")
                .when(run.is_ok(), |button| button.primary())
                .when(run.is_err(), |button| button.text_color(cx.theme().muted_foreground))
                .tooltip(run_caption).accessibility_label(format!("Run. {run_caption}"))
                .on_click(cx.listener(|this, _, _, cx| this.run(cx))))
    }
}

impl Render for Sources {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tabs.get(self.active);
        let busy = self.picking_save || tab.is_none_or(|tab| tab.saving.is_some());
        let mut panel = v_flex().size_full().min_w_0().track_focus(&self.focus).key_context("SourceEditor")
            .on_action(cx.listener(|this, _: &SaveSource, w, cx| {
                if this.focused_editor_is_composing(w, cx) { cx.propagate() } else { this.save(false, w, cx) }
            }))
            .on_action(cx.listener(|this, _: &OpenSource, w, cx| {
                if this.focused_editor_is_composing(w, cx) { cx.propagate() } else { this.choose(w, cx) }
            }))
            .on_action(cx.listener(|this, _: &NewSource, w, cx| {
                if this.focused_editor_is_composing(w, cx) { cx.propagate() } else { this.new_source(w, cx) }
            }))
            .on_action(cx.listener(|this, _: &CloseSource, w, cx| {
                if this.focused_editor_is_composing(w, cx) { cx.propagate() } else { this.close(w, cx) }
            }))
            .on_action(cx.listener(Self::dispatch_tab_action))
            .child(self.path_bar(busy, cx))
            .when_some(self.language_server.status.as_ref(), |panel, status| {
                panel.child(div().id("source-lsp-status").aria_label(status.clone()).test_support().px_3().text_sm()
                    .text_color(cx.theme().muted_foreground).child(status.clone()))
            })
            .when(!self.status.is_empty(), |panel| {
                panel.child(h_flex().gap_2().px_3().text_sm().flex_wrap()
                    .child(div().id("source-status").aria_label(self.status.clone()).child(self.status.clone())
                        .test_support())
                    .when_some(self.hex_path.clone(), |row, path| {
                        row.child(Button::new("source-open-hex").ghost().small().label("Open in Hex")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.status.clear();
                                this.hex_path = None;
                                this.open_failed = false;
                                this.blocked_run = None;
                                cx.emit(SourceAction::OpenHex(path.clone()));
                                cx.notify();
                            })))
                    }))
            }).when_some(self.blocked_run, |panel, reason| {
                panel.child(div().id("source-run-blocked").px_3().text_sm().child(reason).test_support())
            });
        let Some(tab) = tab else { return panel };
        let mut source_context = tab.keymap.context(tab.keymap_surface, cx);
        if tab.code.read(cx).search_session().open {
            for action in [SearchCommand::FocusSearch, SearchCommand::SelectNextMatch, SearchCommand::SelectPreviousMatch,
                SearchCommand::SelectAllMatches]
            {
                source_context.add(action.context());
            }
        }
        let mut editors = h_flex().flex_1().min_h_0()
            .child(div().relative().flex_1().min_w_0().h_full().pl(px(28.)).key_context(source_context)
                .when(tab.keymap.blocks_native_mutations(), |leaf| self.guard_native_editor_mutations(leaf, &tab.code, cx))
                .capture_key_down(cx.listener(Self::capture_editor_key))
                .on_action(cx.listener(|this, binding: &EditorBinding, window, cx| {
                    this.dispatch_editor_binding(binding, false, window, cx);
                }))
                .on_action(cx.listener(Self::buffer_search_action))
                .on_action(cx.listener(Self::buffer_match_action))
                .child(code_view(&tab.code, false, self.preferences, cx))
                .when(tab.keymap.blocks_native_mutations(), |leaf| {
                    leaf.child(guard_platform_input(&tab.code, tab.block_platform_input.clone()))
                }));
        if let Some((disk, comparison)) = &tab.conflict {
            panel = panel.child(h_flex().flex_wrap().gap_1().px_3().text_sm()
                .child(format!("Changed on disk · {}", display_path(&disk.path)))
                .child(Button::new("disk").small().label("Use disk version").disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.use_disk(window, cx))))
                .child(Button::new("mine").small().label("Replace shown version").disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.replace(window, cx)))));
            editors = editors.child(div().flex_1().min_w_0().h_full().border_l_1().border_color(cx.theme().border)
                .key_context(editor_context("SourceComparison", cx))
                .on_action(cx.listener(|this, binding: &EditorBinding, window, cx| {
                    this.dispatch_editor_binding(binding, true, window, cx);
                }))
                .child(code_view(comparison, true, self.preferences, cx)));
        }
        panel.child(editors)
    }
}

impl Sources {
    fn language_server_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let target = cx.weak_entity();
        action("source-language-server", IconName::Settings, "Language server").dropdown_menu(move |mut menu, window, cx| {
            let Some(source) = target.upgrade() else { return menu };
            let sources = source.read(cx);
            let comparison = sources.comparison_focused(window, cx);
            for command in LanguageServerCommand::ALL {
                let enabled = !comparison && sources.language_server_command_enabled(command, cx);
                let source = target.clone();
                menu = menu.item(PopupMenuItem::new(command.label()).disabled(!enabled).on_click(move |_, window, cx| {
                    let _ = source.update(cx, |sources, cx| sources.language_server_command(command, window, cx));
                }));
            }
            menu
        })
    }
}

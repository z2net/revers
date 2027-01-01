use std::ops::Range;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::diff::{Diff, DiffSide};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;

use crate::workspace::keymap_actions::{ToggleGitFocus, git as keys};

use super::*;

impl Render for GitPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = match &self.status {
            Status::Idle => "Refresh to read Git changes",
            Status::Loading => "Reading Git changes…",
            Status::NoRepository => "No Git working tree for this folder",
            Status::Ready(rows) if rows.is_empty() => "No Git changes",
            Status::Failed(error) => error,
            Status::Ready(_) => "",
        };
        let rows = match &self.status {
            Status::Ready(rows) => rows.len(),
            _ => 0,
        };
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let mut context = KeyContext::default();
        context.add("GitPanel");
        if rows > 0 {
            context.add("ChangesList");
            for command in [MenuCommand::SelectNext, MenuCommand::SelectPrevious, MenuCommand::SelectFirst,
                MenuCommand::SelectLast, MenuCommand::Cancel]
            {
                context.add(command.context());
            }
            if self.source_available() {
                context.add(MenuCommand::Confirm.context());
            }
        }
        v_flex().size_full().min_w_0().min_h_0()
            .child(h_flex().gap_2().px_2().py_1().border_b_1().border_color(border)
                .child(div().flex_1().min_w_0().truncate().text_sm().text_color(muted)
                    .child(revers_views::display_path(&self.root)))
                .child(Button::new("refresh-git-changes").small().ghost().label("Refresh")
                    .disabled(matches!(self.status, Status::Loading))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))))
            .when(!label.is_empty(), |panel| {
                panel.child(div().px_2().py_2().text_sm().text_color(muted).child(label.to_owned()))
            })
            .when(rows > 0, |panel| panel.child(h_flex().flex_1().min_h_0().min_w_0()
                .child(v_flex().w(px(240.)).h_full().flex_shrink_0().min_h_0().border_r_1().border_color(border)
                    .child(uniform_list("git-change-list", rows, cx.processor(GitPanel::render_rows))
                        .track_scroll(&self.scroll).flex_1().min_h_0()))
                .child(self.render_preview(cx))))
            .track_focus(&self.focus).key_context(context)
            .on_action(cx.listener(|panel, command: &MenuCommand, window, cx| panel.list_action(*command, window, cx)))
            .on_action(cx.listener(|panel, _: &keys::NextEntry, window, cx| {
                panel.list_action(MenuCommand::SelectNext, window, cx);
            }))
            .on_action(cx.listener(|panel, _: &keys::PreviousEntry, window, cx| {
                panel.list_action(MenuCommand::SelectPrevious, window, cx);
            }))
            .on_action(cx.listener(|panel, _: &keys::FirstEntry, window, cx| {
                panel.list_action(MenuCommand::SelectFirst, window, cx);
            }))
            .on_action(cx.listener(|panel, _: &keys::LastEntry, window, cx| {
                panel.list_action(MenuCommand::SelectLast, window, cx);
            }))
    }
}

impl GitPanel {
    fn list_action(&mut self, command: MenuCommand, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) || !matches!(&self.status, Status::Ready(rows) if !rows.is_empty()) {
            cx.propagate();
            return;
        }
        match command {
            MenuCommand::SelectNext | MenuCommand::SelectPrevious | MenuCommand::SelectFirst | MenuCommand::SelectLast => {
                self.move_selection(command, cx);
            }
            MenuCommand::Confirm if self.source_available() => self.open_source(None, cx),
            MenuCommand::Cancel => window.dispatch_action(Box::new(ToggleGitFocus), cx),
            _ => cx.propagate(),
        }
    }

    fn render_rows(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Status::Ready(rows) = &self.status else { return Vec::new() };
        let revision = self.revision;
        range.filter_map(|index| match rows.get(index)? {
            Row::Header(group) => Some(div().flex().items_center().h(px(26.)).px_2().text_sm()
                .font_weight(FontWeight::MEDIUM).child(group.label()).into_any_element()),
            Row::Change(change) => {
                let change = change.clone();
                let selected = self.selected.as_ref() == Some(&change.key);
                let label = change.label();
                let summary = format!("{} · {}", label, change.status());
                Some(div().id(("git-change-row", index))
                    .tooltip(move |window, cx| Tooltip::new(summary.clone()).build(window, cx))
                    .child(ListItem::new(("git-change", index)).h(px(26.)).w_full().rounded_none().py_0().px_2()
                        .selected(selected)
                        .accessibility_label(format!("{}: {}", change.status(), label))
                        .child(h_flex().gap_2().w_full().min_w_0()
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            .child(div().flex_shrink_0().text_xs().text_color(cx.theme().muted_foreground)
                                .child(change.status())))
                        .on_click(cx.listener(move |panel, _, window, cx| {
                            if panel.revision == revision {
                                panel.focus.focus(window, cx);
                                panel.select(change.clone(), cx);
                            }
                        }))).into_any_element())
            }
        }).collect()
    }

    fn render_preview(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let source = match &self.preview {
            Preview::Text { source, .. } | Preview::Detail { source, .. } => source.as_ref(),
            _ => None,
        };
        let revision = self.revision;
        let preview_revision = self.preview_revision;
        let panel = v_flex().flex_1().h_full().min_w_0().min_h_0()
            .when(source.is_some(), |panel| panel.child(h_flex().justify_end().px_2().py_1()
                .border_b_1().border_color(border)
                .child(Button::new("open-git-source").small().ghost().label("Open Source")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.revision == revision && this.preview_revision == preview_revision {
                            this.open_source(None, cx);
                        }
                    })))));
        match &self.preview {
            Preview::Text { state, source } => {
                let panel_entity = cx.weak_entity();
                let diff = Diff::new(state).line_number(true).when(source.is_some(), |diff| {
                    diff.on_line_click(move |position, _, _, cx| {
                        if position.side() != DiffSide::Modified { return }
                        let _ = panel_entity.update(cx, |this, cx| {
                            if this.revision == revision && this.preview_revision == preview_revision {
                                this.open_source(Some((position.side(), position.line())), cx);
                            }
                        });
                    })
                });
                panel.child(div().flex_1().min_h_0().min_w_0().child(diff))
            }
            preview => {
                let text = match preview {
                    Preview::None => "Select a file to see its diff.",
                    Preview::Loading => "Reading diff…",
                    Preview::Detail { message, .. } => message,
                    Preview::Text { .. } => unreachable!(),
                };
                panel.child(div().px_2().py_2().text_sm().text_color(muted).child(text.to_owned()))
            }
        }
    }
}

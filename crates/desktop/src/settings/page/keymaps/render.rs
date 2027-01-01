use std::ops::Range;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::editor::keymap::ClipboardPolicy;
use crate::keymaps::catalog::{BindingIntent, SourceId, TargetOs, VERSION, ZedBase};
use crate::keymaps::install::BindingDisposition;
use crate::keymaps::inventory::{InventoryRow, RowDisposition};
use crate::keymaps::source::SourceKind;
use crate::workspace::keymap_actions::{SearchCommand, workbench};
use super::{BindingFilter, KeymapsPage, OpenInput};

impl Render for KeymapsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let width = window.viewport_size().width;
        let running = cx.try_global::<crate::keymaps::ActiveProfile>();
        let active = running.and_then(|profile| profile.label.as_deref()).unwrap_or("Revers defaults");
        let origin = match &self.bundle.kind {
            Some(SourceKind::Official { revision }) => format!("Zed {VERSION} · {revision}"),
            Some(SourceKind::Local) => "Local Zed sources · revision not verified".into(),
            None => "No Zed sources selected".into(),
        };
        let inspected = self.inspected.and_then(|index| self.inventory.rows.get(index));
        let source_summary = self.source.and_then(|source| self.inventory.sources.iter().find(|row| row.id == source));
        let previous = self.observed.as_ref().is_some_and(|profiles| profiles.has_previous);
        let has_active = self.observed.as_ref().is_some_and(|profiles| profiles.active.is_some());
        let unsupported = self.unsupported();
        let custom_modal_profile = self.custom_modal_profile();
        let clipboard = match self.bundle.editor_clipboard() {
            ClipboardPolicy::Always => "always",
            ClipboardPolicy::Never => "never",
            ClipboardPolicy::OnYank => "on yank",
        };
        let mut context = KeyContext::default();
        context.add("KeymapSettings");
        context.add(SearchCommand::FocusSearch.context());
        v_flex().id("keyboard-profiles").min_h_0().h(window.viewport_size().height / 1.5).gap_2()
            .key_context(context)
            .on_action(cx.listener(|this, action: &SearchCommand, window, cx| {
                if *action == SearchCommand::FocusSearch && !workbench::input_is_composing(window, cx) {
                    this.search.update(cx, |input, cx| input.focus(window, cx));
                } else {
                    cx.propagate();
                }
            }))
            .child(div().text_sm().text_color(muted).child(format!("Active profile: {active}")))
            .when_some(running.and_then(|profile| profile.startup_error.as_ref()), |view, error| view
                .child(div().text_sm().child(format!("Saved profile needs review: {error}"))))
            .child(h_flex().flex_shrink_0().gap_2().flex_wrap()
                .child(Button::new("get-zed-keymaps").small().label(format!("Get Zed {VERSION} Keymaps"))
                    .disabled(self.busy).on_click(cx.listener(|this, _, window, cx| this.fetch_official(false, window, cx))))
                .when(self.damaged_official_cache, |bar| bar.child(Button::new("replace-official-keymap-cache").small()
                    .label("Download Official Keymaps Again").disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.fetch_official(true, window, cx)))))
                .child(Button::new("choose-local-keymaps").small().ghost().label("Choose Local Keymaps…")
                    .disabled(self.busy).on_click(cx.listener(|this, _, window, cx| this.choose(OpenInput::Directory, window, cx))))
                .child(Button::new("choose-keymap-settings").small().ghost().label("Choose settings.json…")
                    .disabled(self.busy).on_click(cx.listener(|this, _, window, cx| this.choose(OpenInput::Settings, window, cx))))
                .child(Button::new("choose-user-keymap").small().ghost().label("Choose keymap.json…")
                    .disabled(self.busy).on_click(cx.listener(|this, _, window, cx| this.choose(OpenInput::Keymap, window, cx))))
                .when(self.network_cancel.is_some(), |bar| bar.child(Button::new("cancel-keymap-download").small()
                    .label("Cancel Download").on_click(cx.listener(|this, _, _, cx| this.cancel_import(cx))))))
            .child(h_flex().flex_shrink_0().gap_2().flex_wrap().child(self.os_picker(cx)).child(self.base_picker(cx))
                .child(self.mode_picker(cx))
                .child(Checkbox::new("include-revers-keymap-defaults").label("Keep Revers shortcuts").disabled(self.busy)
                    .checked(self.choice.include_revers_defaults).on_change(cx.listener(|this, checked, window, cx| {
                        this.choice.include_revers_defaults = *checked;
                        this.rebuild(window, cx);
                    })))
                .when(self.bundle.user_keymap.is_some(), |bar| bar.child(Button::new("remove-user-keymap").small().ghost()
                    .label("Remove User Keymap").disabled(self.busy).on_click(cx.listener(|this, _, window, cx| {
                        this.bundle.user_keymap = None;
                        this.rebuild(window, cx);
                    })))))
            .child(h_flex().flex_shrink_0().gap_2().flex_wrap()
                .child(div().min_w_0().truncate().text_sm().text_color(muted).child(origin))
                .when(matches!(self.bundle.kind, Some(SourceKind::Official { .. })), |line| line
                    .child(Button::new("official-keymap-source").small().ghost().label("Zed source and GPL license")
                        .on_click(|_, _, cx| cx.open_url(concat!(
                            "https://github.com/zed-industries/zed/blob/",
                            "3b41dc26161f439597e42a189131869c46775d8c/LICENSE-GPL"))))))
            .when(self.choice.vim && self.choice.helix, |view| view
                .child(div().text_sm().child("Helix takes precedence. The shared Vim keymap is loaded once.")))
            .when(custom_modal_profile, |view| view.child(div().text_sm().child(
                "This Vim or Helix profile uses your own mode keys. If your keymap cannot enter Insert mode, \
                typing in Source may stop working. To recover, use Workspace menu → View → Settings, \
                then Keyboard Shortcuts → Manage → Restore Revers Defaults.")))
            .when(self.choice.vim || self.choice.helix || self.bundle.settings.is_some(), |view| view
                .child(div().text_sm().text_color(muted).child(format!("Vim / Helix system clipboard: {clipboard}"))))
            .when(self.choice.os != TargetOs::host(), |view| view
                .child(div().text_sm().child("Preview only. Choose this computer’s platform to apply a profile.")))
            .when(self.busy, |view| view.child(div().text_sm().text_color(muted).child("Preparing keyboard profiles…")))
            .child(h_flex().gap_2().flex_shrink_0().child(div().flex_1().min_w_0()
                .child(Input::new(&self.search).small().aria_label("Find keybindings")))
                .child(self.source_picker(cx)).child(self.status_picker(cx)))
            .when_some(source_summary, |view, source| view.child(div().text_sm().text_color(muted).child(
                source.issue.clone().unwrap_or_else(|| format!("{} entries", source.entries)))))
            .child(h_flex().min_h_0().min_w_0().flex_1().gap_3()
                .child(v_flex().min_h_0().min_w_0().flex_1()
                    .when(self.visible.is_empty(), |list| list.child(div().text_sm().text_color(muted)
                        .child("No bindings match this view.")))
                    .when(!self.visible.is_empty(), |list| list.child(uniform_list("keyboard-profile-results",
                        self.visible.len(), cx.processor(Self::render_rows)).min_h_0().flex_1())))
                .when_some(inspected, |view, row| view.child(self.render_detail(row, width, cx))))
            .child(div().text_xs().text_color(muted).child(format!("{} entries · {} unavailable in this profile",
                self.inventory.rows.len(), unsupported + self.inventory.rows.iter().filter(|row| {
                    matches!(row.disposition, RowDisposition::Invalid(_))
                }).count())))
            .when_some(self.status.as_ref(), |view, status| view.child(div().text_sm().child(status.clone())))
            .when_some(self.inventory.blocking_source(), |view, source| view.child(div().text_sm().child(
                format!("Cannot apply {}: {}", source.id.path(), source.issue.as_deref().unwrap_or("no usable bindings")))))
            .when(self.is_partial() && self.inventory.blocking_source().is_none() && self.choice.os == TargetOs::host(), |view| view.child(
                Checkbox::new("accept-partial-keymap").label(if custom_modal_profile {
                    "Apply supported bindings without bundled mode keys"
                } else { "Apply only supported bindings" }).checked(self.partial)
                    .disabled(self.busy).on_change(cx.listener(|this, checked, _, cx| {
                        this.partial = *checked;
                        cx.notify();
                    }))))
            .child(h_flex().flex_shrink_0().gap_2().flex_wrap().pt_2().border_t_1().border_color(theme.border)
                .child(Button::new("apply-keyboard-profile").primary().small().label("Apply Profile")
                    .disabled(!self.can_apply()).on_click(cx.listener(|this, _, window, cx| this.apply_draft(window, cx))))
                .child(Button::new("restore-previous-keymap").small().ghost().label("Restore Previous")
                    .disabled(self.busy || !previous).on_click(cx.listener(|this, _, window, cx| this.restore(true, window, cx))))
                .child(Button::new("restore-revers-keymap").small().ghost().label("Restore Revers Defaults")
                    .disabled(self.busy || !has_active).on_click(cx.listener(|this, _, window, cx| this.restore(false, window, cx))))
                .child(Button::new("reload-keymap-profiles").small().ghost().label("Reload")
                    .disabled(self.busy || self.store.is_none()).on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))))
                .child(Button::new("close-keyboard-profiles").small().ghost().label("Close")
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.network_cancel.is_some() { this.cancel_import(cx) }
                        window.close_dialog(cx);
                    }))))
    }
}

impl KeymapsPage {
    fn os_picker(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.weak_entity();
        Button::new("keymap-platform").small().ghost().label(self.choice.os.label()).disabled(self.busy)
            .dropdown_menu(move |menu, _, _| TargetOs::ALL.into_iter().fold(menu, |menu, os| {
                let entity = entity.clone();
                menu.item(PopupMenuItem::new(os.label()).on_click(move |_, window, cx| {
                    let _ = entity.update(cx, |this, cx| { this.choice.os = os; this.rebuild(window, cx); });
                }))
            }))
    }

    fn base_picker(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.weak_entity();
        Button::new("keymap-base").small().ghost().label(format!("Base: {}", self.choice.base.label())).disabled(self.busy)
            .dropdown_menu(move |menu, _, _| ZedBase::ALL.into_iter().fold(menu, |menu, base| {
                let entity = entity.clone();
                menu.item(PopupMenuItem::new(base.label()).on_click(move |_, window, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.choice.base = base;
                        this.choice.include_revers_defaults = base != ZedBase::None;
                        this.rebuild(window, cx);
                    });
                }))
            }))
    }

    fn mode_picker(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.weak_entity();
        let mode = if self.choice.helix { "Helix" } else if self.choice.vim { "Vim" }
            else if self.choice.base == ZedBase::Emacs { "Emacs" } else { "Default" };
        Button::new("keymap-mode").small().ghost().label(format!("Mode: {mode}")).disabled(self.busy)
            .dropdown_menu(move |menu, _, _| [("Base Mode", false, false), ("Vim", true, false), ("Helix", false, true)]
                .into_iter().fold(menu, |menu, (label, vim, helix)| {
                    let entity = entity.clone();
                    menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            this.choice.vim = vim;
                            this.choice.helix = helix;
                            this.rebuild(window, cx);
                        });
                    }))
                }))
    }

    fn source_picker(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.weak_entity();
        let sources: Vec<_> = self.inventory.sources.iter().map(|source| source.id).collect();
        let label = self.source.map(SourceId::path).unwrap_or("All sources");
        Button::new("filter-keymap-source").small().ghost().label(label).dropdown_menu(move |menu, _, _| {
            std::iter::once(None).chain(sources.iter().copied().map(Some)).fold(menu, |menu, source| {
                let entity = entity.clone();
                menu.item(PopupMenuItem::new(source.map(SourceId::path).unwrap_or("All sources"))
                    .on_click(move |_, _, cx| {
                        let _ = entity.update(cx, |this, cx| { this.source = source; this.filter(cx); });
                    }))
            })
        })
    }

    fn status_picker(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.weak_entity();
        let label = self.disposition_filter.map_or("All statuses", BindingFilter::label);
        Button::new("filter-keymap-status").small().ghost().label(label).dropdown_menu(move |menu, _, _| {
            std::iter::once(None).chain(BindingFilter::ALL.into_iter().map(Some)).fold(menu, |menu, filter| {
                let entity = entity.clone();
                menu.item(PopupMenuItem::new(filter.map_or("All statuses", BindingFilter::label)).on_click(move |_, _, cx| {
                    let _ = entity.update(cx, |this, cx| { this.disposition_filter = filter; this.filter(cx); });
                }))
            })
        })
    }

    fn render_rows(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range.filter_map(|index| {
            let index = *self.visible.get(index)?;
            let row = self.inventory.rows.get(index)?;
            let disposition = self.disposition(row);
            Some(ListItem::new(("keyboard-binding", index)).h(px(28.)).min_w_0().selected(self.inspected == Some(index))
                .accessibility_label(format!("{} · {} · {disposition}", row.keys, action_name(row)))
                .child(h_flex().gap_2().w_full().min_w_0()
                    .child(div().w(px(100.)).flex_shrink_0().truncate().child(row.keys.clone()))
                    .child(div().min_w_0().flex_1().truncate().child(action_name(row).to_owned()))
                    .child(div().max_w(px(144.)).truncate().text_xs().text_color(cx.theme().muted_foreground)
                        .child(disposition)))
                .on_click(cx.listener(move |this, _, _, cx| { this.inspected = Some(index); cx.notify(); }))
                .into_any_element())
        }).collect()
    }

    fn render_detail(&self, row: &InventoryRow, width: Pixels, cx: &Context<Self>) -> impl IntoElement {
        let argument = match row.candidate.as_ref().map(|candidate| &candidate.intent) {
            Some(BindingIntent::Bind(action) | BindingIntent::Unbind(action)) => action.argument.as_ref().map(ToString::to_string),
            _ => None,
        };
        let outcome = self.outcome(row);
        let canonical = outcome.and_then(|outcome| outcome.canonical);
        let alternate = outcome.and_then(|outcome| outcome.alternate_target);
        let scope = outcome.and_then(|outcome| outcome.scope);
        let keys = outcome.and_then(|outcome| self.prepared.as_ref()?.keystrokes(outcome)).map(|keys| {
            let os = cx.platform_info().os;
            keys.iter().map(|key| key.display(os).to_string()).collect::<Vec<_>>().join(" ")
        });
        div().id("keymap-binding-detail").w((width / 3.).min(px(300.))).min_h_0().flex_shrink_0()
            .pl_2().border_l_1().border_color(cx.theme().border).overflow_y_scrollbar().child(v_flex().gap_2()
                .child(div().font_semibold().child(action_name(row).to_owned()))
                .child(format!("{}:{}:{}", row.origin.source.path(), row.line, row.column))
                .child(self.disposition(row))
                .when_some(row.layer, |detail, layer| detail.child(format!("Profile layer: {}", layer + 1)))
                .when_some(canonical, |detail, canonical| detail.child(format!("Revers action: {canonical}")))
                .when_some(alternate, |detail, target| detail.child(format!("Additional unbind target: {target}")))
                .when_some(scope, |detail, scope| detail.child(format!("Owner: {}", scope.label())))
                .when_some(keys, |detail, keys| detail.child(format!("Prepared keys: {keys}")))
                .when_some(row.context.as_ref(), |detail, context| detail.child(format!("Context: {context}")))
                .when_some(argument, |detail, argument| detail.child(format!("Argument: {argument}"))))
    }

    pub(super) fn disposition(&self, row: &InventoryRow) -> String {
        match &row.disposition {
            RowDisposition::Invalid(message) => message.to_string(),
            RowDisposition::Inactive(reason) => (*reason).into(),
            RowDisposition::Ready => match self.outcome(row).map(|row| &row.outcome) {
                Some(BindingDisposition::Bound { confirmation: true }) => "Prepared · confirmation required".into(),
                Some(BindingDisposition::Bound { confirmation: false }) => "Prepared for its context".into(),
                Some(BindingDisposition::Null) => "Prepared null override".into(),
                Some(BindingDisposition::Unbind) => "Prepared action unbind".into(),
                Some(BindingDisposition::Unsupported(reason)) => reason.to_string(),
                None => "Preview only".into(),
            },
        }
    }
}

pub(super) fn action_name(row: &InventoryRow) -> &str {
    match row.candidate.as_ref().map(|candidate| &candidate.intent) {
        Some(BindingIntent::Bind(action) | BindingIntent::Unbind(action)) => &action.name,
        Some(BindingIntent::Null) => "No action",
        None => "Invalid entry",
    }
}

use std::{cell::Cell, rc::Rc};

use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_environments::{Capabilities, EnvironmentError, LaunchKind, ProfileSource, probe};

use crate::settings::{EnvironmentChange, WINDOWS_PSE_NAME, windows_pse_review};

use super::{EnvironmentsPage, profile_details};

#[derive(Default)]
pub(super) struct WindowsPseCard {
    task: Option<Task<()>>,
    result: Option<Result<Capabilities, EnvironmentError>>,
}

impl EnvironmentsPage {
    fn check_windows_pse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.windows_pse.task.is_some() || self.review.is_some() {
            return;
        }
        self.windows_pse.result = None;
        let check = cx.background_spawn(async { probe(&windows_pse_review()?.trust()?) });
        self.windows_pse.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = check.await;
            let _ = this.update_in(cx, |page, _, cx| {
                page.windows_pse.task = None;
                page.windows_pse.result = Some(result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn review_windows_pse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() || self.review.is_some() || !self.settings.read(cx).can_write()
            || window.active_dialog(cx).is_some()
        {
            return;
        }
        let profile = match windows_pse_review().and_then(|review| review.trust()) {
            Ok(profile) => profile,
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        self.error = None;
        let page = cx.weak_entity();
        let cancel_focus = self.cancel_focus.clone();
        let id = Rc::new(Cell::new(None::<DialogId>));
        let dialog_id = id.clone();
        let dialog = window.open_dialog(cx, move |dialog, _, cx| {
            let cancel_id = dialog_id.clone();
            let submit_id = dialog_id.clone();
            let page = page.clone();
            let trust = profile.trust_stamp().clone();
            dialog.title("Enable Windows PSE").close_button(false).overlay_closable(false)
                .child(profile_details(profile.summary(), cx))
                .child(Label::new("Use Windows process isolation for console programs (.exe)."))
                .footer(h_flex().gap_2().flex_wrap()
                    .child(Button::new("cancel-environment-review").small().label("Cancel").track_focus(&cancel_focus)
                        .on_click(move |_, window, cx| {
                            if let Some(id) = cancel_id.get().filter(|&id| window.active_dialog(cx) == Some(id)) {
                                window.close_dialog_by_id(id, cx);
                            }
                        }))
                    .child(Button::new("confirm-environment-review").small().label("Enable Windows PSE")
                        .on_click(move |_, window, cx| {
                            if let Some(id) = submit_id.get().filter(|&id| window.active_dialog(cx) == Some(id)) {
                                window.close_dialog_by_id(id, cx);
                                let _ = page.update(cx, |page, cx| {
                                    page.submit(EnvironmentChange::EnableWindowsPse { trust: trust.clone() }, cx);
                                });
                            }
                        })))
        });
        id.set(Some(dialog));
        self.focus_cancel(window);
        cx.notify();
    }

    pub(super) fn windows_pse_card(&self, mutable: bool, cx: &Context<Self>) -> AnyElement {
        let review = windows_pse_review();
        let settings = self.settings.read(cx).environments();
        let opted_in = settings.is_some_and(|registry| registry.has_windows_pse_opt_in());
        let enabled = settings.is_some_and(|registry| registry.windows_pse_enabled());
        let (status, error) = match (&review, &self.windows_pse.task, &self.windows_pse.result) {
            (Err(error), _, _) => ("Unavailable", Some(error.to_string())),
            (_, Some(_), _) => ("Checking…", None),
            (_, None, None) => ("Not checked", None),
            (_, None, Some(Ok(capabilities))) if capabilities.supports(LaunchKind::Run, false) => {
                ("Available for console Run", None)
            }
            (_, None, Some(Ok(_))) => ("Unavailable", Some("Windows PSE cannot run console programs here.".into())),
            (_, None, Some(Err(error))) => ("Unavailable", Some(error.to_string())),
        };
        v_flex().id("windows-pse-card").w_full().gap_2().p_3().rounded_md().border_1().border_color(cx.theme().border)
            .child(Label::new(WINDOWS_PSE_NAME).text_lg())
            .child(Label::new("Built-in · Windows · Strict offline").text_color(cx.theme().muted_foreground))
            .child(Label::new("Runs console programs (.exe) in an isolated process on this Windows host."))
            .when_some(review.as_ref().ok(), |card, review| {
                if let ProfileSource::WindowsPse { sdk_version, routing_disabled } = &review.summary().source {
                    return card.child(Label::new(format!("MXC SDK {sdk_version}{}",
                        if *routing_disabled { " · MXC routing disabled" } else { "" }))
                        .text_color(cx.theme().muted_foreground));
                }
                card
            })
            .child(Label::new(status))
            .when_some(error, |card, error| card.child(Alert::error("windows-pse-availability-error", error)))
            .when(opted_in && !enabled && review.is_ok(), |card| {
                card.child(Label::new("Enable Windows PSE again to use the current profile."))
            })
            .child(h_flex().gap_2().flex_wrap()
                .child(Button::new("check-windows-pse").small().label("Check availability")
                    .disabled(review.is_err() || self.windows_pse.task.is_some() || self.review.is_some())
                    .on_click(cx.listener(|page, _, window, cx| page.check_windows_pse(window, cx))))
                .when(!enabled, |row| row.child(Button::new("enable-windows-pse").small().label("Enable…")
                    .disabled(!mutable || self.review.is_some() || review.is_err())
                    .on_click(cx.listener(|page, _, window, cx| page.review_windows_pse(window, cx)))))
                .when(opted_in, |row| row.child(Button::new("disable-windows-pse").small().ghost().label("Disable")
                    .disabled(!mutable || self.review.is_some())
                    .on_click(cx.listener(|page, _, _, cx| page.submit(EnvironmentChange::DisableWindowsPse, cx))))))
            .into_any_element()
    }
}

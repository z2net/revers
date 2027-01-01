mod windows_pse;

use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_environments::{BackendKind, GuestKind, ProfileReview, ProfileSummary};
use serde_json::Value;

use crate::settings::{EnvironmentChange, EnvironmentMode, EnvironmentProfile, SettingsChange, SettingsStatus,
    WINDOWS_PSE_NAME, WorkspaceSettings, read_environment_profile};
use self::windows_pse::WindowsPseCard;

enum Review {
    Trust { declaration: String, review: Box<ProfileReview>, expected: Option<Value> },
    Remove { name: String, expected: Value },
}

pub(super) struct EnvironmentsPage {
    settings: Entity<WorkspaceSettings>,
    focus: FocusHandle,
    cancel_focus: FocusHandle,
    review: Option<Review>,
    task: Option<Task<()>>,
    windows_pse: WindowsPseCard,
    error: Option<String>,
    _observe: Subscription,
}

impl Focusable for EnvironmentsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EnvironmentsPage {
    pub(super) fn new(settings: Entity<WorkspaceSettings>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&settings, |_, _, cx| cx.notify());
        Self { settings, focus: cx.focus_handle(), cancel_focus: cx.focus_handle(), review: None, task: None,
            windows_pse: WindowsPseCard::default(), error: None, _observe: observe }
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() || !self.settings.read(cx).can_write() {
            return;
        }
        self.error = None;
        self.review = None;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false, prompt: Some("Choose an environment profile JSON".into()),
        });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(path) => cx.background_spawn(async move { read_environment_profile(&path) }).await.map(Some),
                    None => Ok(None),
                },
                Ok(Err(error)) => Err(error),
                _ => Ok(None),
            };
            let _ = this.update_in(cx, |page, window, cx| page.finish_review(result, None, window, cx));
        }));
        cx.notify();
    }

    fn review_saved(&mut self, name: String, value: Value, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        self.error = None;
        let saved = value.clone();
        let read = cx.background_spawn(async move { EnvironmentProfile::review(saved).map(Some) });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |page, window, cx| page.finish_review(result, Some((name, value)), window, cx));
        }));
        cx.notify();
    }

    fn finish_review(
        &mut self, result: anyhow::Result<Option<(String, ProfileReview)>>, previous: Option<(String, Value)>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        self.task = None;
        match result {
            Ok(Some((declaration, review))) => {
                let name = &review.summary().name;
                let expected = match previous {
                    Some((old_name, value)) if old_name == *name => Some(value),
                    Some(_) => {
                        self.error = Some("The profile name does not match its stored registration.".into());
                        cx.notify();
                        return;
                    }
                    None => self.settings.read(cx).environments().and_then(|registry| registry.profiles().get(name)).cloned(),
                };
                self.review = Some(Review::Trust { declaration, review: Box::new(review), expected });
                self.focus_cancel(window);
            }
            Ok(None) => {}
            Err(error) => self.error = Some(format!("Cannot review profile: {error:#}")),
        }
        cx.notify();
    }

    fn focus_cancel(&self, window: &mut Window) {
        let focus = self.cancel_focus.clone();
        window.on_next_frame(move |window, cx| {
            if focus.is_rendered(window) {
                focus.focus(window, cx);
            }
        });
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() || !self.settings.read(cx).can_write() {
            return;
        }
        match self.review.take() {
            Some(Review::Trust { declaration, review, expected }) => {
                let name = review.summary().name.clone();
                let trust = cx.background_spawn(async move { EnvironmentProfile::trust(declaration, *review) });
                self.task = Some(cx.spawn_in(window, async move |this, cx| {
                    let result = trust.await;
                    let _ = this.update_in(cx, |page, _, cx| {
                        page.task = None;
                        match result {
                            Ok(profile) => page.submit(EnvironmentChange::Install { name, profile, expected }, cx),
                            Err(error) => page.error = Some(format!("Cannot trust profile: {error:#}")),
                        }
                        cx.notify();
                    });
                }));
            }
            Some(Review::Remove { name, expected }) => self.submit(EnvironmentChange::Remove { name, expected }, cx),
            None => {}
        }
        cx.notify();
    }

    fn submit(&mut self, change: EnvironmentChange, cx: &mut Context<Self>) {
        self.error = None;
        if !self.settings.update(cx, |settings, cx| settings.submit(SettingsChange::Environment(change), cx)) {
            self.error = Some("Settings are busy or must be reloaded. Try the action again.".into());
        }
        cx.notify();
    }

    fn destination(&self, mode: EnvironmentMode, cx: &Context<Self>) -> AnyElement {
        let settings = self.settings.read(cx);
        let label = match mode { EnvironmentMode::Run => "Run destination", EnvironmentMode::Debug => "Debug destination" };
        let Some(registry) = settings.environments() else { return Label::new(format!("{label}: Unavailable")).into_any_element() };
        let selected = registry.selection(mode);
        let can_select_pse = matches!(mode, EnvironmentMode::Run) && registry.windows_pse_enabled();
        let current = if registry.windows_pse_selected(mode) {
            if can_select_pse { WINDOWS_PSE_NAME.into() } else { format!("{WINDOWS_PSE_NAME} (Unavailable)") }
        } else {
            match selected {
                Some(name) if !registry.profiles().contains_key(name) => format!("{name} (Unavailable)"),
                Some(name) => external_profile_label(name),
                None => "Local (host)".into(),
            }
        };
        let profiles: Vec<_> = registry.profiles().keys().cloned().collect();
        let page = cx.weak_entity();
        h_flex().gap_2().flex_wrap().child(Label::new(label)).child(Button::new(label).small().label(current)
            .disabled(self.task.is_some() || self.review.is_some() || !settings.can_write()).dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let target = page.clone();
                let mut menu = menu.item(PopupMenuItem::new("Local (host)").on_click(move |_, _, cx| {
                    let _ = target.update(cx, |page, cx| page.submit(EnvironmentChange::Select { mode, name: None }, cx));
                }));
                if can_select_pse {
                    let target = page.clone();
                    menu = menu.item(PopupMenuItem::new(WINDOWS_PSE_NAME).on_click(move |_, _, cx| {
                        let _ = target.update(cx, |page, cx| page.submit(EnvironmentChange::SelectWindowsPse, cx));
                    }));
                }
                profiles.iter().fold(menu, |menu, name| {
                    let target = page.clone();
                    let label = external_profile_label(name);
                    let name = name.clone();
                    menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let _ = target.update(cx, |page, cx| {
                            page.submit(EnvironmentChange::Select { mode, name: Some(name.clone()) }, cx);
                        });
                    }))
                })
            })).into_any_element()
    }
}

impl Render for EnvironmentsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.settings.read(cx);
        let mutable = settings.can_write() && settings.environments().is_some() && self.task.is_none();
        let error = self.error.as_ref().or_else(|| {
            if let SettingsStatus::Error(error) = settings.status() { Some(error) } else { None }
        }).cloned();
        let page = v_flex().id("environment-profiles").track_focus(&self.focus).flex_1().min_h_0().gap_3()
            .overflow_y_scrollbar()
            .child(h_flex().gap_2().flex_wrap()
                .child(Button::new("add-environment-profile").small().label("Add Profile…")
                    .disabled(!mutable).on_click(cx.listener(|page, _, window, cx| page.pick(window, cx))))
                .child(Button::new("environment-setup-guide").small().ghost().label("Open setup guide").on_click(|_, _, cx| {
                    cx.open_url("https://github.com/z2net/revers/blob/main/docs/environments.md");
                })))
            .child(Label::new("Import a JSON profile for an installed environment.").text_color(cx.theme().muted_foreground))
            .child(self.destination(EnvironmentMode::Run, cx))
            .child(self.destination(EnvironmentMode::Debug, cx))
            .when_some(error, |page, error| page.child(Alert::error("profile-error", error)))
            .when(settings.environments().is_none(), |page| {
                page.child(Alert::error("profile-format", "The saved environment settings have an unsupported format."))
            })
            .when(self.task.is_some(), |page| page.child(Label::new("Checking profile…")))
            .when(matches!(settings.status(), SettingsStatus::Saving), |page| page.child(Label::new("Saving settings…")));
        if let Some(review) = &self.review {
            let (body, confirm) = match review {
                Review::Trust { review, expected, .. } => (
                    profile_details(review.summary(), cx),
                    if expected.is_some() { "Replace and Trust" } else { "Trust Profile" },
                ),
                Review::Remove { name, .. } => (Label::new(format!("Remove {name} from Revers?")).into_any_element(), "Remove"),
            };
            return page.child(body).child(h_flex().gap_2().flex_wrap()
                .child(Button::new("cancel-environment-review").small().label("Cancel").track_focus(&self.cancel_focus)
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.review = None;
                        cx.notify();
                    })))
                .child(Button::new("confirm-environment-review").small().label(confirm).disabled(!mutable)
                    .on_click(cx.listener(|page, _, window, cx| page.confirm(window, cx)))));
        }
        let profiles = settings.environments().into_iter().flat_map(|registry| registry.profiles()).map(|(name, value)| {
            let (review_name, review_record) = (name.clone(), value.clone());
            let (remove_name, remove_record) = (name.clone(), value.clone());
            h_flex().w_full().gap_2().flex_wrap()
                .child(Label::new(external_profile_label(name)))
                .child(Button::new(format!("review-environment-profile-{name}")).small().ghost().label("Review…")
                    .disabled(self.task.is_some()).on_click(cx.listener(move |page, _, window, cx| {
                        page.review_saved(review_name.clone(), review_record.clone(), window, cx);
                    })))
                .child(Button::new(format!("remove-environment-profile-{name}")).small().ghost().label("Remove…")
                    .disabled(!mutable).on_click(cx.listener(move |page, _, window, cx| {
                        page.review = Some(Review::Remove { name: remove_name.clone(), expected: remove_record.clone() });
                        page.focus_cancel(window);
                        cx.notify();
                    })))
        });
        page.child(self.windows_pse_card(mutable, cx)).children(profiles)
    }
}

fn external_profile_label(name: &str) -> String {
    if name.eq_ignore_ascii_case(WINDOWS_PSE_NAME) { format!("{name} (External)") } else { name.into() }
}

fn profile_details(summary: &ProfileSummary, cx: &App) -> AnyElement {
    let backend = match summary.backend {
        BackendKind::Docker => "Docker",
        BackendKind::WindowsSandbox => "Windows Sandbox",
        BackendKind::Bridge => "Custom VM provider",
        BackendKind::WindowsPse => "Windows PSE",
    };
    let guest = match summary.guest { GuestKind::Linux => "Linux", GuestKind::Windows => "Windows" };
    let mut details = v_flex().gap_1().child(Label::new(summary.name.clone()).text_lg())
        .child(Label::new(format!("{backend} · {guest} · Strict offline")))
        .child(Label::new(summary.native_identity.clone()))
        .child(Label::new(format!("Start {} ms · Stop {} ms", summary.policy.startup_timeout.as_millis(),
            summary.policy.stop_timeout.as_millis())))
        .child(Label::new(match summary.policy.run_timeout {
            Some(timeout) => format!("Run timeout {} ms", timeout.as_millis()),
            None => "No run timeout".into(),
        }));
    match &summary.source {
        revers_environments::ProfileSource::Installed { executable, executable_digest, guest_launcher } => {
            details = details.child(Label::new(revers_views::display_path(executable)))
                .child(Label::new(executable_digest.clone()).text_color(cx.theme().muted_foreground));
            if let Some(launcher) = guest_launcher {
                details = details.child(Label::new(revers_views::display_path(&launcher.executable)))
                    .child(Label::new(launcher.digest.clone()).text_color(cx.theme().muted_foreground));
            }
        }
        revers_environments::ProfileSource::WindowsPse { sdk_version, routing_disabled } => {
            details = details.child(Label::new(format!("Built-in Microsoft MXC SDK {sdk_version}")))
                .when(*routing_disabled, |details| details.child(Label::new("MXC telemetry routing disabled")));
        }
    }
    if let Some(docker) = &summary.docker {
        details = details.child(Label::new(format!("Docker endpoint: {}", docker.local_endpoint)))
            .child(Label::new(format!("Guest Bash: {}", docker.guest_bash.as_deref().unwrap_or("Not configured"))))
            .child(Label::new(format!("Guest DAP: {}", docker.guest_dap.as_deref().unwrap_or("Not configured"))));
    }
    if let Some(limit) = summary.policy.bridge_max_frame_bytes {
        details = details.child(Label::new(format!("Bridge frame limit {limit} bytes")));
    }
    details.into_any_element()
}

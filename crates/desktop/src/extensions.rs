mod catalog;
mod environments;
#[cfg(test)]
mod tests;
#[cfg(all(test, windows))]
mod windows_pse_tests;

use std::rc::Rc;

use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable, VirtualListScrollHandle,
    h_flex, v_flex, v_virtual_list};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::settings::{ExtensionChange, ExtensionManifest, InstallPreview, SettingsChange, SettingsStatus,
    WorkspaceSettings, read_manifest};
use self::catalog::{CatalogEntry, Filter};
use self::environments::EnvironmentsPage;

enum Review {
    Install { manifest: ExtensionManifest, validation: Result<InstallPreview, String> },
    Details(String),
    Remove(String),
}

pub struct ExtensionsPage {
    settings: Entity<WorkspaceSettings>,
    environments: Entity<EnvironmentsPage>,
    show_environments: bool,
    search: Entity<InputState>,
    filter: Filter,
    compact_filter: bool,
    review: Option<Review>,
    reading: Option<Task<()>>,
    submitted: Option<&'static str>,
    message: Option<&'static str>,
    error: Option<String>,
    scroll: VirtualListScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl Focusable for ExtensionsPage {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.show_environments { self.environments.read(cx).focus_handle(cx) } else { self.search.read(cx).focus_handle(cx) }
    }
}

impl ExtensionsPage {
    pub fn new(settings: Entity<WorkspaceSettings>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let environments = cx.new(|cx| EnvironmentsPage::new(settings.clone(), cx));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search Extensions"));
        let query = cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.scroll = VirtualListScrollHandle::new();
                cx.notify();
            }
        });
        let store = cx.observe(&settings, |this, settings, cx| {
            match settings.read(cx).status() {
                SettingsStatus::Saving => {}
                SettingsStatus::Ready => {
                    if let Some(message) = this.submitted.take() {
                        this.message = Some(message);
                        this.review = None;
                    }
                }
                SettingsStatus::Error(_) => { this.submitted = None; }
            }
            if let Some(Review::Install { manifest, validation }) = &mut this.review
                && settings.read(cx).status() == &SettingsStatus::Ready
            {
                *validation = settings.read(cx).languages().preview_install(manifest).map_err(|error| format!("{error:#}"));
            }
            cx.notify();
        });
        Self { settings, environments, show_environments: false, search, filter: Filter::All, compact_filter: false,
            review: None, reading: None, submitted: None, message: None, error: None, scroll: VirtualListScrollHandle::new(),
            _subscriptions: [query, store] }
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading.is_some() || self.review.is_some() || !self.settings.read(cx).can_write() {
            return;
        }
        self.message = None;
        self.error = None;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false, prompt: Some("Choose a Revers extension manifest".into()),
        });
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(path) => cx.background_spawn(async move { read_manifest(&path) }).await.map(Some),
                    None => Ok(None),
                },
                Ok(Err(error)) => Err(error),
                _ => Ok(None),
            };
            let _ = this.update_in(cx, |this, _, cx| {
                this.reading = None;
                match result {
                    Ok(Some(manifest)) => this.preview(manifest, cx),
                    Ok(None) => {}
                    Err(error) => this.error = Some(format!("Cannot read extension: {error:#}")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn preview(&mut self, manifest: ExtensionManifest, cx: &mut Context<Self>) {
        self.error = None;
        self.message = None;
        let validation = self.settings.read(cx).languages().preview_install(&manifest).map_err(|error| format!("{error:#}"));
        self.review = Some(Review::Install { manifest, validation });
        cx.notify();
    }

    fn submit(&mut self, change: ExtensionChange, success: &'static str, cx: &mut Context<Self>) {
        if self.reading.is_some() || self.submitted.is_some() {
            return;
        }
        self.error = None;
        self.message = None;
        if self.settings.update(cx, |settings, cx| settings.submit(SettingsChange::Extension(change), cx)) {
            self.submitted = Some(success);
        }
        cx.notify();
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            self.scroll = VirtualListScrollHandle::new();
            cx.notify();
        }
    }

    fn filter_control(&self, cx: &Context<Self>) -> AnyElement {
        if !self.compact_filter {
            return ButtonGroup::new("extensions-filters").small().children(Filter::ALL.into_iter().enumerate()
                .map(|(index, filter)| Button::new(("extensions-filter-option", index)).label(filter.label())
                    .selected(self.filter == filter)))
                .on_click(cx.listener(|view, indices: &Vec<usize>, _, cx| {
                    if let Some(filter) = indices.first().and_then(|index| Filter::ALL.get(*index)) {
                        view.set_filter(*filter, cx);
                    }
                })).into_any_element();
        }
        let view = cx.weak_entity();
        Button::new("extensions-filter").small().label(self.filter.label()).dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| Filter::ALL.into_iter().fold(menu, |menu, filter| {
                let view = view.clone();
                menu.item(PopupMenuItem::new(filter.label()).on_click(move |_, _, cx| {
                    let _ = view.update(cx, |page, cx| page.set_filter(filter, cx));
                }))
            })).into_any_element()
    }

    fn review_manifest<'a>(&'a self, cx: &'a App) -> Option<&'a ExtensionManifest> {
        match self.review.as_ref()? {
            Review::Install { manifest, .. } => Some(manifest),
            Review::Details(id) | Review::Remove(id) => self.settings.read(cx).languages().installed().iter()
                .find(|item| item.manifest.id == *id).map(|item| &item.manifest),
        }
    }

    fn render_review(&self, review: &Review, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.settings.read(cx);
        let title = match review {
            Review::Install { .. } => "Review Extension",
            Review::Details(_) => "Extension Details",
            Review::Remove(_) => "Remove Extension?",
        };
        let manifest = self.review_manifest(cx);
        let mut contents = v_flex().gap_1();
        if let Some(manifest) = manifest {
            contents = contents.child(Label::new(manifest.name.clone())).child(Label::new(manifest.id.clone()).text_sm());
        }
        let mut actions = h_flex().gap_2().flex_wrap().child(Button::new("extension-preview-cancel").small().ghost()
            .label(if matches!(review, Review::Details(_)) { "Back to Results" } else { "Cancel" })
            .disabled(self.submitted.is_some()).on_click(cx.listener(|this, _, window, cx| {
                this.review = None;
                this.focus_handle(cx).focus(window, cx);
                cx.notify();
            })));
        match review {
            Review::Install { validation, .. } => match validation {
                Ok(InstallPreview::Ready) => {
                    actions = actions.child(Button::new("extension-install").small().primary().label("Install")
                        .disabled(!settings.can_write()).on_click(cx.listener(|page, _, _, cx| {
                            if let Some(Review::Install { manifest, .. }) = &page.review {
                                page.submit(ExtensionChange::Install(manifest.clone()), "Extension installed", cx);
                            }
                        })));
                }
                Ok(InstallPreview::AlreadyInstalled) => { contents = contents.child(Label::new("Already installed")); }
                Err(error) => {
                    contents = contents.child(Alert::error("extension-preview-error", format!("{error:#}")));
                }
            },
            Review::Remove(id) if manifest.is_some() => {
                let id = id.clone();
                contents = contents.child(Label::new("This removes the registration from Revers."));
                actions = actions.child(Button::new("extension-remove-confirm").small().label("Remove")
                    .disabled(!settings.can_write()).on_click(cx.listener(move |page, _, _, cx| {
                        page.submit(ExtensionChange::Remove { id: id.clone() }, "Extension removed", cx);
                    })));
            }
            _ => {}
        }
        let sizes = Rc::new(vec![size(px(0.), px(30.)); manifest.map_or(0, |manifest| manifest.bindings.len())]);
        let bindings = v_virtual_list(cx.entity(), "extension-preview-bindings", sizes, |page, range, _, cx| {
            let Some(manifest) = page.review_manifest(cx) else { return Vec::new() };
            let policy = page.settings.read(cx).languages();
            range.filter_map(|index| {
                let binding = manifest.bindings.get(index)?;
                let state = if policy.is_builtin_enabled(binding.language) { "" } else { " (language disabled)" };
                let text = format!("{} → {}{state}", catalog::binding_name(binding), binding.language.label());
                Some(div().id(("extension-binding", index)).w_full().h(px(30.)).truncate()
                    .tooltip({ let text = text.clone(); move |window, cx| Tooltip::new(text.clone()).build(window, cx) })
                    .child(Label::new(text)))
            }).collect()
        }).flex_1().min_h_0().w_full();
        v_flex().id("extension-preview").flex_1().min_h_0().gap_2()
            .child(Label::new(title).text_lg()).child(contents).child(bindings)
            .child(actions).into_any_element()
    }
}

impl Render for ExtensionsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = [("Languages", false), ("Environments", true)];
        let section = ButtonGroup::new("extensions-sections").small().children(sections.iter().map(|(label, env)| {
            Button::new(*label).label(*label).selected(self.show_environments == *env)
        })).on_click(cx.listener(move |view, indices: &Vec<usize>, _, cx| {
            if let Some((_, env)) = indices.first().and_then(|index| sections.get(*index)) {
                view.show_environments = *env;
                cx.notify();
            }
        }));
        let page = v_flex().size_full().min_h_0().min_w_0().p(px(16.)).gap_3();
        let title = Label::new("Extensions").text_size(px(20.)).font_weight(FontWeight::SEMIBOLD);
        if self.show_environments {
            return page.child(title).child(section).child(self.environments.clone()).into_any_element();
        }
        let settings = self.settings.read(cx);
        let mutable = settings.can_write() && self.reading.is_none() && self.submitted.is_none();
        let error = self.error.as_ref().or_else(|| match settings.status() {
            SettingsStatus::Error(error) => Some(error), _ => None,
        }).cloned();
        let query = self.search.read(cx).value().trim().to_lowercase();
        let entries = Rc::new(if self.review.is_none() {
            CatalogEntry::matching(settings.languages(), self.filter, &query)
        } else {
            Vec::new()
        });
        let sizes = Rc::new(vec![size(px(0.), px(catalog::ROW_HEIGHT)); entries.len()]);
        let empty = entries.is_empty();
        let body = if let Some(review) = &self.review {
            self.render_review(review, cx)
        } else if empty {
            Label::new(if query.is_empty() { "No extensions match this filter" } else { "No matching extensions" })
                .into_any_element()
        } else {
            v_virtual_list(cx.entity(), "extensions-catalog", sizes, move |page, range, _, cx| {
                range.filter_map(|index| entries.get(index).copied().map(|entry| entry.render(page, cx))).collect()
            }).track_scroll(&self.scroll).flex_1().min_h_0().w_full().into_any_element()
        };
        let weak = cx.weak_entity();
        let filters = div().w_full().on_children_prepainted(move |children, window, cx| {
            let Some(bounds) = children.first() else { return };
            let Some(page) = weak.upgrade() else { return };
            let compact = bounds.size.width < px(420.);
            if page.read(cx).compact_filter != compact {
                window.defer(cx, move |_, cx| page.update(cx, |page, cx| {
                    page.compact_filter = compact;
                    cx.notify();
                }));
            }
        }).child(h_flex().gap_2().w_full().min_w_0()
            .child(div().flex_1().min_w_0().child(Input::new(&self.search).aria_label("Search Extensions")
                .prefix(Icon::new(IconName::Search).small()).cleanable(true)))
            .child(self.filter_control(cx)));
        page
            .child(h_flex().w_full().justify_between().gap_2().flex_wrap()
                .child(title)
                .child(Button::new("extensions-install-file").small().label("Install from File…")
                    .disabled(!mutable || self.review.is_some()).on_click(cx.listener(|page, _, window, cx| {
                        page.pick(window, cx);
                    }))))
            .child(section)
            .child(filters)
            .when_some(error, |el, error| el.child(Alert::error("extensions-error", error)))
            .when(self.reading.is_some(), |el| el.child(Label::new("Reading extension…")))
            .when(matches!(self.settings.read(cx).status(), SettingsStatus::Saving), |el| {
                el.child(Label::new("Saving settings…"))
            })
            .when_some(self.message, |el, text| el.child(Label::new(text).text_color(cx.theme().muted_foreground)))
            .child(body).into_any_element()
    }
}

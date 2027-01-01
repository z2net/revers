use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::settings::{Binding, BindingKind, BuiltinLanguage, ExtensionChange, ExtensionManifest, LanguagePolicy};
use super::{ExtensionsPage, Review};

pub(super) const ROW_HEIGHT: f32 = 76.;
const CPP_ID: &str = "cpp-headers";

pub(super) fn cpp_headers() -> ExtensionManifest {
    ExtensionManifest { schema_version: 1, id: CPP_ID.into(), name: "C++ Headers".into(),
        bindings: ["hh", "hxx"].into_iter().map(|value| Binding {
            kind: BindingKind::Suffix, value: value.into(), language: BuiltinLanguage::Cpp,
        }).collect() }
}

pub(super) fn binding_name(binding: &Binding) -> String {
    match binding.kind {
        BindingKind::Filename => binding.value.clone(),
        BindingKind::Suffix => format!(".{}", binding.value),
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Filter { All, Installed, Available }

impl Filter {
    pub(super) const ALL: [Self; 3] = [Self::All, Self::Installed, Self::Available];

    pub(super) fn label(self) -> &'static str {
        match self { Self::All => "All", Self::Installed => "Installed", Self::Available => "Not Installed" }
    }
}

#[derive(Clone, Copy)]
pub(super) enum CatalogEntry { Builtin(BuiltinLanguage), Installed(usize), CppHeaders }

impl CatalogEntry {
    pub(super) fn matching(policy: &LanguagePolicy, filter: Filter, query: &str) -> Vec<Self> {
        let matches = |value: &str| value.to_lowercase().contains(query);
        let manifest_matches = |manifest: &ExtensionManifest| {
            matches(&manifest.name) || matches(&manifest.id) || manifest.bindings.iter().any(|binding| {
                matches(&binding_name(binding)) || matches(binding.language.label()) || matches(binding.language.id())
            })
        };
        let mut entries = Vec::new();
        if filter != Filter::Available {
            entries.extend(BuiltinLanguage::ALL.into_iter().filter(|language| {
                matches(language.label()) || matches(language.id())
                    || language.suffixes().iter().any(|suffix| matches(&format!(".{suffix}")))
            }).map(Self::Builtin));
            entries.extend(policy.installed().iter().enumerate().filter(|(_, item)| manifest_matches(&item.manifest))
                .map(|(index, _)| Self::Installed(index)));
        }
        if filter != Filter::Installed && !policy.installed().iter().any(|item| item.manifest.id == CPP_ID)
            && manifest_matches(&cpp_headers())
        {
            entries.push(Self::CppHeaders);
        }
        entries
    }

    pub(super) fn render(self, page: &ExtensionsPage, cx: &mut Context<ExtensionsPage>) -> AnyElement {
        let settings = page.settings.read(cx);
        let policy = settings.languages();
        let writable = settings.can_write() && page.reading.is_none() && page.submitted.is_none();
        let mut actions = h_flex().gap_1().flex_shrink_0();
        let (key, name, badge, description) = match self {
            Self::Builtin(language) => {
                let enabled = policy.is_builtin_enabled(language);
                let title = if enabled { "Disable" } else { "Enable" };
                actions = actions.child(Button::new(format!("builtin-toggle-{}", language.id())).small().ghost()
                    .label(title).accessibility_label(format!("{title} {}", language.label())).disabled(!writable)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.submit(ExtensionChange::SetBuiltinEnabled { language, enabled: !enabled },
                            if enabled { "Language disabled" } else { "Language enabled" }, cx);
                    })));
                (format!("builtin-{}", language.id()), language.label().to_owned(), "Built-in",
                    format!("{} · {}", if enabled { "Enabled" } else { "Disabled" },
                        language.suffixes().iter().map(|suffix| format!(".{suffix}")).collect::<Vec<_>>().join(", ")))
            }
            Self::Installed(index) => {
                let Some(item) = policy.installed().get(index) else { return div().into_any_element() };
                let manifest = &item.manifest;
                let id = manifest.id.clone();
                let name = manifest.name.clone();
                let enabled = item.enabled;
                let blocked = manifest.bindings.iter().any(|b| !policy.is_builtin_enabled(b.language));
                let title = if enabled { "Disable" } else { "Enable" };
                let details = id.clone();
                let remove = id.clone();
                actions = actions
                    .child(Button::new(format!("extension-details-{id}")).small().ghost().label("Details")
                        .accessibility_label(format!("Details of {name}")).on_click(cx.listener(move |page, _, _, cx| {
                            page.review = Some(Review::Details(details.clone()));
                            cx.notify();
                        })))
                    .child(Button::new(format!("extension-toggle-{id}")).small().ghost().label(title)
                        .accessibility_label(format!("{title} {name}")).disabled(!writable)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.submit(ExtensionChange::SetInstalledEnabled { id: id.clone(), enabled: !enabled },
                                if enabled { "Extension disabled" } else { "Extension enabled" }, cx);
                        })))
                    .child(Button::new(format!("extension-remove-{remove}")).small().ghost().label("Remove")
                        .accessibility_label(format!("Remove {name}")).disabled(!writable)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.review = Some(Review::Remove(remove.clone()));
                            cx.notify();
                        })));
                let state = if !enabled { "Disabled" } else if blocked { "Target language disabled" } else { "Enabled" };
                let summary = manifest.bindings.iter().take(3).map(binding_name).collect::<Vec<_>>().join(", ");
                (format!("installed-{}", manifest.id), name, "Local", format!("{state} · {summary}"))
            }
            Self::CppHeaders => {
                let manifest = cpp_headers();
                let note = if policy.is_builtin_enabled(BuiltinLanguage::Cpp) { "" } else { " · C++ is disabled" };
                actions = actions.child(Button::new("extension-preview-cpp-headers").small().label("Install")
                    .accessibility_label("Review C++ Headers").disabled(!writable)
                    .on_click(cx.listener(|page, _, _, cx| page.preview(cpp_headers(), cx))));
                ("available-cpp-headers".into(), manifest.name, "Language Pack", format!(".hh, .hxx → C++{note}"))
            }
        };
        h_flex().id(key).w_full().h(px(ROW_HEIGHT)).gap_1().px_2().justify_between()
            .when(page.compact_filter, |row| row.flex_col().items_start().justify_center())
            .border_b_1().border_color(cx.theme().border)
            .child(v_flex().min_w_0().gap_1()
                .when_else(page.compact_filter, |el| el.w_full(), |el| el.flex_1())
                .child(h_flex().gap_2().min_w_0().child(div().min_w_0().truncate().child(Label::new(name)))
                    .child(Label::new(badge).text_sm().text_color(cx.theme().muted_foreground)))
                .child(div().min_w_0().truncate().child(Label::new(description).text_sm()
                    .text_color(cx.theme().muted_foreground))))
            .child(actions).into_any_element()
    }
}

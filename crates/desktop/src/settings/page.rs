mod zed_import;
mod keymaps;

use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::component::radio::RadioGroup;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{EDITOR_FONT_SIZE_RANGE, EditorPreferences, SettingsChange, SettingsStatus, StartupView, WorkspaceSettings};

pub struct SettingsPage {
    settings: Entity<WorkspaceSettings>,
    base_startup: StartupView,
    base_editor: EditorPreferences,
    startup: StartupView,
    editor: EditorPreferences,
    applied: Option<(StartupView, EditorPreferences)>,
    font: Entity<InputState>,
    search: Entity<InputState>,
    zed_import_focus: FocusHandle,
    zed_task: Option<Task<()>>,
    zed_error: Option<String>,
    _subscriptions: [Subscription; 3],
}

impl SettingsPage {
    pub fn new(settings: Entity<WorkspaceSettings>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let startup = settings.read(cx).startup_view();
        let editor = *settings.read(cx).editor();
        let font = cx.new(|cx| InputState::new(window, cx).default_value(editor.font_size_px.to_string()));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
        let changes = cx.subscribe(&font, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let search_changes = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let store = cx.observe_in(&settings, window, |this, settings, window, cx| {
            let settings = settings.read(cx);
            let startup = settings.startup_view();
            let editor = *settings.editor();
            if this.startup == this.base_startup {
                this.startup = startup;
            }
            if editor != this.base_editor {
                if this.font.read(cx).value().trim().parse::<f32>().ok() == Some(this.base_editor.font_size_px) {
                    this.font.update(cx, |font, cx| font.set_value(editor.font_size_px.to_string(), window, cx));
                }
                if this.editor.tab_columns == this.base_editor.tab_columns {
                    this.editor.tab_columns = editor.tab_columns;
                }
                if this.editor.soft_wrap == this.base_editor.soft_wrap {
                    this.editor.soft_wrap = editor.soft_wrap;
                }
                if this.editor.line_numbers == this.base_editor.line_numbers {
                    this.editor.line_numbers = editor.line_numbers;
                }
            }
            this.base_startup = startup;
            this.base_editor = editor;
            cx.notify();
        });
        Self { settings, base_startup: startup, base_editor: editor, startup, editor, applied: None, font, search,
            zed_import_focus: cx.focus_handle(), zed_task: None, zed_error: None,
            _subscriptions: [changes, search_changes, store] }
    }

    fn editor(&self, cx: &App) -> Option<EditorPreferences> {
        let font_size_px = self.font.read(cx).value().trim().parse().ok()?;
        EDITOR_FONT_SIZE_RANGE.contains(&font_size_px).then_some(EditorPreferences { font_size_px, ..self.editor })
    }

    fn set_editor(&mut self, editor: EditorPreferences, window: &mut Window, cx: &mut Context<Self>) {
        self.editor = editor;
        self.font.update(cx, |font, cx| font.set_value(editor.font_size_px.to_string(), window, cx));
        cx.notify();
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor(cx) {
            let accepted = self.settings.update(cx, |settings, cx| {
                settings.submit(SettingsChange::Preferences { startup: self.startup, editor }, cx)
            });
            if accepted {
                self.applied = Some((self.startup, editor));
                cx.notify();
            }
        }
    }

    pub(crate) fn open_keyboard(&self, window: &mut Window, cx: &mut Context<Self>) {
        let directory = self.settings.read(cx).configuration_directory().map(ToOwned::to_owned);
        let keyboard = cx.new(|cx| keymaps::KeymapsPage::new(directory.as_deref(), window, cx));
        keyboard.update(cx, |keyboard, cx| keyboard.reload(window, cx));
        window.open_dialog(cx, move |dialog, window, _| {
            let width = px(924.).min((window.viewport_size().width - px(24.)).max(px(0.)));
            dialog.width(width).title("Keyboard Shortcuts").child(keyboard.clone())
        });
    }
}

fn setting_row(
    title: &'static str, detail: &'static str, control: impl IntoElement, cx: &App,
) -> impl IntoElement {
    h_flex().w_full().gap_3()
        .child(v_flex().flex_1().min_w_0().gap_0p5().child(div().font_medium().child(title))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(detail)))
        .child(div().flex_shrink_0().child(control))
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.settings.read(cx);
        let saving = settings.status() == &SettingsStatus::Saving;
        let error = match settings.status() {
            SettingsStatus::Error(message) => Some(message.clone()),
            _ => None,
        };
        let editor = self.editor(cx);
        let dirty = self.startup != self.base_startup || editor != Some(self.base_editor);
        let can_apply = dirty && editor.is_some() && settings.can_write();
        let can_reload = settings.can_reload();
        let saved = !dirty && settings.status() == &SettingsStatus::Ready
            && self.applied == Some((self.base_startup, self.base_editor));
        let quiet = cx.theme().muted_foreground;
        let query = self.search.read(cx).value().trim().to_lowercase();
        let visible = |group: &str, name: &str| group.contains(&query) || name.contains(&query);
        let general = visible("general", "on startup");
        let show_font = visible("editor", "font size");
        let show_tabs = visible("editor", "tab size");
        let show_wrap = visible("editor", "wrap long lines");
        let show_numbers = visible("editor", "show line numbers");
        let show_zed = visible("editor", "import from zed settings.json");
        let show_editor = show_font || show_tabs || show_wrap || show_numbers || show_zed;
        let show_keyboard = visible("keyboard shortcuts", "import profiles and find keybindings");
        v_flex().size_full().overflow_y_scrollbar().child(
            v_flex().w_full().max_w(px(660.)).mx_auto().p_4().gap_5()
                .child(div().text_xl().font_semibold().child("Settings"))
                .child(Input::new(&self.search).small().aria_label("Search settings"))
                .when(general, |page| page.child(v_flex().gap_3()
                    .child(div().font_semibold().child("General"))
                    .child(setting_row("On startup", "Open this screen next time.",
                        RadioGroup::horizontal("settings-startup").children(["Welcome", "Editor"])
                            .selected_index(Some(usize::from(self.startup == StartupView::Editor))).disabled(saving)
                            .on_change(cx.listener(|this, index, _, cx| {
                                this.startup = if *index == 0 { StartupView::Welcome } else { StartupView::Editor };
                                cx.notify();
                            })), cx))))
                .when(show_editor, |page| page.child(v_flex().gap_3()
                    .child(div().font_semibold().child("Editor"))
                    .when(show_font, |editor| editor.child(setting_row(
                        "Font size", "Editor text size from 6 to 100 px.",
                        NumberInput::new(&self.font).w(px(76.)).small().stepper(false)
                            .accessibility_label("Editor font size").disabled(saving), cx)))
                    .when(show_tabs, |editor| editor.child(setting_row(
                        "Tab size", "The number of columns in one tab stop.",
                        RadioGroup::horizontal("settings-tabs").children(["2", "4"])
                            .selected_index(Some(usize::from(self.editor.tab_columns == 4))).disabled(saving)
                            .on_change(cx.listener(|this, index, _, cx| {
                                this.editor.tab_columns = if *index == 0 { 2 } else { 4 };
                                cx.notify();
                            })), cx)))
                    .when(show_wrap, |editor| editor.child(setting_row(
                        "Wrap long lines", "Fit text to the editor width.",
                        Switch::new("settings-wrap").accessibility_label("Wrap long lines").checked(self.editor.soft_wrap)
                            .disabled(saving).on_change(cx.listener(|this, check, _, cx| {
                                this.editor.soft_wrap = *check;
                                cx.notify();
                            })), cx)))
                    .when(show_numbers, |editor| editor.child(setting_row(
                        "Show line numbers", "Display line numbers beside the code.",
                        Switch::new("settings-line-numbers").accessibility_label("Show line numbers")
                            .checked(self.editor.line_numbers).disabled(saving)
                            .on_change(cx.listener(|this, check, _, cx| {
                                this.editor.line_numbers = *check;
                                cx.notify();
                            })), cx)))
                    .when(show_zed, |editor| editor.child(v_flex().track_focus(&self.zed_import_focus).gap_2()
                        .child(setting_row("Import from Zed", "Choose a Zed settings.json file.",
                            Button::new("settings-import-zed").small().label(
                                if self.zed_task.is_some() { "Reading…" } else { "Import…" },
                            ).disabled(self.zed_task.is_some() || !settings.can_write())
                                .on_click(cx.listener(|page, _, window, cx| page.pick_zed_preferences(window, cx))), cx))
                        .when_some(self.zed_error.as_ref(), |section, error| {
                            section.child(Alert::error("settings-zed-import-error", error.clone()))
                        })))))
                .when(show_keyboard, |page| page.child(setting_row("Keyboard Shortcuts", "Choose a profile and find its bindings.",
                    Button::new("settings-keyboard-shortcuts").small().label("Manage…")
                        .on_click(cx.listener(|page, _, window, cx| page.open_keyboard(window, cx))), cx)))
                .when(!general && !show_editor && !show_keyboard, |page| {
                    page.child(div().text_sm().text_color(quiet).child("No matching settings."))
                })
                .when(editor.is_none(), |page| {
                    page.child(div().text_sm().text_color(quiet).child("Enter a font size from 6 to 100 px."))
                })
                .when_some(error, |panel, error| {
                    panel.child(v_flex().gap_1().child(div().text_sm().child(error))
                        .when(can_reload, |error| error.child(h_flex()
                            .child(Button::new("settings-reload").ghost().small().label("Reload settings")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.update(cx, |settings, cx| settings.reload(cx));
                            }))))))
                })
                .child(h_flex().gap_2().flex_wrap()
                    .child(Button::new("settings-apply").primary().label(if saving { "Saving…" } else { "Apply" })
                        .disabled(!can_apply).on_click(cx.listener(|this, _, _, cx| this.apply(cx))))
                    .child(Button::new("settings-cancel").ghost().label("Cancel").disabled(!dirty || saving)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.startup = this.base_startup;
                            this.set_editor(this.base_editor, window, cx);
                        })))
                    .child(Button::new("settings-reset").ghost().label("Reset editor defaults").disabled(saving)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_editor(EditorPreferences::default(), window, cx);
                        })))
                    .when(saved, |row| row.child(div().text_sm().text_color(quiet).child("Saved")))),
        )
    }
}

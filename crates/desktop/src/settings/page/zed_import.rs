use std::{cell::Cell, path::PathBuf, rc::Rc};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{EDITOR_FONT_SIZE_RANGE, SettingsPage};
use crate::settings::zed_preferences::{ImportField, ZedPreferences};

impl SettingsPage {
    pub(super) fn pick_zed_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.zed_task.is_some() || !self.settings.read(cx).can_write() || window.active_dialog(cx).is_some() {
            return;
        }
        self.zed_error = None;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false, prompt: Some("Choose Zed settings.json".into()),
        });
        self.zed_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    let path = paths.into_iter().next().unwrap();
                    cx.background_spawn(async move { ZedPreferences::read(&path).map(|values| Some((path, values))) }).await
                }
                Ok(Err(error)) => Err(error),
                _ => Ok(None),
            };
            let _ = this.update_in(cx, |page, window, cx| {
                page.zed_task = None;
                match result {
                    Ok(Some((path, values))) if page.zed_import_focus.is_rendered(window) => {
                        page.review_zed_preferences(path, values, window, cx);
                    }
                    Ok(_) => {}
                    Err(error) => page.zed_error = Some(format!("Cannot import Zed settings: {error:#}")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn review_zed_preferences(
        &mut self, path: PathBuf, values: ZedPreferences, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if window.active_dialog(cx).is_some() {
            return;
        }
        let page = cx.weak_entity();
        let cancel_focus = cx.focus_handle();
        let cancel_on_open = cancel_focus.clone();
        let values = Rc::new(values);
        let id = Rc::new(Cell::new(None::<DialogId>));
        let dialog_id = id.clone();
        let dialog = window.open_dialog(cx, move |dialog, window, cx| {
            let Some(settings) = page.upgrade() else { return dialog };
            let state = settings.read(cx);
            let current_font = state.font.read(cx).value().trim().parse::<f32>().ok()
                .filter(|value| EDITOR_FONT_SIZE_RANGE.contains(value));
            let rows = [
                row("buffer_font_size", values.font_size, current_font, |size| format!("{size} px")),
                row("tab_size", values.tab_size, Some(state.editor.tab_columns), |size| size.to_string()),
                row("soft_wrap", values.wrap, Some(state.editor.soft_wrap), enabled),
                row("gutter.line_numbers", values.line_numbers, Some(state.editor.line_numbers), enabled),
            ];
            let can_import = rows.iter().any(|row| row.changes) && state.settings.read(cx).can_write();
            let confirm_page = page.clone();
            let confirm_id = dialog_id.clone();
            let cancel_id = dialog_id.clone();
            let imported = values.clone();
            let width = px(560.).min((window.viewport_size().width - px(24.)).max(px(0.)));
            let height = px(300.).min((window.viewport_size().height / 2.).max(px(64.)));
            dialog.title("Review Zed editor settings").width(width).close_button(false).overlay_closable(false)
                .child(Label::new(revers_views::display_path(&path)))
                .child(Label::new("Imports the four editor settings below. Keymaps, modes and AI settings are skipped."))
                .child(Label::new("Use in Settings updates your draft. Select Apply to save it."))
                .child(v_flex().h(height).gap_2().overflow_y_scrollbar()
                    .children(rows.into_iter().map(|row| row.render(cx)))
                    .when(values.legacy_wrap, |body| body.child(Label::new("Zed’s legacy prefer_line maps to none."))))
                .footer(h_flex().gap_2().flex_wrap()
                    .child(Button::new("cancel-zed-import").small().label("Cancel").track_focus(&cancel_focus)
                        .on_click(move |_, window, cx| {
                            if let Some(id) = cancel_id.get().filter(|&id| window.active_dialog(cx) == Some(id)) {
                                window.close_dialog_by_id(id, cx);
                            }
                        }))
                    .child(Button::new("use-zed-settings").small().primary().label("Use in Settings").disabled(!can_import)
                        .on_click(move |_, window, cx| {
                            if let Some(id) = confirm_id.get().filter(|&id| window.active_dialog(cx) == Some(id)) {
                                window.close_dialog_by_id(id, cx);
                                let _ = confirm_page.update(cx, |page, cx| page.use_zed_preferences(&imported, window, cx));
                            }
                        })))
        });
        id.set(Some(dialog));
        window.on_next_frame(move |window, cx| {
            if cancel_on_open.is_rendered(window) {
                cancel_on_open.focus(window, cx);
            }
        });
    }

    fn use_zed_preferences(&mut self, values: &ZedPreferences, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.read(cx).can_write() {
            return;
        }
        if let ImportField::Value(size) = values.font_size
            && self.font.read(cx).value().trim().parse::<f32>().ok() != Some(size)
        {
            self.editor.font_size_px = size;
            self.font.update(cx, |font, cx| font.set_value(size.to_string(), window, cx));
        }
        if let ImportField::Value(tab) = values.tab_size {
            self.editor.tab_columns = tab;
        }
        if let ImportField::Value(wrap) = values.wrap {
            self.editor.soft_wrap = wrap;
        }
        if let ImportField::Value(line_numbers) = values.line_numbers {
            self.editor.line_numbers = line_numbers;
        }
        cx.notify();
    }
}

fn enabled(value: bool) -> String {
    if value { "On".into() } else { "Off".into() }
}

struct PreviewRow {
    name: &'static str,
    current: String,
    status: String,
    changes: bool,
}

impl PreviewRow {
    fn render(self, cx: &App) -> impl IntoElement {
        v_flex().id(self.name).gap_1().py_1().child(Label::new(self.name))
            .child(Label::new(format!("Current: {}", self.current)).text_color(cx.theme().muted_foreground))
            .child(Label::new(self.status))
    }
}

fn row<T: Copy + PartialEq>(
    name: &'static str, field: ImportField<T>, current: Option<T>, display: impl Fn(T) -> String,
) -> PreviewRow {
    let (status, changes) = match field {
        ImportField::Value(value) if current == Some(value) => (format!("Zed: {} · Same as current", display(value)), false),
        ImportField::Value(value) => (format!("Zed: {} · Ready to import", display(value)), true),
        ImportField::Missing => ("Zed: Not set".into(), false),
        ImportField::Unsupported(reason) => (format!("Zed: Unsupported · {reason}"), false),
    };
    let current = current.map(display).unwrap_or_else(|| "Invalid draft value".into());
    PreviewRow { name, current, status, changes }
}

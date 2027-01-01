use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Enter, Input, InputEvent, InputState, Position, Rope, RopeExt as _};
use gpui_kit::component::{Sizable, WindowExt, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::Sources;

struct PositionPrompt {
    source: WeakEntity<Sources>,
    target: EntityId,
    input: Entity<InputState>,
    error: Option<&'static str>,
    _submit: Subscription,
}

impl Sources {
    pub(super) fn open_position(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let source = cx.weak_entity();
        let target = tab.code.entity_id();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Line or line:column"));
        let prompt = cx.new(|cx: &mut Context<PositionPrompt>| {
            let submit = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && input.read(cx).focus_handle(cx).is_focused(window)
                    && !input.read(cx).is_composing()
                {
                    this.submit(window, cx);
                }
            });
            PositionPrompt { source, target, input: input.clone(), error: None, _submit: submit }
        });
        window.open_dialog(cx, move |dialog, _, _| dialog.title("Go to Line or Column").child(prompt.clone()));
        window.on_next_frame(move |window, cx| input.read(cx).focus_handle(cx).focus(window, cx));
    }
}

impl PositionPrompt {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.source.upgrade() else { return };
        let editor = {
            let sources = source.read(cx);
            sources.tabs.get(sources.active).map(|tab| tab.code.clone())
        };
        let Some(editor) = editor.filter(|code| code.entity_id() == self.target) else {
            self.error = Some("The original source tab is no longer active.");
            cx.notify();
            return;
        };
        let value = self.input.read(cx).value();
        match parse_position(&value, editor.read(cx).text()) {
            Ok(position) => {
                window.close_dialog(cx);
                editor.update(cx, |state, cx| state.set_cursor_position(position, window, cx));
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }
}

impl Render for PositionPrompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_2()
            .on_action(cx.listener(|this, _: &Enter, window, cx| {
                if this.input.read(cx).focus_handle(cx).is_focused(window) {
                    cx.stop_propagation();
                } else {
                    cx.propagate();
                }
            }))
            .child(Input::new(&self.input).aria_label("Line or line and column"))
            .when_some(self.error, |view, error| {
                view.child(div().id("source-position-error").aria_label(error).child(error).test_support())
            })
            .child(Button::new("source-position-go").small().label("Go")
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))))
    }
}

fn parse_position(value: &str, text: &Rope) -> Result<Position, &'static str> {
    let (line, column) = value.trim().split_once(':').unwrap_or((value.trim(), "1"));
    let index = |part: &str| part.trim().parse::<u32>().ok().and_then(|value| value.checked_sub(1));
    let line = index(line).ok_or("Enter a line number starting at 1.")?;
    let column = index(column).ok_or("Enter a column number starting at 1.")?;
    if line as usize >= text.lines_len() {
        return Err("The line is outside the document.");
    }
    if column as usize > text.slice_line(line as usize).len_chars() {
        return Err("The column is past the end of the line.");
    }
    Ok(Position::new(line, column))
}

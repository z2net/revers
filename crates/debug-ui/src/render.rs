use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_debug::Stop;
use revers_environments::{Cleanup, SessionStatus};
use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::*;

impl Render for DebugPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.running();
        let session = self.session.as_ref();
        let phase = session.map(|session| &session.phase);
        let historical = self.historical.is_some();
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let guest_control = self.environment_session();
        let guest_status = guest_control.as_ref().map(|control| control.status());
        let guest_id = guest_control.as_ref().map(|control| control.id().to_owned());
        let status = match phase {
            Some(Phase::Starting) => "Setting up debugger".into(),
            Some(Phase::Running) => "Running".into(),
            Some(Phase::Stopped) => "Stopped".into(),
            Some(Phase::Exited(code) | Phase::Terminated(Some(code))) => format!("Exited with code {code}"),
            Some(Phase::Terminated(None)) => "Terminated".into(),
            Some(Phase::Disconnecting) => "Waiting for disconnect".into(),
            Some(Phase::Disconnected) => "Disconnected".into(),
            Some(Phase::Lost(_)) => "Connection lost".into(),
            None if self.preparing_environment() => "Preparing isolated Debug launch".into(),
            None if self.opening || self.environment_starting() => "Starting adapter".into(),
            None if matches!(&guest_status, Some(SessionStatus::Starting | SessionStatus::Running)) => {
                "Waiting for guest adapter".into()
            }
            None if matches!(&guest_status, Some(SessionStatus::Stopping | SessionStatus::Unconfirmed(_))) => {
                "No active debugger".into()
            }
            None => "Ready to configure".into(),
        };
        let target = self.program.read(cx).value();
        let configuring = !running && !historical;
        let destination = self.environment_destination_label();
        let unavailable = matches!(&self.environment.destination, DebugDestination::Unavailable { .. });
        let stop_environment = self.environment_starting() || matches!(&guest_status,
            Some(SessionStatus::Starting | SessionStatus::Running | SessionStatus::Unconfirmed(_)));
        let retry = matches!(&guest_status, Some(SessionStatus::Unconfirmed(_)));
        let isolated = matches!(&self.environment.destination, DebugDestination::Isolated(_));
        let disconnect = if phase == Some(&Phase::Disconnecting) { "Stop Adapter" } else { "Disconnect" };
        let toolbar = h_flex().gap_2().min_h(px(30.)).px_2().border_b_1().border_color(border)
            .when(running, |bar| bar.child(
                div().id("debug-target").flex_1().min_w_0().truncate().text_sm().child(target.clone())
                    .tooltip(move |window, cx| Tooltip::new(target.clone()).build(window, cx))))
            .child(div().flex_none().text_sm().text_color(muted).child(destination))
            .child(div().flex_none().text_sm().text_color(muted).child(status))
            .when(configuring, |bar| {
                let root = dunce::simplified(&self.root).display().to_string();
                let help = format!("Working directory: {root}");
                bar.child(div().id("debug-working-directory").flex_1().min_w_0().truncate().text_sm()
                    .text_color(muted).child(root)
                    .tooltip(move |window, cx| Tooltip::new(help.clone()).max_w(px(460.)).build(window, cx)))
            })
            .when(!historical && matches!(phase, Some(Phase::Running | Phase::Stopped)), |bar| {
                bar.child(self.controls(cx))
            })
            .when(self.connection.is_some() && guest_control.is_none(), |bar| bar.child(tool("disconnect", IconName::Square, disconnect)
                .on_click(cx.listener(|this, _, window, cx| this.disconnect(window, cx)))))
            .when(stop_environment, |bar| bar.child(tool("stop-environment", IconName::Square, if retry { "Retry Stop" } else { "Stop" })
                .on_click(cx.listener(|this, _, _, cx| this.stop_environment(cx)))))
            .when(configuring, |bar| bar.child(Button::new("launch").ghost().xsmall()
                .label(if isolated { "Review Launch" } else { "Launch" }).disabled(unavailable)
                .icon(Icon::new(IconName::Play).size(px(14.)))
                .on_click(cx.listener(|this, _, window, cx| this.launch(window, cx)))));
        let history = h_flex().gap_1().flex_wrap().items_center()
            .child(Button::new("live").ghost().xsmall().label("Live").selected(!historical)
                .on_click(cx.listener(|this, _, _, cx| { this.historical = None; cx.notify(); })))
            .children(session.into_iter().flat_map(|session| session.stops.iter().enumerate()).map(|(index, stop)| {
                Button::new(("stop", index)).ghost().xsmall().label(format!("{} · {}", stop.id, stop.reason))
                    .selected(self.historical == Some(index))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.historical = Some(index);
                        this.cancel_dump("The active stop was left", cx);
                        this.refresh_live(cx);
                        cx.notify();
                    }))
            }));
        let stop = session.and_then(|session| self.historical.map_or_else(|| session.active_stop(), |i| session.stops.get(i)));
        v_flex().size_full().min_h_0().key_context("DebugPanel")
            .child(toolbar)
            .child(div().id("debug-scroll").test_support().flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.live.scroll)
                .child(v_flex().gap_2().px_2().py_1()
                    .when_some(phase.and_then(|phase| match phase {
                        Phase::Lost(error) => Some(error),
                        _ => None,
                    }), |panel, error| panel.child(div().text_sm().text_color(cx.theme().danger).child(error.clone())))
                    .when_some(session.and_then(|session| session.process.as_ref()), |panel, process| {
                        panel.child(div().text_sm().text_color(muted).child(process.clone()))
                    })
                    .when_some(session.map(|session| &session.notice).filter(|notice| !notice.is_empty()), |panel, notice| {
                        panel.child(div().text_sm().text_color(muted).child(notice.clone()))
                    })
                    .when(!self.status.is_empty(), |panel| panel
                        .child(div().text_sm().text_color(cx.theme().danger).child(self.status.clone())))
                    .when_some(guest_status.zip(guest_id), |panel, (status, id)| panel.child(environment_status(status, id, cx)))
                    .when_some(match &self.environment.destination {
                        DebugDestination::Unavailable { reason, .. } => Some(reason),
                        _ => None,
                    }, |panel, reason| panel.child(div().text_sm().text_color(cx.theme().danger).child(reason.clone())))
                    .when(!self.dump_form_visible(), |panel| panel.child(self.dump_feedback(cx)))
                    .when(configuring && !unavailable, |panel| panel.child(self.launch_fields(cx)))
                    .when(session.is_some_and(|session| !session.stops.is_empty()), |panel| panel.child(history))
                    .child(self.live_controls(cx))
                    .when_some(stop, |panel, stop| panel.child(self.stop_details(stop, cx)))
                    .child(self.breakpoints(cx))))
    }
}

impl DebugPanel {
    pub(super) fn path_field(&self, id: &'static str, label: &'static str, input: &Entity<InputState>,
        cx: &Context<Self>,
    ) -> Div {
        let field = input.clone();
        h_flex().gap_1().flex_1().min_w(px(190.))
            .child(div().flex_1().min_w_0().child(Input::new(input).small().aria_label(label)))
            .child(tool(id, IconName::FolderOpen, label)
                .on_click(cx.listener(move |this, _, window, cx| this.choose(field.clone(), window, cx))))
    }

    fn launch_fields(&self, cx: &Context<Self>) -> impl IntoElement {
        let isolated = matches!(&self.environment.destination, DebugDestination::Isolated(_));
        v_flex().gap_2().child(h_flex().gap_2().flex_wrap()
            .child(self.path_field("pick-program", "Program", &self.program, cx).id("debug-program-field")
                .tooltip(|window, cx| Tooltip::new("Program to debug").build(window, cx)))
            .when(!isolated, |fields| fields
                .child(self.path_field("pick-adapter", "Adapter", &self.adapter, cx).id("debug-adapter-field")
                    .tooltip(|window, cx| Tooltip::new("Debug adapter executable").build(window, cx)))
                .child(self.path_field("pick-runtime", "Runtime", &self.runtime, cx).id("debug-runtime-field")
                    .tooltip(|window, cx| Tooltip::new("Optional adapter runtime directory").build(window, cx))))
            .child(div().id("debug-arguments-field").flex_1().min_w(px(190.))
                .child(Input::new(&self.args).small().aria_label("Arguments"))
                .tooltip(|window, cx| Tooltip::new("Program arguments as a JSON array").build(window, cx))))
            .when(isolated, |fields| fields.child(self.guest_launch_fields(cx)))
    }

    fn controls(&self, cx: &Context<Self>) -> impl IntoElement {
        h_flex().gap_1().children([
            (Control::Continue, "Continue", IconName::Play),
            (Control::Next, "Step Over", IconName::ArrowRight),
            (Control::StepIn, "Step In", IconName::ArrowDown),
            (Control::StepOut, "Step Out", IconName::ArrowUp),
            (Control::Pause, "Pause", IconName::Pause),
        ].into_iter().filter(|(control, _, _)| {
            (*control == Control::Pause) == self.session.as_ref().is_some_and(|s| s.phase == Phase::Running)
        }).map(|(control, name, icon)| {
            let enabled = self.session.as_ref().is_some_and(|s| s.controlled_thread(control).is_some());
            tool(name, icon, name).disabled(!enabled)
                .on_click(cx.listener(move |this, _, _, cx| this.control(control, cx)))
        }))
    }

    fn breakpoints(&self, cx: &Context<Self>) -> impl IntoElement {
        let historical = self.historical.is_some();
        let mut points = v_flex().gap_1().border_t_1().border_color(cx.theme().border).pt_1()
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Breakpoints"))
            .when(!historical, |points| points.child(h_flex().gap_1().flex_wrap()
                .child(self.path_field("pick-source", "Source", &self.source, cx))
                .child(div().w_16().child(Input::new(&self.line).small()))
                .child(tool("add-breakpoint", IconName::Plus, "Add Breakpoint").disabled(self.running() && self.connection.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.add_breakpoint(cx))))));
        for (index, (path, line)) in self.points.iter().flat_map(|(path, lines)| lines.iter().map(move |line| (path, *line))).enumerate() {
            let point = self.session.as_ref().and_then(|session| session.breakpoints.get(path)?.get(&line));
            let state = match point {
                Some(point) if point.verified => format!("Verified at line {}", point.line.unwrap_or(line)),
                Some(point) if point.message.is_some() => point.message.as_deref().unwrap_or_default().into(),
                Some(point) if point.id.is_some() => "Unverified".into(),
                _ => "Pending".into(),
            };
            let label = format!("{}:{line} · {state}", path.display());
            let path = path.clone();
            points = points.child(h_flex().gap_1().min_w_0()
                .child(div().id(("breakpoint", index)).flex_1().min_w_0().truncate().text_sm().child(label.clone())
                    .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx)))
                .when(!historical, |row| row.child(
                    tool(("remove-breakpoint", index), IconName::Close, "Remove Breakpoint")
                        .disabled(self.running() && self.connection.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| this.change_point(path.clone(), line, false, cx))))));
        }
        points
    }
    fn stop_details(&self, stop: &Stop, cx: &mut Context<Self>) -> impl IntoElement {
        let historical = self.historical.is_some();
        let active = stop.active_frame();
        let mono = cx.theme().mono_font_family.clone();
        let muted = cx.theme().muted_foreground;
        let origin = stop.thread_id.and_then(|id| stop.stacks.get(&id)).and_then(|frames| frames.first())
            .and_then(|frame| frame.instruction_pointer_reference.as_deref()).unwrap_or("unavailable");
        let mut panel = v_flex().gap_1()
            .child(h_flex().gap_2().flex_wrap().text_sm()
                .child(div().font_weight(FontWeight::MEDIUM).child(format!("{} · stop {}", stop.reason, stop.id)))
                .child(div().font_family(mono.clone()).text_color(muted).child(format!("Stop PC {origin}"))))
            .child(h_flex().gap_1().flex_wrap().children(stop.threads.iter().map(|thread| {
                let id = thread.id;
                Button::new(("thread", id as usize)).ghost().xsmall().label(format!("{}: {}", id, thread.name))
                    .selected(Some(id) == stop.selected_thread)
                    .disabled(historical || Some(id) == stop.selected_thread
                        || !stop.all_threads && Some(id) != stop.thread_id)
                    .on_click(cx.listener(move |this, _, _, cx| this.apply(cx, |session| session.select_thread(id))))
            })))
            .child(v_flex().children(stop.frames().iter().map(|frame| {
                let id = frame.id;
                Button::new(("frame", id as usize)).ghost().xsmall().min_w_0().justify_start()
                    .tooltip(frame.name.clone()).label(frame.name.clone()).font_family(mono.clone())
                    .selected(Some(id) == stop.selected_frame)
                    .disabled(historical || Some(id) == stop.selected_frame)
                    .on_click(cx.listener(move |this, _, _, cx| this.apply(cx, |session| session.select_frame(id))))
            })));
        let Some(frame) = active else { return panel };
        let source = frame.source.as_ref().and_then(|source| source.path.clone())
            .filter(|path| path.is_absolute() && frame.line > 0 && self.current_debug_source_context());
        let line = frame.line;
        panel = panel.child(div().text_sm().font_family(mono.clone()).text_color(muted).child(format!("Frame PC {}",
            frame.instruction_pointer_reference.as_deref().unwrap_or("unavailable"))))
            .when_some(source, |panel, path| panel.child(Button::new("open-debug-source").ghost().xsmall()
                .min_w_0().justify_start().tooltip(format!("{}:{line}", path.display()))
                .label(format!("{}:{line}", path.display()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.current_debug_source_context() && this.session.as_ref().is_some_and(|session| session.permits_source(&path)) {
                        cx.emit(DebugAction::OpenSource(path.clone(), line));
                    }
                }))));
        if !historical && self.current_debug_source_context() {
            match self.session.as_ref().unwrap().binding() {
                Ok(binding) => {
                    panel = panel.child(Button::new("show-debug-address").ghost().xsmall().justify_start()
                        .label(format!("Show VA {:#x}", binding.va))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.current_debug_source_context() && let Some(session) = &this.session
                                && let Ok(binding) = session.binding()
                            {
                                cx.emit(DebugAction::ShowAddress(binding.path, binding.va, binding.digest));
                            }
                        })));
                }
                Err(error) => panel = panel.child(div().text_sm().text_color(muted)
                    .child(format!("Static address unavailable · {error:#}"))),
            }
        }
        if let Some(data) = stop.active_data() {
            let mut variable_index = 0usize;
            for scope in &data.scopes {
                panel = panel.child(div().text_sm().font_weight(FontWeight::MEDIUM).child(scope.name.clone()));
                let reference = scope.variables_reference;
                if let Some(values) = data.values.get(&reference) {
                    let mut pending: Vec<_> = values.iter().rev().map(|value| (value, 0)).collect();
                    let mut seen = BTreeSet::from([reference]);
                    while let Some((value, depth)) = pending.pop() {
                        let label = format!("{} = {}", value.name, value.value);
                        let reference = value.variables_reference;
                        let observation = ("debug-variable-value", variable_index);
                        variable_index += 1;
                        let row = h_flex().gap_1().pl(px(depth as f32 * 12.)).min_w_0()
                            .child(div().id(observation).role(Role::Label).test_support().aria_label(label.clone())
                                .text_sm().font_family(mono.clone()).min_w_0().child(label));
                        if reference > 0 && seen.insert(reference) {
                            if let Some(values) = data.values.get(&reference) {
                                pending.extend(values.iter().rev().map(|value| (value, depth + 1)));
                            } else if !historical {
                                panel = panel.child(row.child(Button::new(("expand-variable", reference as usize))
                                    .ghost().xsmall().label("Read Children").on_click(cx.listener(move |this, _, _, cx| {
                                        this.apply(cx, |session| session.read_scope(reference));
                                    }))));
                                continue;
                            }
                        }
                        panel = panel.child(row);
                    }
                } else if reference > 0 && !historical {
                    panel = panel.child(Button::new(("read-scope", reference as usize)).ghost().xsmall()
                        .justify_start().label("Read Scope")
                        .on_click(cx.listener(move |this, _, _, cx| this.apply(cx, |session| session.read_scope(reference)))));
                }
            }
            if let Some(memory) = &data.memory {
                panel = panel.child(div().text_sm().text_color(muted).child(format!(
                    "{} bytes read · {} unreadable · {} not returned", memory.data.len(), memory.unreadable, memory.unreported)))
                    .child(div().id("debug-memory").w_full().min_w_0()
                        .child(v_flex().flex_none().whitespace_nowrap().font_family(mono.clone())
                            .text_size(cx.theme().mono_font_size).line_height(px(26.))
                            .child(div().text_color(muted).child(format!("Memory at {}", memory.address)))
                            .children(memory.data.chunks(16).enumerate().map(|(i, row)| {
                                div().child(memory_row(i * 16, row))
                            }))).overflow_x_scrollbar());
            }
        }
        if !historical && self.session.as_ref().is_some_and(|s| s.capabilities.supports_read_memory_request) {
            panel = panel.child(h_flex().gap_1().flex_wrap()
                .child(div().w_24().child(Input::new(&self.byte_count).small()))
                .child(Button::new("read-memory").ghost().xsmall().label("Read PC Memory")
                    .disabled(frame.instruction_pointer_reference.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.read_memory(cx))))
                .child(self.dump_toggle(cx))).child(self.dump_controls(cx));
        } else if !historical {
            panel = panel.child(div().text_sm().text_color(muted).child("Memory reads unavailable for this adapter."));
        }
        panel
    }
}

fn environment_status(status: SessionStatus, id: String, cx: &Context<DebugPanel>) -> impl IntoElement {
    let panel = v_flex().gap_1().text_sm().text_color(cx.theme().muted_foreground);
    let unconfirmed = matches!(&status, SessionStatus::Unconfirmed(_));
    let (label, report) = match status {
        SessionStatus::Starting => ("Starting environment", None),
        SessionStatus::Running => ("Environment running", None),
        SessionStatus::Stopping => ("Waiting for environment cleanup", None),
        SessionStatus::Finished(report) => ("Environment finished", Some(report)),
        SessionStatus::Unconfirmed(report) => ("Environment stop unconfirmed", Some(report)),
    };
    let panel = panel.when(unconfirmed, |panel| {
        panel.child(div().child(format!("Session {id}")))
    });
    panel.child(div().child(label)).when_some(report, |panel, report| {
        let detail = match report.cause {
            revers_environments::ExitCause::Exited => "Target exited",
            revers_environments::ExitCause::Stopped => "Stopped",
            revers_environments::ExitCause::TimedOut => "Timed out",
            revers_environments::ExitCause::Failed => "Execution failed",
            revers_environments::ExitCause::Unknown => "Target outcome unknown",
        };
        let detail = report.exit_code.map_or_else(|| detail.to_owned(), |code| format!("{detail} · Exit code {code}"));
        let cleanup = match report.cleanup {
            Cleanup::Confirmed => "Cleanup confirmed".into(),
            Cleanup::Failed(error) => format!("Cleanup failed · {error}"),
            Cleanup::Unconfirmed => "Cleanup unconfirmed".into(),
        };
        let error = report.error.filter(|error| {
            error.kind != revers_environments::ErrorKind::Cancelled || unconfirmed
        });
        panel.child(div().child(detail)).child(div().child(cleanup))
            .when_some(error, |panel, error| panel.child(div().child(error.to_string())))
            .when_some(report.results_dir, |panel, path| panel.child(div().child(format!("Results {}", path.display()))))
    })
}

fn tool(id: impl Into<ElementId>, icon: IconName, label: &'static str) -> Button {
    Button::new(id).ghost().xsmall().compact().size(px(24.))
        .icon(Icon::new(icon).size(px(14.))).tooltip(label).accessibility_label(label)
}

fn memory_row(offset: usize, bytes: &[u8]) -> String {
    let mut row = format!("+{offset:04x}  ");
    for i in 0..16 {
        if i == 8 {
            row.push(' ');
        }
        if let Some(byte) = bytes.get(i) {
            let _ = write!(row, "{byte:02x} ");
        } else {
            row.push_str("   ");
        }
    }
    row.push_str(" |");
    row.extend(bytes.iter().map(|&byte| if (b' '..=b'~').contains(&byte) { char::from(byte) } else { '.' }));
    row.push('|');
    row
}

#[cfg(test)]
mod tests {
    use super::memory_row;

    #[test]
    fn memory_rows_align_a_short_tail_without_inventing_bytes() {
        let full = memory_row(0, b"ABCDEFGHIJKLMNOP");
        let tail = memory_row(16, &[b'Q', 0x00, 0x80, b'~']);
        assert_eq!(full, "+0000  41 42 43 44 45 46 47 48  49 4a 4b 4c 4d 4e 4f 50  |ABCDEFGHIJKLMNOP|");
        assert_eq!(tail.find('|'), full.find('|'));
        let (hex, ascii) = tail.split_once('|').unwrap();
        assert_eq!(hex.trim_end(), "+0010  51 00 80 7e");
        assert_eq!(ascii, "Q..~|");
    }
}

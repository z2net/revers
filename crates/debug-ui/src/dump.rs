use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use revers_debug::{DumpFile, DumpId};

use super::*;

struct Job {
    id: DumpId,
    file: Option<DumpFile>,
}

pub(super) struct MemoryDump {
    expanded: bool,
    toggle_focus: FocusHandle,
    address: Entity<InputState>,
    offset: Entity<InputState>,
    length: Entity<InputState>,
    job: Option<Job>,
    result: Option<(String, bool)>,
}

impl MemoryDump {
    pub(super) fn new(window: &mut Window, cx: &mut Context<DebugPanel>) -> Self {
        Self {
            expanded: false,
            toggle_focus: cx.focus_handle(),
            address: cx.new(|cx| InputState::new(window, cx).placeholder("0x…")),
            offset: cx.new(|cx| InputState::new(window, cx).default_value("0")),
            length: cx.new(|cx| InputState::new(window, cx).placeholder("Byte count")),
            job: None,
            result: None,
        }
    }

    fn active(&self, id: DumpId) -> bool {
        self.job.as_ref().is_some_and(|job| job.id == id)
    }
}

impl DebugPanel {
    pub fn show_memory_dump_from_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dump.expanded && self.dump_available() {
            self.dump.expanded = true;
            if self.dump.address.read(cx).value().is_empty() {
                self.use_dump_pc(window, cx);
            }
            cx.notify();
        }
    }

    pub fn save_memory_dump_from_keyboard(&mut self, cx: &mut Context<Self>) {
        if self.dump_form_visible() && self.session.as_ref().is_some_and(Session::can_dump_memory) {
            self.choose_dump_file(cx);
        }
    }

    pub(super) fn dump_form_visible(&self) -> bool {
        self.dump.expanded && self.dump_available()
    }

    fn dump_available(&self) -> bool {
        self.historical.is_none() && self.session.as_ref().is_some_and(|session| {
            session.capabilities.supports_read_memory_request
                && session.active_stop().and_then(|stop| stop.active_frame()).is_some()
        })
    }

    pub(super) fn dump_toggle(&self, cx: &mut Context<Self>) -> Button {
        Button::new("memory-dump").ghost().xsmall().label("Memory Dump")
            .selected(self.dump.expanded)
            .track_focus(&self.dump.toggle_focus)
            .on_click(cx.listener(|this, _, window, cx| {
                this.dump.expanded = !this.dump.expanded;
                if !this.dump.expanded {
                    this.dump.toggle_focus.focus(window, cx);
                } else if this.dump.address.read(cx).value().is_empty() {
                    this.use_dump_pc(window, cx);
                }
                cx.notify();
            }))
    }

    pub(super) fn dump_controls(&self, cx: &mut Context<Self>) -> Div {
        let enabled = self.connection.is_some() && self.session.as_ref().is_some_and(Session::can_dump_memory);
        let busy = self.dump.job.is_some();
        v_flex().gap_1()
            .when(self.dump.expanded, |panel| {
                panel.child(h_flex().gap_1().flex_wrap()
                    .child(v_flex().min_w(px(184.)).child(div().text_sm().child("Runtime address"))
                        .child(Input::new(&self.dump.address).small().disabled(busy).aria_label("Runtime address")))
                    .child(v_flex().w(px(112.)).child(div().text_sm().child("Byte offset"))
                        .child(Input::new(&self.dump.offset).small().disabled(busy).aria_label("Byte offset")))
                    .child(v_flex().w(px(112.)).child(div().text_sm().child("Length in bytes"))
                        .child(Input::new(&self.dump.length).id("memory-dump-length").small().disabled(busy)
                            .aria_label("Length in bytes"))))
                    .child(h_flex().gap_1().flex_wrap()
                        .child(Button::new("use-memory-dump-pc").ghost().xsmall().label("Use Current PC").disabled(busy
                                || self.session.as_ref().and_then(Session::active_stop).and_then(|stop| stop.active_frame())
                                    .and_then(|frame| frame.instruction_pointer_reference.as_ref()).is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.use_dump_pc(window, cx))))
                        .child(Button::new("save-memory-dump").ghost().xsmall().label("Save Memory Dump…")
                            .disabled(!enabled || busy).on_click(cx.listener(|this, _, _, cx| this.choose_dump_file(cx)))))
                    .when(!enabled, |panel| panel.child(div().text_sm().text_color(cx.theme().muted_foreground)
                        .child("Saving memory requires a live stop with all threads stopped.")))
                    .child(self.dump_feedback(cx))
            })
    }

    pub(super) fn dump_feedback(&self, cx: &mut Context<Self>) -> Div {
        let progress = self.dump.job.as_ref().and_then(|job| self.session.as_ref()?.memory_dump_progress(job.id).ok());
        v_flex().gap_1()
            .when_some(progress, |panel, progress| {
                panel.child(h_flex().gap_1().flex_wrap()
                    .child(div().text_sm().child(format!(
                        "{:#x} · offset {} · {} of {} bytes",
                        progress.address, progress.offset, progress.written, progress.length
                    )))
                    .child(Button::new("cancel-memory-dump").ghost().xsmall().label("Cancel Dump")
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_dump("Memory dump canceled", cx)))))
            })
            .when_some(self.dump.result.as_ref(), |panel, (message, error)| {
                let color = if *error { cx.theme().danger } else { cx.theme().foreground };
                panel.child(div().id("memory-dump-result").role(Role::Status).test_support().aria_label(message.clone())
                    .child(div().w_full().min_w_0().overflow_x_scrollbar()
                        .child(div().whitespace_nowrap().text_sm().text_color(color).child(message.clone()))))
            })
    }

    fn use_dump_pc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reference) = self.session.as_ref().and_then(Session::active_stop).and_then(|stop| stop.active_frame())
            .and_then(|frame| frame.instruction_pointer_reference.clone())
        {
            self.dump.address.update(cx, |input, cx| input.set_value(reference, window, cx));
        }
    }

    fn choose_dump_file(&mut self, cx: &mut Context<Self>) {
        if self.dump.job.is_some() || self.historical.is_some() || self.connection.is_none() {
            return;
        }
        let range = (|| {
            let address = self.dump.address.read(cx).value();
            let reference = address.trim().strip_prefix("0x").or_else(|| address.trim().strip_prefix("0X"))
                .and_then(|digits| u64::from_str_radix(digits, 16).ok()).context("Enter a hexadecimal runtime address")?;
            let offset = self.dump.offset.read(cx).value().trim().parse().context("Enter a signed offset in bytes")?;
            let length = self.dump.length.read(cx).value().trim().parse().context("Enter a byte count")?;
            self.session.as_mut().context("Start the debugger first")?.begin_memory_dump(reference, offset, length)
        })();
        let id = match range {
            Ok(id) => id,
            Err(error) => return self.dump_error(error, cx),
        };
        self.dump.job = Some(Job { id, file: None });
        self.dump.result = None;
        let picker = cx.prompt_for_new_path(&self.root, Some("memory.bin"));
        cx.spawn(async move |entity, cx| {
            let result = picker.await;
            let _ = entity.update(cx, |panel, cx| {
                if !panel.dump.active(id) {
                    return;
                }
                match result {
                    Ok(Ok(Some(path))) => panel.create_dump_file(id, path, cx),
                    Ok(Err(error)) => panel.dump_error(error, cx),
                    _ => panel.cancel_dump("Memory dump canceled", cx),
                }
            });
        }).detach();
        cx.notify();
    }

    fn create_dump_file(&mut self, id: DumpId, path: PathBuf, cx: &mut Context<Self>) {
        if let Err(error) = self.session.as_ref().unwrap().memory_dump_progress(id) {
            return self.dump_error(error, cx);
        }
        let task = cx.background_spawn(async move { DumpFile::create(id, path) });
        cx.spawn(async move |entity, cx| {
            let result = task.await;
            let _ = entity.update(cx, |panel, cx| {
                if panel.dump.active(id) {
                    match result {
                        Ok(file) => panel.request_dump_block(id, file, cx),
                        Err(error) => panel.dump_error(error, cx),
                    }
                }
            });
        }).detach();
    }

    fn request_dump_block(&mut self, id: DumpId, file: DumpFile, cx: &mut Context<Self>) {
        match self.session.as_mut().unwrap().request_dump_chunk(id) {
            Ok(()) => {
                self.dump.job.as_mut().unwrap().file = Some(file);
                self.flush();
                self.refresh_dump(cx);
                cx.notify();
            }
            Err(error) => self.dump_error(error, cx),
        }
    }

    pub(super) fn refresh_dump(&mut self, cx: &mut Context<Self>) {
        let Some(job) = &mut self.dump.job else { return };
        let id = job.id;
        let Some(session) = self.session.as_mut() else { return self.cancel_dump("The debug session closed", cx) };
        let chunk = match session.take_dump_chunk(id) {
            Ok(Some(chunk)) => chunk,
            Ok(None) => return,
            Err(error) => return self.dump_error(error, cx),
        };
        let mut file = job.file.take().expect("a memory request owns a destination file");
        let task = cx.background_spawn(async move {
            file.write(chunk)?;
            Ok::<_, anyhow::Error>(file)
        });
        cx.spawn(async move |entity, cx| {
            let result = task.await;
            let _ = entity.update(cx, |panel, cx| {
                if panel.dump.active(id) {
                    match result {
                        Ok(file) => panel.finish_dump_block(id, file, cx),
                        Err(error) => panel.dump_error(error, cx),
                    }
                }
            });
        }).detach();
    }

    fn finish_dump_block(&mut self, id: DumpId, file: DumpFile, cx: &mut Context<Self>) {
        let progress = match self.session.as_mut().unwrap().dump_chunk_written(id) {
            Ok(progress) => progress,
            Err(error) => return self.dump_error(error, cx),
        };
        if progress.written < progress.length {
            return self.request_dump_block(id, file, cx);
        }
        let task = cx.background_spawn(async move { file.prepare(progress.length) });
        cx.spawn(async move |entity, cx| {
            let prepared = task.await;
            let _ = entity.update(cx, |panel, cx| {
                if !panel.dump.active(id) {
                    return;
                }
                match prepared.and_then(|file| panel.session.as_mut().unwrap().publish_memory_dump(id, file)) {
                    Ok((progress, path)) => {
                        panel.dump.job = None;
                        panel.dump.result = Some((format!(
                            "Saved {} bytes at {:#x} · offset {} · {}",
                            progress.length, progress.address, progress.offset, path.display()
                        ), false));
                        cx.notify();
                    }
                    Err(error) => panel.dump_error(error, cx),
                }
            });
        }).detach();
        cx.notify();
    }

    pub(super) fn cancel_dump(&mut self, reason: &str, cx: &mut Context<Self>) {
        if let Some(job) = self.dump.job.take() {
            if let Some(session) = self.session.as_mut() {
                session.cancel_memory_dump(job.id);
            }
            self.dump.result = Some((reason.into(), false));
            cx.notify();
        }
    }

    fn dump_error(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.cancel_dump("Memory dump stopped", cx);
        self.dump.result = Some((format!("Memory dump: {error:#}"), true));
        cx.notify();
    }

    pub(super) fn reset_dump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_dump("The debug session changed", cx);
        self.dump.expanded = false;
        self.dump.result = None;
        self.dump.address.update(cx, |input, cx| input.set_value("", window, cx));
    }
}

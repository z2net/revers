use anyhow::{Context as _, Result, ensure};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::*;
use revers_agents::{Limits, Profile};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct ProfileForm {
    name: Entity<InputState>,
    executable: Entity<InputState>,
    arguments: Entity<InputState>,
    environment: Entity<InputState>,
    limits: Entity<InputState>,
    pub terminal: bool,
}

impl ProfileForm {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            name: field("Harness name", "", window, cx),
            executable: field("Absolute executable path", "", window, cx),
            arguments: field("Arguments as a JSON array", "[]", window, cx),
            environment: field("Environment overrides as a JSON object", "{}", window, cx),
            limits: field("Session budgets as a JSON object", "{}", window, cx),
            terminal: false,
        }
    }

    pub fn profile(&self, cx: &App) -> Result<Profile> {
        let name = self.name.read(cx).value().trim().to_owned();
        let executable = PathBuf::from(self.executable.read(cx).value().trim());
        ensure!(!name.is_empty(), "Enter a harness name");
        ensure!(executable.is_absolute(), "Enter an absolute executable path");
        let limits = Limits::default();
        let custom: Value = serde_json::from_str(&self.limits.read(cx).value()).context("Invalid budgets JSON")?;
        let custom = custom.as_object().context("Budgets must be a JSON object")?;
        for key in custom.keys() {
            ensure!(matches!(key.as_str(), "frameBytes" | "historyBytes" | "terminalBytes" | "terminals" | "timeoutSeconds"),
                "Unknown session budget: {key}");
        }
        let value = |key: &str, default| -> Result<usize> {
            custom.get(key).map(|value| {
                let unsigned = value.as_u64().with_context(|| format!("{key} must be a nonnegative integer"))?;
                usize::try_from(unsigned).with_context(|| format!("{key} exceeds this platform's size limit"))
            }).unwrap_or(Ok(default))
        };
        Ok(Profile {
            name, executable,
            args: serde_json::from_str(&self.arguments.read(cx).value()).context("Arguments must be a JSON string array")?,
            env: serde_json::from_str(&self.environment.read(cx).value()).context("Environment must map names to strings")?,
            terminal: self.terminal,
            limits: Limits {
                frame_bytes: value("frameBytes", limits.frame_bytes)?,
                history_bytes: value("historyBytes", limits.history_bytes)?,
                terminal_bytes: value("terminalBytes", limits.terminal_bytes)?,
                terminals: value("terminals", limits.terminals)?,
                control_timeout: Duration::from_secs(value("timeoutSeconds", limits.control_timeout.as_secs() as usize)? as u64),
            },
        })
    }

    pub fn set_executable(&mut self, path: &Path, window: &mut Window, cx: &mut App) {
        self.executable.update(cx, |input, cx| input.set_value(path.display().to_string(), window, cx));
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    pub fn render(&self, picker: impl IntoElement, cx: &App) -> impl IntoElement {
        let label = |text| div().text_sm().text_color(cx.theme().muted_foreground).child(text);
        v_flex().gap_2()
            .child(v_flex().gap_1().child(label("Harness name")).child(Input::new(&self.name).small()))
            .child(v_flex().gap_1().child(label("Executable"))
                .child(h_flex().gap_1().child(div().flex_1().min_w_0().child(Input::new(&self.executable).small()))
                    .child(picker)))
            .child(v_flex().gap_1().child(label("Arguments")).child(Input::new(&self.arguments).small()))
            .child(v_flex().gap_1().child(label("Environment overrides")).child(Input::new(&self.environment).small()))
            .child(v_flex().gap_1().child(label("Session budgets")).child(Input::new(&self.limits).small())
                .child(label("frameBytes, historyBytes, terminalBytes, terminals, timeoutSeconds")))
    }
}

fn field(placeholder: &str, value: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder.to_owned()).default_value(value.to_owned()))
}

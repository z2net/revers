mod environments;
mod languages;
mod page;
mod storage;
mod zed_preferences;
#[cfg(test)]
mod tests;

use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, ensure};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

pub use environments::{EnvironmentChange, EnvironmentMode, EnvironmentProfile};
pub(crate) use environments::{EnvironmentChoice, EnvironmentDestination, WINDOWS_PSE_NAME, read_environment_profile,
    windows_pse_review};
pub use languages::{
    Binding, BindingKind, BuiltinLanguage, ExtensionChange, ExtensionManifest, InstallPreview, InstalledExtension,
    LanguagePolicy, read_manifest,
};
pub use page::SettingsPage;

const EDITOR_FONT_SIZE_RANGE: RangeInclusive<f32> = 6. ..=100.;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupView {
    #[default]
    Welcome,
    Editor,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct EditorPreferences {
    pub font_size_px: f32,
    pub tab_columns: usize,
    pub soft_wrap: bool,
    pub line_numbers: bool,
}

impl Default for EditorPreferences {
    fn default() -> Self {
        Self { font_size_px: 16., tab_columns: 2, soft_wrap: true, line_numbers: true }
    }
}

impl EditorPreferences {
    fn validate(self) -> Result<()> {
        ensure!(EDITOR_FONT_SIZE_RANGE.contains(&self.font_size_px), "Editor font size must be from 6 to 100 px");
        ensure!(matches!(self.tab_columns, 2 | 4), "Tab size must be 2 or 4 columns");
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct SettingsFile {
    schema_version: u32,
    #[serde(default)]
    startup_view: StartupView,
    #[serde(default)]
    editor: EditorPreferences,
    #[serde(default)]
    extensions: LanguagePolicy,
    #[serde(default)]
    environments: environments::EnvironmentSettings,
}

impl Default for SettingsFile {
    fn default() -> Self {
        Self { schema_version: 1, startup_view: Default::default(), editor: Default::default(),
            extensions: Default::default(), environments: Default::default() }
    }
}

impl SettingsFile {
    fn validate(&self) -> Result<()> {
        ensure!(self.schema_version == 1, "Unsupported settings version {}", self.schema_version);
        self.editor.validate()?;
        self.extensions.validate()
    }
}

pub enum SettingsChange {
    Startup(StartupView),
    Preferences { startup: StartupView, editor: EditorPreferences },
    Extension(ExtensionChange),
    Environment(EnvironmentChange),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsStatus {
    Ready,
    Saving,
    Error(String),
}

pub struct LoadedSettings {
    path: Option<PathBuf>,
    file: SettingsFile,
    persisted: bool,
    status: SettingsStatus,
}

impl LoadedSettings {
    pub fn transient(startup_view: StartupView) -> Self {
        Self { path: None, file: SettingsFile { startup_view, ..SettingsFile::default() },
            persisted: false, status: SettingsStatus::Ready }
    }
}

pub fn load_startup() -> LoadedSettings {
    match storage::profile_path() {
        Ok(path) => load_at(path),
        Err(error) => LoadedSettings { status: SettingsStatus::Error(format!("{error:#}")),
            ..LoadedSettings::transient(StartupView::Welcome) },
    }
}

pub fn load_at(path: PathBuf) -> LoadedSettings {
    match storage::load(&path) {
        Ok(file) => LoadedSettings { path: Some(path), persisted: file.is_some(), file: file.unwrap_or_default(),
            status: SettingsStatus::Ready },
        Err(error) => LoadedSettings { path: Some(path), file: SettingsFile::default(), persisted: false,
            status: SettingsStatus::Error(format!("{error:#}")) },
    }
}

pub struct WorkspaceSettings {
    path: Option<PathBuf>,
    file: Arc<SettingsFile>,
    persisted: bool,
    needs_reload: bool,
    status: SettingsStatus,
}

impl WorkspaceSettings {
    pub fn new(loaded: LoadedSettings) -> Self {
        Self { path: loaded.path, file: Arc::new(loaded.file), persisted: loaded.persisted,
            needs_reload: matches!(loaded.status, SettingsStatus::Error(_)), status: loaded.status }
    }

    pub fn startup_view(&self) -> StartupView {
        self.file.startup_view
    }

    pub(crate) fn configuration_directory(&self) -> Option<&std::path::Path> {
        self.path.as_deref().and_then(std::path::Path::parent)
    }

    pub fn editor(&self) -> &EditorPreferences {
        &self.file.editor
    }

    pub fn languages(&self) -> &LanguagePolicy {
        &self.file.extensions
    }

    pub(crate) fn environments(&self) -> Option<&environments::EnvironmentRegistry> {
        match &self.file.environments {
            environments::EnvironmentSettings::Known(registry) => Some(registry),
            environments::EnvironmentSettings::Unavailable(_) => None,
        }
    }

    pub(crate) fn environment_choice(&self, mode: EnvironmentMode) -> EnvironmentChoice {
        if self.needs_reload {
            let reason = match &self.status {
                SettingsStatus::Error(reason) => reason.clone(),
                _ => "Reload settings before running.".into(),
            };
            return EnvironmentChoice::Unavailable {
                name: self.environments().and_then(|registry| registry.selection(mode)).unwrap_or("Settings").to_owned(),
                reason,
            };
        }
        match self.environments() {
            Some(registry) => registry.choice(mode),
            None => EnvironmentChoice::Unavailable {
                name: "Environment settings".into(), reason: "The saved environment settings have an unsupported format.".into(),
            },
        }
    }

    pub fn status(&self) -> &SettingsStatus {
        &self.status
    }

    pub fn can_write(&self) -> bool {
        self.path.is_some() && !self.needs_reload && self.status != SettingsStatus::Saving
    }

    fn can_reload(&self) -> bool {
        self.path.is_some() && self.status != SettingsStatus::Saving
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.status == SettingsStatus::Saving {
            return;
        }
        let Some(path) = self.path.clone() else { return };
        let read = cx.background_spawn(async move { storage::load(&path) });
        self.status = SettingsStatus::Saving;
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(file) => {
                        this.persisted = file.is_some();
                        this.file = Arc::new(file.unwrap_or_default());
                        this.status = SettingsStatus::Ready;
                        this.needs_reload = false;
                    }
                    Err(error) => {
                        this.status = SettingsStatus::Error(format!("{error:#}"));
                        this.needs_reload = true;
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub fn submit(&mut self, change: SettingsChange, cx: &mut Context<Self>) -> bool {
        if self.status == SettingsStatus::Saving || self.needs_reload {
            return false;
        }
        let Some(path) = self.path.clone() else {
            self.status = SettingsStatus::Error("No writable settings location is available.".into());
            cx.notify();
            return false;
        };
        let base = self.file.clone();
        let persisted = self.persisted;
        let write = cx.background_spawn(async move {
            let mut next = (*base).clone();
            match change {
                SettingsChange::Startup(startup) => next.startup_view = startup,
                SettingsChange::Preferences { startup, editor } => {
                    editor.validate()?;
                    next.startup_view = startup;
                    next.editor = editor;
                }
                SettingsChange::Extension(change) => next.extensions.apply(change)?,
                SettingsChange::Environment(change) => match &mut next.environments {
                    environments::EnvironmentSettings::Known(registry) => registry.apply(change)?,
                    environments::EnvironmentSettings::Unavailable(_) => {
                        anyhow::bail!("The saved environment settings have an unsupported format.");
                    }
                },
            }
            storage::commit(&path, persisted.then_some(base.as_ref()), &next)?;
            Ok::<_, anyhow::Error>(next)
        });
        self.status = SettingsStatus::Saving;
        cx.spawn(async move |this, cx| {
            let result = write.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(next) => {
                        this.file = Arc::new(next);
                        this.persisted = true;
                        this.status = SettingsStatus::Ready;
                    }
                    Err(error) => this.status = SettingsStatus::Error(format!("{error:#}")),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
        true
    }
}

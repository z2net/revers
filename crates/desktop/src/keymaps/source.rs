use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::catalog::{ASSETS, IMPORT_LIMIT, ProfileChoice, REVISION, ZedBase};
use crate::editor::keymap::ClipboardPolicy;
use crate::scoped_files::ScopedRoot;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct KeyboardSettings {
    base: Option<ZedBase>,
    vim: Option<bool>,
    helix: Option<bool>,
    disable_ai: Option<bool>,
    clipboard: Option<ClipboardPolicy>,
}

impl KeyboardSettings {
    pub(crate) fn apply(&self, choice: &mut ProfileChoice) {
        if let Some(base) = self.base {
            choice.base = base;
            choice.include_revers_defaults = base != ZedBase::None;
        }
        if let Some(value) = self.vim { choice.vim = value }
        if let Some(value) = self.helix { choice.helix = value }
        if let Some(value) = self.disable_ai { choice.disable_ai = value }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum SourceKind {
    Official { revision: String },
    Local,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourceBundle {
    pub kind: Option<SourceKind>,
    pub assets: BTreeMap<String, String>,
    pub issues: BTreeMap<String, String>,
    pub user_keymap: Option<String>,
    pub settings: Option<KeyboardSettings>,
}

impl SourceBundle {
    pub(crate) fn editor_clipboard(&self) -> ClipboardPolicy {
        self.settings.as_ref().and_then(|settings| settings.clipboard).unwrap_or_default()
    }

    pub(crate) fn remaining(&self) -> u64 {
        let used = self.assets.values().map(|text| text.len() as u64).sum::<u64>()
            .saturating_add(self.user_keymap.as_ref().map_or(0, |text| text.len() as u64));
        IMPORT_LIMIT.saturating_sub(used)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let bytes = self.assets.values().map(|text| text.len() as u64).sum::<u64>()
            .saturating_add(self.user_keymap.as_ref().map_or(0, |text| text.len() as u64));
        ensure!(bytes <= IMPORT_LIMIT, "Keymap sources exceed the 16 MiB import limit");
        ensure!(self.assets.keys().chain(self.issues.keys()).all(|path| ASSETS.iter().any(|asset| asset.path == path)),
            "Keymap snapshot contains an unknown asset");
        if let Some(SourceKind::Official { revision }) = &self.kind {
            ensure!(revision == REVISION && self.assets.len() == ASSETS.len() && self.issues.is_empty(),
                "Official keymap snapshot is incomplete or from a different revision");
        }
        Ok(())
    }

    pub(crate) fn read_local(root: &Path) -> Result<Self> {
        require_local_path(root)?;
        let tree = root.join("assets/keymaps");
        let scoped = match ScopedRoot::open(&tree) {
            Ok(directory) => directory,
            Err(error) if error.kind() == ErrorKind::NotFound => ScopedRoot::open(root)?,
            Err(error) => return Err(error).context("Cannot open the selected keymap source directory"),
        };
        let mut bundle = Self { kind: Some(SourceKind::Local), ..Self::default() };
        for asset in ASSETS {
            match read_file(&scoped, Path::new(asset.path), bundle.remaining()) {
                Ok(text) => { bundle.assets.insert(asset.path.into(), text); }
                Err(error) => { bundle.issues.insert(asset.path.into(), format!("{error:#}")); }
            }
        }
        Ok(bundle)
    }

    pub(crate) async fn download() -> Result<Self> {
        let client = reqwest::Client::builder().https_only(true).redirect(reqwest::redirect::Policy::none())
            .referer(false).timeout(Duration::from_secs(30)).build().context("Cannot initialize the keymap download")?;
        let mut bundle = Self { kind: Some(SourceKind::Official { revision: REVISION.into() }), ..Self::default() };
        for asset in ASSETS {
            let mut response = client.get(asset.url()).send().await.with_context(|| format!("Download {}", asset.path))?;
            ensure!(response.status() == reqwest::StatusCode::OK, "{} returned HTTP {}", asset.path, response.status());
            let limit = bundle.remaining();
            ensure!(response.content_length().is_none_or(|length| length <= limit), "Keymap sources exceed the 16 MiB import limit");
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.with_context(|| format!("Read {}", asset.path))? {
                ensure!(chunk.len() as u64 <= limit.saturating_sub(bytes.len() as u64),
                    "Keymap sources exceed the 16 MiB import limit");
                bytes.extend_from_slice(&chunk);
            }
            let text = String::from_utf8(bytes).with_context(|| format!("{} is not UTF-8", asset.path))?;
            let parsed = crate::zed_jsonc::parse_ordered(&text).with_context(|| format!("{} is not JSONC", asset.path))?;
            ensure!(parsed.as_ref().and_then(|value| value.as_array()).is_some_and(|array| !array.elements.is_empty()),
                "{} does not contain keymap sections", asset.path);
            bundle.assets.insert(asset.path.into(), text);
        }
        bundle.validate()?;
        Ok(bundle)
    }
}

pub(crate) fn read_user_keymap(file: &Path, limit: u64) -> Result<String> {
    read_selected(file, limit).context("Cannot read the selected keymap.json")
}

pub(crate) fn read_keyboard_settings(file: &Path) -> Result<KeyboardSettings> {
    let text = read_selected(file, IMPORT_LIMIT).context("Cannot read the selected settings.json")?;
    let mut settings = KeyboardSettings::default();
    let root = crate::zed_jsonc::parse_ordered(&text)?;
    let Some(root) = root.as_ref() else { return Ok(settings) };
    let root = root.as_object().context("Settings must be a JSONC object")?;
    let mut seen = BTreeSet::new();
    for property in &root.properties {
        let name = property.name.as_str();
        if !matches!(name, "base_keymap" | "vim_mode" | "helix_mode" | "disable_ai" | "vim") { continue }
        ensure!(seen.insert(name), "Duplicate keyboard setting {name}");
        if name == "base_keymap" {
            let base = property.value.as_string_lit().context("base_keymap must name a Zed profile")?;
            settings.base = Some(serde_json::from_value(serde_json::Value::String(base.value.to_string()))
                .context("Unsupported Zed base_keymap")?);
        } else if name == "vim" {
            let vim = property.value.as_object().context("vim must be a settings object")?;
            let mut clipboard = vim.properties.iter().filter(|property| property.name.as_str() == "use_system_clipboard");
            if let Some(policy) = clipboard.next() {
                ensure!(clipboard.next().is_none(), "Duplicate keyboard setting vim.use_system_clipboard");
                let policy = policy.value.as_string_lit().context("vim.use_system_clipboard must be a string")?;
                settings.clipboard = Some(serde_json::from_value(serde_json::Value::String(policy.value.to_string()))
                    .context("vim.use_system_clipboard must be always, never, or on_yank")?);
            }
        } else {
            let value = Some(property.value.as_boolean_lit().with_context(|| format!("{name} must be a boolean"))?.value);
            match name {
                "vim_mode" => settings.vim = value,
                "helix_mode" => settings.helix = value,
                "disable_ai" => settings.disable_ai = value,
                _ => {}
            }
        }
    }
    Ok(settings)
}

fn read_selected(path: &Path, limit: u64) -> Result<String> {
    require_local_path(path)?;
    let parent = path.parent().context("The selected file has no parent directory")?;
    let name = path.file_name().context("The selected file has no filename")?;
    read_file(&ScopedRoot::open(parent)?, Path::new(name), limit)
}

pub(super) fn require_local_path(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), "Choose an absolute local keymap path");
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        ensure!(matches!(path.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))),
            "Choose a local drive path for keymap import");
    }
    Ok(())
}

fn read_file(directory: &ScopedRoot, path: &Path, limit: u64) -> Result<String> {
    let mut file = directory.open_file(path)?;
    let before = file.metadata()?;
    ensure!(before.len() <= limit, "Keymap sources exceed the 16 MiB import limit");
    let mut bytes = Vec::new();
    (&mut file).take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Keymap sources exceed the 16 MiB import limit");
    let after = file.metadata()?;
    ensure!(before.len() == bytes.len() as u64 && after.len() == before.len()
        && after.modified()? == before.modified()?, "Keymap source changed while reading");
    String::from_utf8(bytes).context("Keymap source is not UTF-8")
}

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinLanguage {
    Rust, C, Cpp, Bash, Python, Json, Toml,
    #[serde(rename = "typescript")]
    TypeScript,
    #[serde(rename = "javascript")]
    JavaScript,
}

impl BuiltinLanguage {
    pub const ALL: [Self; 9] = [
        Self::Rust, Self::C, Self::Cpp, Self::Bash, Self::Python, Self::Json, Self::Toml, Self::TypeScript,
        Self::JavaScript,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Rust => "rust", Self::C => "c", Self::Cpp => "cpp", Self::Bash => "bash",
            Self::Python => "python", Self::Json => "json", Self::Toml => "toml",
            Self::TypeScript => "typescript", Self::JavaScript => "javascript",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "Rust", Self::C => "C", Self::Cpp => "C++", Self::Bash => "Bash",
            Self::Python => "Python", Self::Json => "JSON", Self::Toml => "TOML",
            Self::TypeScript => "TypeScript", Self::JavaScript => "JavaScript",
        }
    }

    pub fn suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &["rs"], Self::C => &["c", "h"], Self::Cpp => &["cpp", "hpp", "cc", "cxx"],
            Self::Bash => &["sh", "bash"], Self::Python => &["py"], Self::Json => &["json"],
            Self::Toml => &["toml"], Self::TypeScript => &["ts"], Self::JavaScript => &["js"],
        }
    }

    pub(crate) fn for_suffix(suffix: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|lang| lang.suffixes().iter().any(|value| suffix.eq_ignore_ascii_case(value)))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BindingKind {
    Filename, Suffix,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub kind: BindingKind,
    pub value: String,
    pub language: BuiltinLanguage,
}

impl Binding {
    fn key(&self) -> (BindingKind, String) {
        (self.kind, self.value.to_ascii_lowercase())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionManifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub bindings: Vec<Binding>,
}

impl ExtensionManifest {
    fn validate(&self) -> Result<()> {
        ensure!(self.schema_version == 1, "Unsupported extension manifest version {}", self.schema_version);
        ensure!(!self.id.is_empty() && self.id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()
            || matches!(c, b'.' | b'-')), "Use a lowercase extension ID with letters, digits, dots or hyphens");
        ensure!(!self.name.trim().is_empty() && !self.name.chars().any(char::is_control), "Enter an extension name");
        ensure!(!self.bindings.is_empty(), "Add at least one language binding");
        let mut keys = BTreeSet::new();
        for binding in &self.bindings {
            let value = &binding.value;
            ensure!(!value.trim().is_empty() && !matches!(value.as_str(), "." | "..")
                && !value.contains(['/', '\\', ':', '*', '?', '[', ']']) && !value.chars().any(char::is_control),
                "Invalid filename or suffix: {value}");
            let builtin = match binding.kind {
                BindingKind::Filename => Path::new(value).extension().and_then(|ext| ext.to_str()),
                BindingKind::Suffix => {
                    ensure!(!value.contains('.'), "Enter a suffix without a dot: {value}");
                    Some(value.as_str())
                }
            }.and_then(BuiltinLanguage::for_suffix);
            ensure!(builtin.is_none(), "This binding would replace a built-in language: {value}");
            ensure!(keys.insert(binding.key()), "Duplicate language binding: {value}");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledExtension {
    pub manifest: ExtensionManifest,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct LanguagePolicy {
    disabled_builtins: BTreeSet<BuiltinLanguage>,
    installed: Vec<InstalledExtension>,
}

pub enum ExtensionChange {
    SetBuiltinEnabled { language: BuiltinLanguage, enabled: bool },
    Install(ExtensionManifest),
    SetInstalledEnabled { id: String, enabled: bool },
    Remove { id: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallPreview {
    Ready,
    AlreadyInstalled,
}

pub fn read_manifest(path: &Path) -> Result<ExtensionManifest> {
    let manifest: ExtensionManifest = super::storage::read_json(path)?;
    manifest.validate()?;
    Ok(manifest)
}

impl LanguagePolicy {
    pub fn installed(&self) -> &[InstalledExtension] {
        &self.installed
    }

    pub fn is_builtin_enabled(&self, language: BuiltinLanguage) -> bool {
        !self.disabled_builtins.contains(&language)
    }

    pub fn language_for(&self, path: &Path) -> &'static str {
        self.builtin_for(path).map_or("text", BuiltinLanguage::id)
    }

    pub(crate) fn builtin_for(&self, path: &Path) -> Option<BuiltinLanguage> {
        let suffix = path.extension().and_then(|part| part.to_str());
        let name = path.file_name().and_then(|part| part.to_str());
        let bindings = || self.installed.iter().filter(|item| item.enabled).flat_map(|item| &item.manifest.bindings);
        let resolve = |kind, value: &str| {
            bindings().find(|binding| binding.kind == kind && binding.value.eq_ignore_ascii_case(value))
                .map(|binding| binding.language)
        };
        suffix.and_then(BuiltinLanguage::for_suffix)
            .or_else(|| name.and_then(|name| resolve(BindingKind::Filename, name)))
            .or_else(|| suffix.and_then(|suffix| resolve(BindingKind::Suffix, suffix)))
            .filter(|&language| self.is_builtin_enabled(language))
    }

    pub fn preview_install(&self, manifest: &ExtensionManifest) -> Result<InstallPreview> {
        manifest.validate()?;
        if let Some(item) = self.installed.iter().find(|item| item.manifest.id == manifest.id) {
            ensure!(item.manifest == *manifest, "An extension with ID {} is already installed", manifest.id);
            return Ok(InstallPreview::AlreadyInstalled);
        }
        let keys: BTreeSet<_> = manifest.bindings.iter().map(Binding::key).collect();
        for item in &self.installed {
            for binding in &item.manifest.bindings {
                ensure!(!keys.contains(&binding.key()), "Binding {} is already used by {}", binding.value, item.manifest.name);
            }
        }
        Ok(InstallPreview::Ready)
    }

    pub(super) fn validate(&self) -> Result<()> {
        let mut ids = BTreeSet::new();
        let mut keys = BTreeSet::new();
        for item in &self.installed {
            item.manifest.validate()?;
            ensure!(ids.insert(&item.manifest.id), "Duplicate extension ID: {}", item.manifest.id);
            for binding in &item.manifest.bindings {
                ensure!(keys.insert(binding.key()), "Duplicate language binding: {}", binding.value);
            }
        }
        Ok(())
    }

    pub(super) fn apply(&mut self, change: ExtensionChange) -> Result<()> {
        match change {
            ExtensionChange::SetBuiltinEnabled { language, enabled } => {
                if enabled { self.disabled_builtins.remove(&language); } else { self.disabled_builtins.insert(language); }
            }
            ExtensionChange::Install(manifest) => {
                if self.preview_install(&manifest)? == InstallPreview::Ready {
                    self.installed.push(InstalledExtension { manifest, enabled: true });
                }
            }
            ExtensionChange::SetInstalledEnabled { id, enabled } => {
                let item = self.installed.iter_mut().find(|item| item.manifest.id == id)
                    .with_context(|| format!("Extension is not installed: {id}"))?;
                item.enabled = enabled;
            }
            ExtensionChange::Remove { id } => self.installed.retain(|item| item.manifest.id != id),
        }
        Ok(())
    }
}

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use revers_environments::{EnvironmentError, Profile, ProfileConfig, ProfileReview, TrustStamp, WINDOWS_PSE_POLICY};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::storage;

pub(crate) const WINDOWS_PSE_NAME: &str = "Windows PSE";

pub(crate) fn windows_pse_review() -> Result<ProfileReview, EnvironmentError> {
    ProfileReview::windows_pse(WINDOWS_PSE_POLICY)
}

#[derive(Clone, Copy)]
pub enum EnvironmentMode {
    Run,
    Debug,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EnvironmentRegistry {
    profiles: BTreeMap<String, Value>,
    run: DestinationSelection,
    debug: DestinationSelection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    windows_pse: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum EnvironmentSettings {
    Known(EnvironmentRegistry),
    Unavailable(Value),
}

impl Default for EnvironmentSettings {
    fn default() -> Self {
        Self::Known(EnvironmentRegistry::default())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum DestinationSelection {
    Local,
    Isolated { name: String },
    WindowsPse,
}

impl Default for EnvironmentRegistry {
    fn default() -> Self {
        Self { profiles: BTreeMap::new(), run: DestinationSelection::Local, debug: DestinationSelection::Local,
            windows_pse: None }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentProfile {
    declaration: String,
    trust: TrustStamp,
}

pub enum EnvironmentChange {
    Install { name: String, profile: EnvironmentProfile, expected: Option<Value> },
    Remove { name: String, expected: Value },
    Select { mode: EnvironmentMode, name: Option<String> },
    EnableWindowsPse { trust: TrustStamp },
    DisableWindowsPse,
    SelectWindowsPse,
}

#[derive(Clone, PartialEq)]
pub(crate) enum EnvironmentChoice {
    Local,
    Saved { name: String, profile: Value },
    WindowsPse { trust: TrustStamp },
    Unavailable { name: String, reason: String },
}

#[derive(Clone)]
pub(crate) enum EnvironmentDestination {
    Local,
    Isolated(Arc<Profile>),
    Unavailable { name: String, reason: String },
}

impl EnvironmentRegistry {
    pub(crate) fn profiles(&self) -> &BTreeMap<String, Value> {
        &self.profiles
    }

    fn destination(&self, mode: EnvironmentMode) -> &DestinationSelection {
        match mode { EnvironmentMode::Run => &self.run, EnvironmentMode::Debug => &self.debug }
    }

    pub(crate) fn selection(&self, mode: EnvironmentMode) -> Option<&str> {
        match self.destination(mode) {
            DestinationSelection::Local => None,
            DestinationSelection::Isolated { name } => Some(name),
            DestinationSelection::WindowsPse => Some(WINDOWS_PSE_NAME),
        }
    }

    pub(crate) fn windows_pse_selected(&self, mode: EnvironmentMode) -> bool {
        *self.destination(mode) == DestinationSelection::WindowsPse
    }

    pub(crate) fn has_windows_pse_opt_in(&self) -> bool {
        self.windows_pse.is_some()
    }

    pub(crate) fn windows_pse_enabled(&self) -> bool {
        self.windows_pse_trust().and_then(|trust| Ok(windows_pse_review()?.restore(&trust)?)).is_ok()
    }

    fn windows_pse_trust(&self) -> Result<TrustStamp> {
        let record = self.windows_pse.as_ref().context("Windows PSE is disabled in Extensions → Environments.")?;
        serde_json::from_value(record.clone()).context("Invalid Windows PSE opt-in. Enable it again in Extensions.")
    }

    pub(crate) fn choice(&self, mode: EnvironmentMode) -> EnvironmentChoice {
        if self.windows_pse_selected(mode) {
            return match mode {
                EnvironmentMode::Debug => EnvironmentChoice::Unavailable {
                    name: WINDOWS_PSE_NAME.into(), reason: "Windows PSE does not support Debug.".into(),
                },
                EnvironmentMode::Run => match self.windows_pse_trust() {
                    Ok(trust) => EnvironmentChoice::WindowsPse { trust },
                    Err(error) => EnvironmentChoice::Unavailable { name: WINDOWS_PSE_NAME.into(), reason: error.to_string() },
                },
            };
        }
        let Some(name) = self.selection(mode) else { return EnvironmentChoice::Local };
        if let Some(profile) = self.profiles.get(name) {
            EnvironmentChoice::Saved { name: name.into(), profile: profile.clone() }
        } else {
            EnvironmentChoice::Unavailable { name: name.into(), reason: "Profile registration was removed.".into() }
        }
    }

    pub(super) fn apply(&mut self, change: EnvironmentChange) -> Result<()> {
        match change {
            EnvironmentChange::Install { name, profile, expected } => {
                ensure!(!name.eq_ignore_ascii_case(WINDOWS_PSE_NAME), "Windows PSE is reserved for the built-in profile.");
                ensure!(self.profiles.get(&name) == expected.as_ref(), "Profile registration changed. Review it again.");
                self.profiles.insert(name, serde_json::to_value(profile)?);
            }
            EnvironmentChange::Remove { name, expected } => {
                ensure!(self.profiles.get(&name) == Some(&expected), "Profile registration changed. Review it again.");
                self.profiles.remove(&name);
            }
            EnvironmentChange::Select { mode, name } => {
                if let Some(name) = &name {
                    ensure!(self.profiles.contains_key(name), "Profile registration was removed.");
                }
                *match mode {
                    EnvironmentMode::Run => &mut self.run,
                    EnvironmentMode::Debug => &mut self.debug,
                } = match name {
                    Some(name) => DestinationSelection::Isolated { name },
                    None => DestinationSelection::Local,
                };
            }
            EnvironmentChange::EnableWindowsPse { trust } => {
                windows_pse_review()?.restore(&trust)?;
                self.windows_pse = Some(serde_json::to_value(trust)?);
            }
            EnvironmentChange::DisableWindowsPse => self.windows_pse = None,
            EnvironmentChange::SelectWindowsPse => {
                let trust = self.windows_pse_trust()?;
                windows_pse_review()?.restore(&trust)?;
                self.run = DestinationSelection::WindowsPse;
            }
        }
        Ok(())
    }
}

impl EnvironmentProfile {
    pub(crate) fn trust(declaration: String, review: ProfileReview) -> Result<Self> {
        let profile = review.trust()?;
        Ok(Self { declaration, trust: profile.trust_stamp().clone() })
    }

    pub(crate) fn review(value: Value) -> Result<(String, ProfileReview)> {
        let declaration = value.get("declaration").and_then(Value::as_str)
            .context("Invalid stored profile declaration")?.to_owned();
        let review = ProfileReview::new(ProfileConfig::from_json(&declaration)?)?;
        Ok((declaration, review))
    }

    fn decode(value: Value) -> Result<Self> {
        serde_json::from_value(value).context("Invalid stored profile registration")
    }
}

impl EnvironmentChoice {
    pub(crate) fn immediate(&self) -> EnvironmentDestination {
        match self {
            Self::Local => EnvironmentDestination::Local,
            Self::Saved { name, .. } => EnvironmentDestination::Unavailable {
                name: name.clone(), reason: "Checking saved trust…".into(),
            },
            Self::WindowsPse { trust } => match windows_pse_review().and_then(|review| review.restore(trust)) {
                Ok(profile) => EnvironmentDestination::Isolated(Arc::new(profile)),
                Err(error) => EnvironmentDestination::Unavailable {
                    name: WINDOWS_PSE_NAME.into(), reason: error.to_string(),
                },
            },
            Self::Unavailable { name, reason } => EnvironmentDestination::Unavailable {
                name: name.clone(), reason: reason.clone(),
            },
        }
    }

    pub(crate) fn restore(self) -> EnvironmentDestination {
        let Self::Saved { name, profile } = self else { return self.immediate() };
        let result = (|| {
            let saved = EnvironmentProfile::decode(profile)?;
            let review = ProfileReview::new(ProfileConfig::from_json(&saved.declaration)?)?;
            ensure!(review.summary().name == name, "The profile name does not match its stored registration.");
            Ok::<_, anyhow::Error>(review.restore(&saved.trust)?)
        })();
        match result {
            Ok(profile) => EnvironmentDestination::Isolated(Arc::new(profile)),
            Err(error) => EnvironmentDestination::Unavailable { name, reason: format!("{error:#}") },
        }
    }
}

pub(crate) fn read_environment_profile(path: &Path) -> Result<(String, ProfileReview)> {
    let declaration = storage::read_text(path)?;
    let review = ProfileReview::new(ProfileConfig::from_json(&declaration)?)?;
    let name = &review.summary().name;
    ensure!(name != "Local (host)", "Choose a profile name other than Local (host).");
    ensure!(!name.eq_ignore_ascii_case(WINDOWS_PSE_NAME), "Windows PSE is reserved for the built-in profile.");
    Ok((declaration, review))
}

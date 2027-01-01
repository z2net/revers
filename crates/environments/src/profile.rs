use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{Capabilities, EnvironmentError, ErrorKind, LaunchPolicy, backend, scoped_files};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum GuestKind {
    Linux,
    Windows,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum IsolationPolicy {
    StrictOffline,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackendKind {
    Docker,
    WindowsSandbox,
    Bridge,
    WindowsPse,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub struct ToolIdentity {
    pub executable: PathBuf,
    pub digest: String,
}

#[derive(Clone, Debug)]
pub enum ProfileSource {
    Installed {
        executable: PathBuf,
        executable_digest: String,
        guest_launcher: Option<ToolIdentity>,
    },
    WindowsPse {
        sdk_version: &'static str,
        routing_disabled: bool,
    },
}

const WINDOWS_PSE_NAME: &str = "Windows PSE";

pub const WINDOWS_PSE_POLICY: LaunchPolicy = LaunchPolicy {
    startup_timeout: Duration::from_secs(30),
    stop_timeout: Duration::from_secs(30),
    run_timeout: None,
    bridge_max_frame_bytes: None,
};

#[derive(Clone, Debug)]
pub struct ProfileSummary {
    pub name: String,
    pub backend: BackendKind,
    pub guest: GuestKind,
    pub isolation: IsolationPolicy,
    pub policy: LaunchPolicy,
    pub source: ProfileSource,
    pub native_identity: String,
    pub docker: Option<DockerSummary>,
}

#[derive(Clone, Debug)]
pub struct DockerSummary {
    pub local_endpoint: String,
    pub guest_bash: Option<String>,
    pub guest_dap: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileConfig {
    schema: u32,
    name: String,
    isolation: IsolationPolicy,
    policy: PolicyConfig,
    backend: BackendConfig,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PolicyConfig {
    startup_timeout_ms: u64,
    stop_timeout_ms: u64,
    run_timeout_ms: Option<u64>,
    bridge_max_frame_bytes: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum BackendConfig {
    Docker {
        executable: PathBuf,
        local_endpoint: String,
        image_id: String,
        guest_bash: Option<String>,
        guest_dap: Option<String>,
    },
    WindowsSandbox {
        executable: PathBuf,
        guest_launcher: PathBuf,
    },
    Bridge {
        executable: PathBuf,
        protocol: u32,
        target_id: String,
        guest: GuestKind,
    },
    #[cfg(windows)]
    #[serde(skip)]
    WindowsPse {
        #[cfg(test)]
        fixture: Option<backend::windows_pse::FixtureMode>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TrustStamp {
    config_digest: String,
    tools: Vec<ToolIdentity>,
}

#[derive(Debug)]
pub struct ProfileReview {
    profile: Profile,
}

#[derive(Clone, Debug)]
pub struct Profile {
    backend: BackendConfig,
    summary: ProfileSummary,
    stamp: TrustStamp,
}

fn invalid(message: impl Into<String>) -> EnvironmentError {
    EnvironmentError::new(ErrorKind::InvalidProfile, message)
}

fn untrusted(message: impl Into<String>) -> EnvironmentError {
    EnvironmentError::new(ErrorKind::UntrustedExecutable, message)
}

pub(crate) fn identify_tool(path: &Path) -> Result<ToolIdentity, EnvironmentError> {
    if !path.is_absolute() || !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe")) {
        return Err(untrusted("Choose an absolute path to an installed .exe provider"));
    }
    let parent = path.parent().ok_or_else(|| untrusted("Provider directory is missing"))?;
    let name = path.file_name().ok_or_else(|| untrusted("Provider executable is missing"))?;
    let read = || {
        let (root, parent) = scoped_files::open_root(parent)?;
        let file = scoped_files::open_file(&root, Path::new(name))?;
        Ok::<_, std::io::Error>(ToolIdentity {
            executable: std::fs::canonicalize(parent.join(name))?,
            digest: scoped_files::fingerprint(&file)?,
        })
    };
    read().map_err(|error| untrusted(format!("Cannot verify installed tool {}: {error}", path.display())))
}

impl ProfileConfig {
    pub fn from_json(json: &str) -> Result<Self, EnvironmentError> {
        serde_json::from_str(json).map_err(|error| invalid(format!("Invalid environment profile: {error}")))
    }
}

impl ProfileReview {
    pub fn new(config: ProfileConfig) -> Result<Self, EnvironmentError> {
        let name = config.name.trim();
        let ambiguous_name = name.eq_ignore_ascii_case("local") || name.eq_ignore_ascii_case("local (host)")
            || name.eq_ignore_ascii_case(WINDOWS_PSE_NAME)
            || name.chars().any(|c| c.is_control() || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
        if config.schema != 1 || name.is_empty() || ambiguous_name || name != config.name {
            return Err(invalid("A named environment profile with schema 1 is required"));
        }
        if !cfg!(windows) {
            return Err(EnvironmentError::new(ErrorKind::UnsupportedCapability, "Environment profiles require a Windows host"));
        }
        let (kind, guest, executable, launcher, native_identity) = match &config.backend {
            BackendConfig::Docker { executable, local_endpoint, image_id, guest_bash, guest_dap } => {
                let local_pipe = local_endpoint.strip_prefix("npipe:////./pipe/");
                let valid_pipe = local_pipe.is_some_and(|pipe| {
                    !pipe.is_empty() && pipe.bytes().all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
                });
                let image_digest = image_id.strip_prefix("sha256:");
                if !valid_pipe || !image_digest.is_some_and(|id| id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit())) {
                    return Err(invalid("Docker requires a local named pipe and the exact installed image ID"));
                }
                for path in [guest_bash, guest_dap].into_iter().flatten() {
                    if !path.starts_with('/') || path.contains('\0') {
                        return Err(invalid("Docker tools require absolute Linux guest paths"));
                    }
                }
                (BackendKind::Docker, GuestKind::Linux, executable, None, image_id.as_str())
            }
            BackendConfig::WindowsSandbox { executable, guest_launcher } =>
                (BackendKind::WindowsSandbox, GuestKind::Windows, executable, Some(guest_launcher), "windows-sandbox"),
            BackendConfig::Bridge { executable, protocol, target_id, guest } => {
                if *protocol != 1 || target_id.trim().is_empty() || target_id.chars().any(char::is_control) {
                    return Err(invalid("Bridge requires protocol 1 and an explicit target ID"));
                }
                (BackendKind::Bridge, *guest, executable, None, target_id.as_str())
            }
            #[cfg(windows)]
            BackendConfig::WindowsPse { .. } => return Err(invalid("Windows PSE is available only as a built-in profile")),
        };
        let policy = &config.policy;
        let policy = LaunchPolicy {
            startup_timeout: Duration::from_millis(policy.startup_timeout_ms),
            stop_timeout: Duration::from_millis(policy.stop_timeout_ms),
            run_timeout: policy.run_timeout_ms.map(Duration::from_millis),
            bridge_max_frame_bytes: policy.bridge_max_frame_bytes,
        };
        validate_policy(policy, kind)?;
        let tool = identify_tool(executable)?;
        let launcher = launcher.map(|path| identify_tool(path)).transpose()?;
        let bytes = serde_json::to_vec(&config).map_err(|error| invalid(error.to_string()))?;
        let stamp = TrustStamp {
            config_digest: blake3::hash(&bytes).to_hex().to_string(),
            tools: std::iter::once(tool.clone()).chain(launcher.clone()).collect(),
        };
        let summary = ProfileSummary {
            name: config.name.clone(),
            backend: kind,
            guest,
            isolation: config.isolation,
            policy,
            source: ProfileSource::Installed {
                executable: tool.executable,
                executable_digest: tool.digest,
                guest_launcher: launcher,
            },
            native_identity: native_identity.to_owned(),
            docker: match &config.backend {
                BackendConfig::Docker { local_endpoint, guest_bash, guest_dap, .. } => Some(DockerSummary {
                    local_endpoint: local_endpoint.clone(),
                    guest_bash: guest_bash.clone(),
                    guest_dap: guest_dap.clone(),
                }),
                _ => None,
            },
        };
        Ok(Self { profile: Profile { backend: config.backend, summary, stamp } })
    }

    #[cfg(windows)]
    pub fn windows_pse(policy: LaunchPolicy) -> Result<Self, EnvironmentError> {
        use backend::windows_pse::{ROUTING_DISABLED, SDK_VERSION};

        validate_policy(policy, BackendKind::WindowsPse)?;
        let binding = serde_json::to_vec(&(
            "revers/windows-pse", SDK_VERSION, ROUTING_DISABLED, policy.startup_timeout, policy.stop_timeout,
            policy.run_timeout,
        )).map_err(|error| invalid(error.to_string()))?;
        let stamp = TrustStamp { config_digest: blake3::hash(&binding).to_hex().to_string(), tools: Vec::new() };
        let summary = ProfileSummary {
            name: WINDOWS_PSE_NAME.into(),
            backend: BackendKind::WindowsPse,
            guest: GuestKind::Windows,
            isolation: IsolationPolicy::StrictOffline,
            policy,
            source: ProfileSource::WindowsPse { sdk_version: SDK_VERSION, routing_disabled: ROUTING_DISABLED },
            native_identity: "Windows Process Security Environment".into(),
            docker: None,
        };
        let backend = BackendConfig::WindowsPse {
            #[cfg(test)]
            fixture: None,
        };
        Ok(Self { profile: Profile { backend, summary, stamp } })
    }

    #[cfg(all(windows, test))]
    pub(crate) fn for_windows_pse_fixture(
        policy: LaunchPolicy, fixture: backend::windows_pse::FixtureMode,
    ) -> Result<Profile, EnvironmentError> {
        let mut review = Self::windows_pse(policy)?;
        review.profile.backend = BackendConfig::WindowsPse { fixture: Some(fixture) };
        review.trust()
    }

    #[cfg(not(windows))]
    pub fn windows_pse(_policy: LaunchPolicy) -> Result<Self, EnvironmentError> {
        Err(EnvironmentError::new(ErrorKind::UnsupportedCapability, "Windows PSE requires a Windows host"))
    }

    pub fn summary(&self) -> &ProfileSummary {
        self.profile.summary()
    }

    pub fn trust(self) -> Result<Profile, EnvironmentError> {
        self.profile.verify_tools()?;
        Ok(self.profile)
    }

    pub fn restore(self, stamp: &TrustStamp) -> Result<Profile, EnvironmentError> {
        if self.profile.trust_stamp() != stamp {
            return Err(untrusted("The saved environment profile or its tools changed; review and approve them again"));
        }
        self.trust()
    }
}

impl Profile {
    pub fn summary(&self) -> &ProfileSummary {
        &self.summary
    }

    pub fn trust_stamp(&self) -> &TrustStamp {
        &self.stamp
    }

    pub(crate) fn backend(&self) -> &BackendConfig {
        &self.backend
    }

    pub(crate) fn verify_tools(&self) -> Result<(), EnvironmentError> {
        for tool in &self.stamp.tools {
            if identify_tool(&tool.executable)? != *tool {
                return Err(untrusted(format!("Installed tool changed: {}", tool.executable.display())));
            }
        }
        Ok(())
    }
}

fn validate_policy(policy: LaunchPolicy, kind: BackendKind) -> Result<(), EnvironmentError> {
    let now = std::time::Instant::now();
    for duration in [Some(policy.startup_timeout), Some(policy.stop_timeout), policy.run_timeout].into_iter().flatten() {
        if duration.is_zero() {
            return Err(invalid("Environment timeouts must be positive"));
        }
        if now.checked_add(duration).is_none() {
            return Err(invalid("Environment timeout cannot be represented on this host"));
        }
    }
    if kind == BackendKind::Bridge && !policy.bridge_max_frame_bytes.is_some_and(|limit| limit > 0)
        || kind != BackendKind::Bridge && policy.bridge_max_frame_bytes.is_some()
    {
        return Err(invalid("Specify a positive bridge control byte limit for bridge profiles only"));
    }
    Ok(())
}

pub fn probe(profile: &Profile) -> Result<Capabilities, EnvironmentError> {
    profile.verify_tools()?;
    backend::probe(profile)
}

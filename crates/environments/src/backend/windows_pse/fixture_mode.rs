use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Seek};
use std::path::{Path, PathBuf};

use mxc_sdk::v1::{ContainerRequest, Containment, configs::ProcessContainerConfig};

use crate::{
    DapLaunch, DebugPaths, EnvironmentError, ErrorKind, LaunchKind, LaunchRequest, PreparedLaunch, Profile, Target, ToolIdentity,
    profile::{BackendConfig, identify_tool}, scoped_files, snapshot::in_root,
};

use super::{command_line, native_path};

#[derive(Clone, Debug)]
pub(crate) enum FixtureMode {
    Bash { runtime: FixtureRuntime, version: bool },
    Dap { runtime: FixtureRuntime },
    Gui,
}

#[derive(Clone, Debug)]
pub(crate) struct FixtureRuntime {
    executable: ToolIdentity,
    libraries: Vec<RuntimeFile>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct RuntimeFile {
    path: PathBuf,
    digest: String,
}

impl RuntimeFile {
    fn review(path: &Path) -> Result<Self, EnvironmentError> {
        let identify = || -> std::io::Result<Self> {
            let name = path.file_name().ok_or_else(|| std::io::Error::other("Missing runtime library name"))?;
            let parent = path.parent().ok_or_else(|| std::io::Error::other("Missing runtime library directory"))?;
            let (root, parent) = scoped_files::open_root(parent)?;
            let file = scoped_files::open_file(&root, Path::new(name))?;
            Ok(Self { path: parent.join(name), digest: scoped_files::fingerprint(&file)? })
        };
        identify().map_err(|error| EnvironmentError::io("Identify the approved runtime library", error))
    }
}

impl FixtureRuntime {
    pub(super) fn review(executable: &Path, libraries: &[&Path]) -> Result<Self, EnvironmentError> {
        Ok(Self {
            executable: identify_tool(executable)?,
            libraries: libraries.iter().map(|path| RuntimeFile::review(path)).collect::<Result<_, _>>()?,
        })
    }

    fn verify(&self, project: &Path) -> Result<(), EnvironmentError> {
        if in_root(&self.executable.executable, project) || identify_tool(&self.executable.executable)? != self.executable {
            return Err(EnvironmentError::new(ErrorKind::UntrustedExecutable, "The approved executable changed or is inside the project"));
        }
        for library in &self.libraries {
            if in_root(&library.path, project) || RuntimeFile::review(&library.path)? != *library {
                return Err(EnvironmentError::new(ErrorKind::UntrustedExecutable, "An approved runtime library changed or is inside the project"));
            }
        }
        Ok(())
    }

    fn stage_adapter(&self, prepared: &PreparedLaunch) -> Result<(String, String), EnvironmentError> {
        self.verify(&prepared.summary.request.root)?;
        let directory = prepared.snapshot.control.join("lldb-runtime");
        fs::create_dir(&directory).map_err(|error| EnvironmentError::io("Create the private DAP runtime directory", error))?;
        let executable = &self.executable;
        let files = std::iter::once((executable.executable.as_path(), &executable.digest))
            .chain(self.libraries.iter().map(|library| (library.path.as_path(), &library.digest)));
        for (path, digest) in files {
            let copy = || -> io::Result<String> {
                let name = path.file_name().ok_or_else(|| io::Error::other("Missing DAP runtime file name"))?;
                let parent = path.parent().ok_or_else(|| io::Error::other("Missing DAP runtime file directory"))?;
                let (root, _) = scoped_files::open_root(parent)?;
                let mut source = scoped_files::open_file(&root, Path::new(name))?;
                let mut staged = File::options().create_new(true).read(true).write(true).open(directory.join(name))?;
                io::copy(&mut source, &mut staged)?;
                staged.rewind()?;
                scoped_files::fingerprint(&staged)
            };
            let staged = copy().map_err(|error| EnvironmentError::io("Stage the verified DAP runtime file", error))?;
            if staged != *digest {
                return Err(EnvironmentError::new(ErrorKind::UntrustedExecutable, "The DAP runtime changed while staging"));
            }
        }
        let (_, directory) = scoped_files::open_root(&directory)
            .map_err(|error| EnvironmentError::io("Verify the private DAP runtime directory", error))?;
        let name = executable.executable.file_name().expect("Verified adapter executable name");
        Ok((native_path(&directory)?, native_path(&directory.join(name))?))
    }
}

impl FixtureMode {
    pub(crate) fn of(profile: &Profile) -> Option<&Self> {
        match profile.backend() {
            BackendConfig::WindowsPse { fixture } => fixture.as_ref(),
            _ => None,
        }
    }

    pub(super) fn validate_target(&self, request: &LaunchRequest) -> Result<(), EnvironmentError> {
        match self {
            Self::Bash { .. } if !request.gui && request.kind == LaunchKind::Run
                && matches!(&request.target, Target::BashScript { path }
                    if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("sh"))) => Ok(()),
            Self::Dap { .. } if !request.gui && request.kind == LaunchKind::Debug
                && matches!(&request.target, Target::Program { path }
                    if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))) => Ok(()),
            Self::Gui if request.gui && request.kind == LaunchKind::Run
                && matches!(&request.target, Target::Program { path }
                    if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))) => Ok(()),
            _ => Err(EnvironmentError::new(ErrorKind::UnsupportedCapability, "The target does not match the PSE acceptance mode")),
        }
    }

    pub(super) fn apply(
        &self, prepared: &PreparedLaunch, target: &str, mut request: ContainerRequest,
    ) -> Result<ContainerRequest, EnvironmentError> {
        match self {
            Self::Bash { runtime, version } => {
                runtime.verify(&prepared.summary.request.root)?;
                let executable = native_path(&runtime.executable.executable)?;
                let readonly = &mut request.filesystem.as_mut().expect("Windows PSE filesystem policy").readonly_paths;
                readonly.push(executable.clone());
                for library in &runtime.libraries {
                    readonly.push(native_path(&library.path)?);
                }
                let mut argv = vec![executable, "--noprofile".into(), "--norc".into()];
                if *version {
                    argv.push("--version".into());
                } else {
                    argv.extend(["--".into(), msys_path(target)]);
                    argv.extend(prepared.summary.request.args.iter().cloned());
                }
                request.command = command_line(&argv)?;
                let environment = request.environment.as_mut().expect("Windows PSE explicit environment");
                let temp = environment.iter().find(|(name, _)| name == "TEMP").expect("Windows PSE temporary path");
                environment.push(("HOME".into(), msys_path(&temp.1)));
                for (key, value) in environment {
                    if matches!(key.as_str(), "REVERS_INPUT" | "REVERS_OUTPUT") {
                        *value = msys_path(value);
                    }
                }
            }
            Self::Dap { runtime } => {
                let (directory, executable) = runtime.stage_adapter(prepared)?;
                request.command = command_line(&[executable])?;
                request.working_directory = Some(directory.clone());
                request.filesystem.as_mut().expect("Windows PSE filesystem policy").readonly_paths.push(directory);
            }
            Self::Gui => {
                request.containment = Containment::ProcessContainer(ProcessContainerConfig::default());
                request.ui.as_mut().expect("Windows PSE UI policy").disable = false;
            }
        }
        Ok(request)
    }

    pub(super) fn debug_paths(&self, prepared: &PreparedLaunch) -> Result<Option<DebugPaths>, EnvironmentError> {
        if !matches!(self, Self::Dap { .. }) {
            return Ok(None);
        }
        let (_, input) = scoped_files::open_root(&prepared.snapshot.input)
            .map_err(|error| EnvironmentError::io("Verify the DAP snapshot input directory", error))?;
        let paths = prepared.snapshot.files.iter().map(|file| {
            Ok((file.relative.clone(), dap_path(&input.join(&file.relative))?))
        }).collect::<Result<HashMap<_, _>, EnvironmentError>>()?;
        let request = &prepared.summary.request;
        let launch = DapLaunch {
            program: dap_path(&input.join(request.target.path()))?,
            cwd: dap_path(&input.join(&request.cwd))?,
            args: request.args.clone(),
        };
        DebugPaths::new(prepared, launch, paths).map(Some)
    }
}

fn msys_path(path: &str) -> String {
    path.strip_prefix(r"\\?\").unwrap_or(path).replace('\\', "/")
}

fn dap_path(path: &Path) -> Result<String, EnvironmentError> {
    let path = native_path(path)?;
    Ok(path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned())
}

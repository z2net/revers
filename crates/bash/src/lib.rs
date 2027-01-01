use anyhow::{Context, Result, bail, ensure};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn resolve() -> Result<PathBuf> {
    resolve_with(None).map(|bash| bash.path)
}

#[derive(Clone, Debug)]
pub struct Bash {
    pub path: PathBuf,
    pub version: String,
    bundled_bin: Option<PathBuf>,
}

impl Bash {
    /// Supply a PATH override for the packaged interpreter only. Callers with an explicit
    /// child PATH keep that value, including an empty one.
    pub fn bundled_child_path(&self, inherited: Option<&OsStr>) -> Result<Option<OsString>> {
        self.bundled_bin.as_deref().map(|bin| child_path(bin, inherited)).transpose()
    }
}

pub fn resolve_with(path: Option<&Path>) -> Result<Bash> {
    if let Some(path) = path {
        return verify(path, None).context("Invalid Bash path");
    }
    if let Some(path) = std::env::var_os("REVERS_BASH") {
        return verify(Path::new(&path), None).context("Invalid REVERS_BASH");
    }
    #[cfg(windows)]
    {
        let application = std::env::current_exe().context("Cannot locate the Revers executable")?;
        let path = bundled_executable(&application)?;
        let bin = path.parent().context("The bundled Bash has no parent directory")?;
        verify(&path, Some(bin)).with_context(|| {
            format!("Bundled GNU Bash unavailable at {}. Extract the complete Revers archive or choose an absolute Bash path",
                path.display())
        })
    }
    #[cfg(not(windows))]
    {
        for path in system_paths() {
            match path.try_exists() {
                Ok(true) => return verify(&path, None),
                Ok(false) => {}
                Err(error) => return Err(error).with_context(|| format!("Cannot access {}", path.display())),
            }
        }
        bail!("GNU Bash was not found. Set REVERS_BASH to an absolute path to the Bash executable");
    }
}

pub fn is_path_variable(name: &str) -> bool {
    if cfg!(windows) { name.eq_ignore_ascii_case("PATH") } else { name == "PATH" }
}

fn child_path(bin: &Path, inherited: Option<&OsStr>) -> Result<OsString> {
    let mut paths = vec![bin.to_owned()];
    if let Some(inherited) = inherited {
        for path in std::env::split_paths(inherited).filter(|path| !path.as_os_str().is_empty()) {
            if !paths.iter().any(|entry| {
                if cfg!(windows) {
                    entry.as_os_str().eq_ignore_ascii_case(path.as_os_str())
                } else {
                    entry == &path
                }
            }) {
                paths.push(path);
            }
        }
    }
    std::env::join_paths(paths).context("Cannot construct PATH for bundled GNU Bash")
}

fn verify(path: &Path, bundled_bin: Option<&Path>) -> Result<Bash> {
    ensure!(path.is_absolute(), "Bash path must be absolute: {}", path.display());
    let path = path.canonicalize().with_context(|| format!("Cannot resolve {}", path.display()))?;
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    #[cfg(windows)]
    {
        ensure!(name.eq_ignore_ascii_case("bash.exe"), "Expected bash.exe: {}", path.display());
        let parent = path.parent().expect("Bash file has a parent");
        if let Some(windows) = std::env::var_os("SystemRoot").map(PathBuf::from) {
            if let Ok(windows) = windows.canonicalize() {
                let parent = parent.as_os_str().to_string_lossy().to_lowercase();
                for dir in ["System32", "SysWOW64", "Sysnative"] {
                    if parent == windows.join(dir).as_os_str().to_string_lossy().to_lowercase() {
                        bail!("Windows Bash launcher is unsupported: {}", path.display());
                    }
                }
            }
        }
    }
    #[cfg(not(windows))]
    ensure!(name == "bash", "Expected bash: {}", path.display());
    ensure!(path.is_file(), "Bash is not a file: {}", path.display());

    let mut command = Command::new(&path);
    command.args(["--noprofile", "--norc", "--version"])
        .env("LC_ALL", "C")
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .current_dir(path.parent().expect("Bash file has a parent"))
        .stdin(Stdio::null());
    if let Some(bin) = bundled_bin {
        command.env("PATH", child_path(bin, std::env::var_os("PATH").as_deref())?);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command.output().with_context(|| format!("Cannot run {}", path.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let version = stdout.lines().next().unwrap_or_default();
    ensure!(output.status.success() && version.starts_with("GNU bash, version "),
        "{} did not report a GNU Bash version", path.display());
    Ok(Bash { path, version: version.into(), bundled_bin: bundled_bin.map(Path::to_owned) })
}

#[cfg(windows)]
fn bundled_executable(application: &Path) -> Result<PathBuf> {
    let directory = application.parent().context("The Revers executable has no parent directory")?;
    Ok(directory.join("bash").join("usr").join("bin").join("bash.exe"))
}

#[cfg(not(windows))]
fn system_paths() -> impl Iterator<Item = PathBuf> {
    ["/bin/bash", "/usr/bin/bash"].into_iter().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn bundled_bash_and_child_path_follow_the_application_directory() {
        let application = Path::new(r"C:\Revers с пробелами\revers.exe");
        let executable = bundled_executable(application).unwrap();
        let bin = Path::new(r"C:\Revers с пробелами\bash\usr\bin");
        assert_eq!(executable, bin.join("bash.exe"));
        let host = Path::new(r"C:\host tools");
        let inherited = std::env::join_paths([Path::new(""), host, bin, host]).unwrap();
        let path = child_path(bin, Some(&inherited)).unwrap();
        assert_eq!(std::env::split_paths(&path).collect::<Vec<_>>(), [bin.to_owned(), host.to_owned()]);
        let clean = child_path(bin, None).unwrap();
        assert_eq!(std::env::split_paths(&clean).collect::<Vec<_>>(), [bin.to_owned()]);
        assert!(is_path_variable("Path"));
    }

    #[test]
    fn rejecting_a_relative_explicit_path_does_not_fall_back() {
        let error = resolve_with(Some(Path::new("bash"))).err().unwrap();
        assert!(format!("{error:#}").contains("must be absolute"));
    }

    #[test]
    fn rejecting_another_executable_does_not_fall_back() {
        let executable = std::env::current_exe().unwrap();
        let error = resolve_with(Some(&executable)).err().unwrap();
        assert!(format!("{error:#}").contains("Expected bash"));
    }

    #[cfg(not(windows))]
    #[test]
    fn available_system_bash_reports_gnu_version() {
        if let Some(path) = system_paths().find(|path| path.is_file()) {
            let bash = resolve_with(Some(&path)).unwrap();
            assert!(bash.path.is_absolute());
            assert!(bash.version.starts_with("GNU bash, version "));
        }
    }
}

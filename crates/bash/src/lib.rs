use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn resolve() -> Result<PathBuf> {
    resolve_with(None).map(|bash| bash.path)
}

pub struct Bash {
    pub path: PathBuf,
    pub version: String,
}

pub fn resolve_with(path: Option<&Path>) -> Result<Bash> {
    if let Some(path) = path {
        return verify(path).context("Invalid Bash path");
    }
    if let Some(path) = std::env::var_os("REVERS_BASH") {
        return verify(Path::new(&path)).context("Invalid REVERS_BASH");
    }
    for path in system_paths() {
        match path.try_exists() {
            Ok(true) => return verify(&path),
            Ok(false) => {}
            Err(error) => return Err(error).with_context(|| format!("Cannot access {}", path.display())),
        }
    }
    bail!("GNU Bash was not found. Set REVERS_BASH to an absolute path to the Bash executable");
}

fn verify(path: &Path) -> Result<Bash> {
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
    Ok(Bash { path, version: version.into() })
}

#[cfg(windows)]
fn system_paths() -> impl Iterator<Item = PathBuf> {
    ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .map(|root| root.join(r"Git\bin\bash.exe"))
}

#[cfg(not(windows))]
fn system_paths() -> impl Iterator<Item = PathBuf> {
    ["/bin/bash", "/usr/bin/bash"].into_iter().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn available_system_bash_reports_gnu_version() {
        if let Some(path) = system_paths().find(|path| path.is_file()) {
            let bash = resolve_with(Some(&path)).unwrap();
            assert!(bash.path.is_absolute());
            assert!(bash.version.starts_with("GNU bash, version "));
        }
    }
}

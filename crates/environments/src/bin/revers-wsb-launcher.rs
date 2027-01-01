#[cfg(windows)]
fn main() {
    if let Err(error) = guest::run() {
        eprintln!("Windows Sandbox launcher: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    std::process::exit(1);
}

#[cfg(windows)]
mod guest {
    use std::fs::{self, OpenOptions};
    use std::io;
    use std::path::{Component, Path, PathBuf};
    use std::process::{Command, Stdio};

    use serde::Deserialize;
    use serde_json::json;

    const BOOT: &str = r"C:\ReversBoot";
    const INPUT: &str = r"C:\ReversInput";
    const OUTPUT: &str = r"C:\ReversOutput";

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Manifest {
        schema: u32,
        attempt_id: uuid::Uuid,
        target: PathBuf,
        cwd: PathBuf,
        args: Vec<String>,
    }

    fn invalid(message: &str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, message)
    }

    fn input(relative: &Path) -> io::Result<PathBuf> {
        if !relative.components().all(|component| {
            matches!(component, Component::Normal(name) if !name.to_string_lossy().contains(':'))
        }) {
            return Err(invalid("Path is not in the read-only guest input"));
        }
        let root = fs::canonicalize(INPUT)?;
        let path = fs::canonicalize(root.join(relative))?;
        if !path.starts_with(root) {
            return Err(invalid("Path escaped the read-only guest input"));
        }
        Ok(path)
    }

    fn publish(name: &str, value: &serde_json::Value) -> io::Result<()> {
        let temp = tempfile::NamedTempFile::new_in(OUTPUT)?;
        serde_json::to_writer(&temp, value)?;
        temp.persist_noclobber(Path::new(OUTPUT).join(name)).map_err(|error| error.error)?;
        Ok(())
    }

    fn log(name: &str) -> io::Result<Stdio> {
        let file = OpenOptions::new().write(true).create_new(true).open(Path::new(OUTPUT).join(name))?;
        Ok(file.into())
    }

    pub(super) fn run() -> io::Result<()> {
        if std::env::args_os().len() != 1
            || !std::env::var("USERNAME").is_ok_and(|name| name.eq_ignore_ascii_case("WDAGUtilityAccount"))
        {
            return Err(invalid("This component is reserved for the prepared Windows Sandbox guest"));
        }
        let manifest = fs::File::open(Path::new(BOOT).join("launch.json"))?;
        let launch: Manifest = serde_json::from_reader(manifest)?;
        if launch.schema != 1 || launch.attempt_id.is_nil() || launch.args.iter().any(|arg| arg.contains('\0')) {
            return Err(invalid("Invalid guest launch manifest"));
        }
        let target = input(&launch.target)?;
        if !target.is_file() || !target.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe")) {
            return Err(invalid("The guest launcher accepts only the approved .exe"));
        }
        let _once = OpenOptions::new().write(true).create_new(true).open(Path::new(OUTPUT).join("launch-claimed"))?;
        let mut child = Command::new(target).args(launch.args).current_dir(input(&launch.cwd)?)
            .stdin(Stdio::null()).stdout(log("stdout.log")?).stderr(log("stderr.log")?).spawn()?;
        if let Err(error) = publish("ready.json", &json!({"attempt_id": launch.attempt_id})) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        let status = child.wait()?;
        publish("exit.json", &json!({"attempt_id": launch.attempt_id, "exit_code": status.code()}))
    }
}

use std::sync::Mutex;

use super::script_process::{Output, execute, script_command};
use crate::source::SourceFile;

#[test]
fn run_checks_original_disk_bytes_and_rejects_replaced_text() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("скрипт с пробелами.sh");
    std::fs::write(&path, "printf 'ready'\r\n")?;
    let file = SourceFile::read(&path)?;
    file.check_saved_version()?;
    std::fs::write(&path, "printf 'ready'\n")?;
    assert!(file.check_saved_version().unwrap_err().to_string().contains("changed on disk"));
    std::fs::remove_file(&path)?;
    assert!(file.check_saved_version().is_err());
    Ok(())
}

#[test]
fn run_uses_a_literal_filename_in_its_directory_and_excludes_startup_hooks() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("- скрипт & echo.sh");
    std::fs::write(&path, "echo ready\n")?;
    let file = SourceFile::read(&path)?;
    let program = std::env::current_exe()?;
    let command = script_command(&file, &program)?;
    let command = command.as_std();
    assert_eq!(command.get_program(), program.as_os_str());
    assert_eq!(command.get_current_dir(), file.path.parent());
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        ["--noprofile", "--norc", "--", "./- скрипт & echo.sh"].map(std::ffi::OsStr::new)
    );
    assert!(!command.get_envs().any(|(key, _)| key == "ENV" || key == "BASH_ENV"));
    Ok(())
}

#[test]
fn output_keeps_a_utf8_tail_and_marks_discarded_bytes() {
    let mut output = Output::new(4);
    output.push("路");
    output.push("abc");
    assert_eq!(output.text(), "abc");
    assert!(output.truncated);
}

#[tokio::test]
#[ignore = "executes a local fixture through the installed GNU Bash"]
async fn run_reports_literal_unicode_path_working_directory_both_streams_and_exit() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let parent = dir.path().join("каталог с пробелами");
    std::fs::create_dir(&parent)?;
    let path = parent.join("- скрипт & echo.sh");
    std::fs::write(parent.join("nearby.txt"), "present")?;
    std::fs::write(&path, "test -f nearby.txt || exit 31\nprintf '%s\\n' \"$0\"\nprintf 'ошибка\\n' >&2\nexit 23\n")?;
    let file = SourceFile::read(&path)?;
    let (progress, _receive) = async_channel::bounded(1);
    let (_stop, cancelled) = tokio::sync::oneshot::channel();
    let output = Mutex::new(Output::new(1024));
    let result = execute(file, None, cancelled, &output, &progress).await?;
    assert_eq!(result, "Exited (code 23)");
    let output = output.into_inner().unwrap().text();
    assert!(output.contains("./- скрипт & echo.sh"), "{output}");
    assert!(output.contains("ошибка"), "{output}");
    Ok(())
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires the staged GNU Bash bundle beside this test executable and no REVERS_BASH override"]
async fn run_uses_only_packaged_tools_from_a_unicode_working_directory() -> anyhow::Result<()> {
    assert!(std::env::var_os("REVERS_BASH").is_none());
    let application = std::env::current_exe()?;
    let expected = application.parent().unwrap().join("bash").join("usr").join("bin").join("bash.exe");
    let bash = revers_bash::resolve_with(None)?;
    assert_eq!(bash.path, expected.canonicalize()?);

    let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("target");
    let fixture = tempfile::Builder::new().prefix("bundled-bash-").tempdir_in(target)?;
    let folder = fixture.path().join("каталог с пробелами");
    std::fs::create_dir(&folder)?;
    let script = folder.join("проверка & данные.sh");
    std::fs::write(folder.join("fixture input.txt"), b"owned portable input\n")?;
    std::fs::write(&script, concat!(
        "case \"$(command -v cat)\" in /usr/bin/cat|/bin/cat) ;; *) exit 31 ;; esac\n",
        "cat -- 'fixture input.txt' || exit 32\n",
        "printf '%s\\n' \"$0\"\n",
        "exit 23\n",
    ))?;
    let file = SourceFile::read(&script)?;
    let mut command = script_command(&file, &bash.path)?;
    command.env("PATH", bash.bundled_child_path(None)?.expect("Expected the packaged utility path"));
    let (progress, _receive) = async_channel::bounded(1);
    let (_stop, cancelled) = tokio::sync::oneshot::channel();
    let output = Mutex::new(Output::new(1024));
    let result = super::script_process::execute_command(command, cancelled, &output, &progress).await?;
    assert_eq!(result, "Exited (code 23)");
    let output = output.into_inner().unwrap().text();
    assert!(output.contains("owned portable input"), "{output}");
    assert!(output.contains("./проверка & данные.sh"), "{output}");
    Ok(())
}

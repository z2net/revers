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

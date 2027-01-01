use std::collections::{BTreeMap, HashMap};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;

use crate::scoped_files::ScopedRoot;

pub(in crate::shell::script) const TASK_FILE: &str = ".zed/tasks.json";
pub(super) const TEXT_LIMIT: usize = 16 * 1024 * 1024;

pub(super) struct Catalog {
    pub root: PathBuf,
    pub text: Arc<str>,
    pub entries: Vec<Entry>,
}

pub(super) struct Entry {
    pub label: String,
    pub definition: Result<Definition, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub(super) struct Definition {
    pub label: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(skip)]
    pub ignored: Vec<String>,
}

impl Catalog {
    pub(super) fn read(root: &Path) -> Result<Option<Self>> {
        ensure!(root.is_absolute(), "Open a project folder to discover tasks.");
        let root = root.canonicalize().context("Cannot resolve the project folder")?;
        let file = match ScopedRoot::open(&root)?.open_file(Path::new(TASK_FILE)) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("Cannot open .zed/tasks.json inside the project"),
        };
        ensure!(file.metadata()?.len() <= TEXT_LIMIT as u64, "Project task file exceeds the 16 MiB text limit.");
        let mut bytes = Vec::new();
        file.take(TEXT_LIMIT as u64 + 1).read_to_end(&mut bytes).context("Cannot read .zed/tasks.json")?;
        ensure!(bytes.len() <= TEXT_LIMIT, "Project task file exceeds the 16 MiB text limit.");
        let text = String::from_utf8(bytes).context("Project tasks must be UTF-8")?;
        let json = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let rows: Vec<Value> = crate::zed_jsonc::parse(json).context("Expected a JSONC array in .zed/tasks.json")?;
        let mut names = HashMap::new();
        for row in &rows {
            if let Some(label) = row.get("label").and_then(Value::as_str) {
                *names.entry(label.to_owned()).or_insert(0_u32) += 1;
            }
        }
        let entries = rows.into_iter().enumerate().map(|(index, row)| {
            let raw = row.get("label").and_then(Value::as_str).filter(|label| !label.trim().is_empty());
            let duplicate = raw.is_some_and(|label| names.get(label).is_some_and(|count| *count > 1));
            let label = raw.map(str::to_owned).unwrap_or_else(|| format!("Task {}", index + 1));
            let definition = if duplicate {
                Err("Task labels must be unique within .zed/tasks.json".into())
            } else {
                definition(row).map_err(|error| format!("{error:#}"))
            };
            Entry { label, definition }
        }).collect();
        Ok(Some(Self { root, text: Arc::from(text), entries }))
    }
}

fn definition(row: Value) -> Result<Definition> {
    let fields = row.as_object().context("A task must be an object")?;
    let mut ignored = Vec::new();
    for (field, value) in fields {
        match field.as_str() {
            "label" | "command" | "args" | "cwd" | "env" => {}
            "shell" => ensure!(value.as_str() == Some("system"), "Project tasks use the configured GNU Bash"),
            "save" => ensure!(value.as_str() == Some("none"), "Project tasks do not save editor buffers"),
            "reveal" | "reveal_target" | "hide" | "show_summary" | "show_command" | "use_new_terminal"
            | "allow_concurrent_runs" | "tags" | "hooks" => ignored.push(field.clone()),
            _ => anyhow::bail!("Unsupported task field {field}"),
        }
    }
    let mut task: Definition = serde_json::from_value(row).context("Invalid task fields")?;
    ensure!(!task.label.trim().is_empty(), "Task label is empty");
    ensure!(!task.command.trim().is_empty(), "Task command is empty");
    task.ignored = ignored;
    Ok(task)
}

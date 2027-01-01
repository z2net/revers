use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use super::catalog::{Definition, TEXT_LIMIT};
use super::super::super::script_process::HOST_ENV;

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct TaskContext {
    pub(crate) source: Option<SourceContext>,
    pub(crate) bash: Option<PathBuf>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SourceContext {
    pub(crate) path: Option<PathBuf>,
    pub(crate) row: u32,
    pub(crate) column: u32,
    pub(crate) language: &'static str,
    pub(crate) selection: Option<String>,
}

#[derive(PartialEq, Eq)]
pub(super) struct LocalTask {
    pub label: String,
    pub bash: PathBuf,
    pub bash_version: String,
    pub cwd: PathBuf,
    pub program: String,
    pub args: Vec<String>,
    pub inherited: BTreeMap<OsString, OsString>,
    pub overrides: BTreeMap<String, String>,
    pub variables: BTreeMap<String, String>,
}

impl Definition {
    pub(super) fn uses_selection(&self) -> bool {
        std::iter::once(self.label.as_str()).chain(std::iter::once(self.command.as_str()))
            .chain(self.args.iter().map(String::as_str)).chain(self.cwd.as_deref())
            .chain(self.env.values().map(String::as_str)).any(|field| field.contains("ZED_SELECTED_TEXT"))
    }
}

fn path_value(path: &Path) -> Option<String> {
    path.to_str()?;
    let path = revers_views::display_path(path);
    #[cfg(windows)]
    let path = path.replace('\\', "/");
    Some(path)
}

fn variable_values(root: &Path, source: Option<SourceContext>) -> BTreeMap<&'static str, String> {
    let mut values = BTreeMap::new();
    values.extend(path_value(root).map(|path| ("ZED_WORKTREE_ROOT", path)));
    if let Some(SourceContext { path, row, column, language, selection }) = source {
        values.insert("ZED_ROW", row.to_string());
        values.insert("ZED_COLUMN", column.to_string());
        values.insert("ZED_LANGUAGE", language.into());
        values.extend(selection.map(|text| ("ZED_SELECTED_TEXT", text)));
        if let Some(file) = path.and_then(|path| path.canonicalize().ok()).filter(|path| path.starts_with(root)) {
            let relative = file.strip_prefix(root).expect("Source was checked against the project root");
            values.extend(path_value(&file).map(|value| ("ZED_FILE", value)));
            values.extend(file.parent().and_then(path_value).map(|value| ("ZED_DIRNAME", value)));
            values.extend(path_value(relative).map(|value| ("ZED_RELATIVE_FILE", value)));
            values.extend(relative.parent().and_then(path_value).map(|value| ("ZED_RELATIVE_DIR", value)));
            values.extend(file.file_name().and_then(|name| name.to_str()).map(|value| ("ZED_FILENAME", value.into())));
            values.extend(file.file_stem().and_then(|name| name.to_str()).map(|value| ("ZED_STEM", value.into())));
        }
    }
    values
}

pub(super) fn working_dir(root: &Path, cwd: Option<&str>) -> Result<PathBuf> {
    let path = cwd.map(Path::new).unwrap_or(root);
    ensure!(path.is_absolute() || path.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir)),
        "Task working directory must be inside the project");
    let path = if path.is_absolute() { path.to_owned() } else { root.join(path) };
    let path = path.canonicalize().context("Cannot resolve the task working directory")?;
    ensure!(path.is_dir() && path.starts_with(root), "Task working directory must be inside the project");
    Ok(path)
}

pub(super) fn local(root: &Path, task: &Definition, context: TaskContext) -> Result<LocalTask> {
    let values = variable_values(root, context.source);
    let mut budget = TEXT_LIMIT;
    let label = expand(&task.label, &values, &mut budget)?;
    let cwd = task.cwd.as_ref().map(|cwd| expand(cwd, &values, &mut budget)).transpose()?;
    let cwd = working_dir(root, cwd.as_deref())?;
    let args = task.args.iter().map(|arg| expand(arg, &values, &mut budget)).collect::<Result<Vec<_>>>()?;
    let mut variables = BTreeMap::new();
    for (name, suffix, _) in references(&task.command) {
        if suffix.starts_with(':') && !suffix.starts_with(":-") {
            bail!("Use Bash default syntax ${{{name}:-value}} in command");
        }
        if let Some(value) = values.get(name) {
            if !variables.contains_key(name) {
                spend(&mut budget, value)?;
                variables.insert(name.to_owned(), value.clone());
            }
        } else if !suffix.starts_with(":-") {
            bail!("{name} is unavailable for this Source");
        }
    }
    spend(&mut budget, &task.command)?;
    let program = if args.is_empty() { task.command.clone() } else { format!("{} \"$@\"", task.command) };
    let mut overrides = BTreeMap::new();
    let mut names = BTreeSet::new();
    for (key, value) in &task.env {
        validate_env_key(key)?;
        let normalized = if cfg!(windows) { key.to_ascii_uppercase() } else { key.clone() };
        ensure!(names.insert(normalized), "Conflicting environment key {key}");
        overrides.insert(key.clone(), expand(value, &values, &mut budget)?);
    }
    let mut inherited: BTreeMap<OsString, OsString> = HOST_ENV.iter().copied().filter(|key| !overrides.keys().any(|name| {
        if cfg!(windows) { name.eq_ignore_ascii_case(key) } else { name == *key }
    })).filter_map(|key| std::env::var_os(key).map(|value| (OsString::from(key), value))).collect();
    let bash = revers_bash::resolve_with(context.bash.as_deref())?;
    if !overrides.keys().any(|name| revers_bash::is_path_variable(name))
        && let Some(path) = bash.bundled_child_path(inherited.get(std::ffi::OsStr::new("PATH")).map(OsString::as_os_str))?
    {
        inherited.insert("PATH".into(), path);
    }
    Ok(LocalTask { label, bash: bash.path, bash_version: bash.version, cwd, program, args, inherited, overrides, variables })
}

fn validate_env_key(key: &str) -> Result<()> {
    let mut bytes = key.bytes();
    ensure!(bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'), "Invalid environment key {key:?}");
    let upper = key.to_ascii_uppercase();
    ensure!(!matches!(upper.as_str(), "BASH_ENV" | "ENV" | "BASHOPTS" | "SHELLOPTS")
        && !["ZED_", "BASH_FUNC_", "LD_", "DYLD_"].into_iter().any(|prefix| upper.starts_with(prefix)),
        "Reserved environment key {key}");
    Ok(())
}

fn spend(budget: &mut usize, text: &str) -> Result<()> {
    ensure!(!text.contains('\0'), "A task value contains a NUL character");
    *budget = budget.checked_sub(text.len()).context("Resolved task exceeds the 16 MiB text limit")?;
    Ok(())
}

fn expand(text: &str, values: &BTreeMap<&str, String>, budget: &mut usize) -> Result<String> {
    let mut result = String::new();
    let mut cursor = 0;
    for (name, suffix, range) in references(text) {
        let prefix = &text[cursor..range.start];
        let value = values.get(name).map(String::as_str).or_else(|| suffix.strip_prefix(':'))
            .with_context(|| format!("{name} is unavailable for this Source"))?;
        spend(budget, prefix)?;
        spend(budget, value)?;
        result.push_str(prefix);
        result.push_str(value);
        cursor = range.end;
    }
    spend(budget, &text[cursor..])?;
    result.push_str(&text[cursor..]);
    Ok(result)
}

fn references(text: &str) -> impl Iterator<Item = (&str, &str, std::ops::Range<usize>)> {
    let mut cursor = 0;
    std::iter::from_fn(move || {
        while let Some(offset) = text[cursor..].find('$') {
            let start = cursor + offset;
            cursor = start + 1;
            let rest = &text[cursor..];
            if rest.starts_with('$') {
                cursor += 1;
                continue;
            }
            let braced = rest.starts_with('{');
            let rest = rest.strip_prefix('{').unwrap_or(rest);
            if !rest.starts_with("ZED_") {
                continue;
            }
            let count = rest.bytes().take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_').count();
            let name = &rest[..count];
            cursor += count + usize::from(braced);
            let suffix = if braced {
                let end = text[cursor..].find('}')?;
                let suffix = &text[cursor..cursor + end];
                cursor += end + 1;
                suffix
            } else {
                ""
            };
            return Some((name, suffix, start..cursor));
        }
        None
    })
}

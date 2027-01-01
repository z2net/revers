use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};
use git2::{Delta, Diff, DiffDelta, DiffFile as GitFile, DiffFindOptions, DiffOptions, ErrorCode, FileMode, Oid,
    Patch, Repository, StatusOptions, Tree};
use gpui_kit::component::diff::DiffFile;

use crate::scoped_files::ScopedRoot;

// Match the existing Desktop Source/LSP frame budget for text passed to the editor UI.
pub(super) const MAX_PREVIEW_BYTES: usize = 16 * 1024 * 1024;
const PREVIEW_TOO_LARGE: &str = "This change exceeds the 16 MiB text preview limit.";

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Group {
    Staged,
    Unstaged,
    Untracked,
}

impl Group {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Staged => "Staged",
            Self::Unstaged => "Unstaged",
            Self::Untracked => "Untracked",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ChangeKey {
    pub(super) group: Group,
    pub(super) old_path: Vec<u8>,
    pub(super) new_path: Vec<u8>,
}

#[derive(Clone, Debug)]
pub(super) struct Change {
    pub(super) key: ChangeKey,
    status: Delta,
    old_mode: FileMode,
    new_mode: FileMode,
    old_id: Option<Oid>,
    new_id: Option<Oid>,
}

impl Change {
    fn new(group: Group, delta: DiffDelta<'_>) -> Self {
        Self {
            key: ChangeKey {
                group,
                old_path: delta.old_file().path_bytes().unwrap_or_default().into(),
                new_path: delta.new_file().path_bytes().unwrap_or_default().into(),
            },
            status: delta.status(),
            old_mode: delta.old_file().mode(),
            new_mode: delta.new_file().mode(),
            old_id: file_id(delta.old_file()),
            new_id: file_id(delta.new_file()),
        }
    }

    pub(super) fn label(&self) -> String {
        let old = String::from_utf8_lossy(&self.key.old_path);
        let new = String::from_utf8_lossy(&self.key.new_path);
        if matches!(self.status, Delta::Renamed | Delta::Copied) && old != new {
            format!("{} → {}", old.escape_debug(), new.escape_debug())
        } else {
            let path = if self.status == Delta::Deleted || new.is_empty() { old } else { new };
            path.escape_debug().to_string()
        }
    }

    pub(super) fn status(&self) -> &'static str {
        match self.status {
            Delta::Added => "Added",
            Delta::Deleted => "Deleted",
            Delta::Modified => "Modified",
            Delta::Renamed => "Renamed",
            Delta::Copied => "Copied",
            Delta::Untracked => "New",
            Delta::Typechange => "Type changed",
            Delta::Unreadable => "Unreadable",
            Delta::Conflicted => "Conflict",
            _ => "Changed",
        }
    }

    fn regular_preview(&self) -> bool {
        [self.old_mode, self.new_mode].into_iter().all(|mode| {
            matches!(mode, FileMode::Unreadable | FileMode::Blob | FileMode::BlobExecutable | FileMode::BlobGroupWritable)
        })
    }

    fn source_relative(&self) -> Option<&Path> {
        if matches!(self.status, Delta::Deleted | Delta::Conflicted | Delta::Unreadable)
            || !self.regular_preview()
        {
            return None;
        }
        git_path(&self.key.new_path).ok()
    }

    fn matches(&self, delta: &DiffDelta<'_>) -> bool {
        delta.status() == self.status && delta.old_file().mode() == self.old_mode
            && delta.new_file().mode() == self.new_mode
            && delta.old_file().path_bytes().unwrap_or_default() == self.key.old_path
            && delta.new_file().path_bytes().unwrap_or_default() == self.key.new_path
            && self.old_id == file_id(delta.old_file())
            && (self.key.group != Group::Staged || self.new_id == file_id(delta.new_file()))
    }
}

pub(super) enum Scan {
    NoRepository,
    Changes(Vec<Change>),
}

pub(super) enum Preview {
    Text { files: Vec<DiffFile>, source: Option<PathBuf> },
    Detail(&'static str, Option<PathBuf>),
}

struct Checkout {
    repo: Repository,
    workspace: PathBuf,
    prefix: PathBuf,
    git_prefix: String,
}

impl Checkout {
    fn open(root: &Path) -> Result<Option<Self>> {
        let workspace = root.canonicalize().context("Cannot open the workspace folder")?;
        let repo = match Repository::discover(&workspace) {
            Ok(repo) => repo,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(error).context("Cannot open the Git repository"),
        };
        let workdir = repo.workdir().context("This Git repository has no working tree")?
            .canonicalize().context("Cannot locate the Git working tree")?;
        let prefix = workspace.strip_prefix(&workdir).context("The Git working tree is outside this workspace")?
            .to_path_buf();
        let git_prefix = prefix.components().map(|part| {
            part.as_os_str().to_str().context("The workspace path cannot be represented in Git")
        }).collect::<Result<Vec<_>>>()?.join("/");
        Ok(Some(Self { repo, workspace, prefix, git_prefix }))
    }

    fn current_file(&self, relative: &Path) -> Result<(PathBuf, u64)> {
        let relative = relative.strip_prefix(&self.prefix).context("The Git path is outside this workspace")?;
        let root = ScopedRoot::open(&self.workspace)?;
        let size = root.verify_file(relative)?;
        Ok((self.workspace.join(relative), size))
    }

    fn head_tree(&self) -> Result<Option<Tree<'_>>> {
        match self.repo.head() {
            Ok(reference) => Ok(Some(reference.peel_to_tree().context("Cannot read the HEAD tree")?)),
            Err(error) if error.code() == ErrorCode::UnbornBranch => Ok(None),
            Err(error) => Err(error).context("Cannot resolve HEAD"),
        }
    }

    fn path_in_scope(&self, encoded: &[u8]) -> bool {
        self.git_prefix.is_empty() || encoded.strip_prefix(self.git_prefix.as_bytes())
            .is_some_and(|suffix| suffix.starts_with(b"/"))
    }

    fn contains_delta(&self, delta: &DiffDelta<'_>) -> bool {
        [delta.old_file(), delta.new_file()].into_iter().filter_map(|file| file.path_bytes())
            .all(|path| self.path_in_scope(path))
    }
}

pub(super) fn scan(root: &Path) -> Result<Scan> {
    let Some(checkout) = Checkout::open(root)? else { return Ok(Scan::NoRepository) };
    // Status accepts a missing HEAD tree as an empty baseline, including missing objects.
    checkout.head_tree()?;
    let mut options = StatusOptions::new();
    options.update_index(false).include_untracked(true).recurse_untracked_dirs(true).include_ignored(false)
        .include_unreadable(true)
        .exclude_submodules(true).renames_head_to_index(true).renames_index_to_workdir(true)
        .disable_pathspec_match(true);
    if !checkout.git_prefix.is_empty() {
        options.pathspec(checkout.git_prefix.as_str()).context("Cannot restrict Git status to this workspace")?;
    }
    let statuses = checkout.repo.statuses(Some(&mut options)).context("Cannot read Git status")?;
    let mut changes = Vec::new();
    for entry in statuses.iter() {
        if let Some(delta) = entry.head_to_index()
            .filter(|delta| delta.status() != Delta::Unmodified && checkout.contains_delta(delta))
        {
            changes.push(Change::new(Group::Staged, delta));
        }
        if let Some(delta) = entry.index_to_workdir()
            .filter(|delta| delta.status() != Delta::Unmodified && checkout.contains_delta(delta))
        {
            let group = if delta.status() == Delta::Untracked { Group::Untracked } else { Group::Unstaged };
            changes.push(Change::new(group, delta));
        }
    }
    changes.sort_by(|a, b| a.key.group.cmp(&b.key.group).then_with(|| a.key.new_path.cmp(&b.key.new_path))
        .then_with(|| a.key.old_path.cmp(&b.key.old_path)));
    Ok(Scan::Changes(changes))
}

pub(super) fn preview(root: &Path, change: &Change) -> Result<Preview> {
    if !change.regular_preview() {
        return Ok(Preview::Detail("This change has no ordinary text file to preview.", None));
    }
    if matches!(change.status, Delta::Conflicted | Delta::Unreadable) {
        return Ok(Preview::Detail("A patch is unavailable for this Git status.", None));
    }
    let checkout = Checkout::open(root)?.context("The Git repository is no longer available")?;
    let key = &change.key;
    for path in [&key.old_path, &key.new_path].into_iter().filter(|path| !path.is_empty()) {
        ensure!(checkout.path_in_scope(path), "This change has a path outside the current workspace");
    }
    let working = if let Some(path) = change.source_relative() {
        match checkout.current_file(path) {
            Ok(file) => Some(file),
            Err(_) if key.group == Group::Staged => None,
            Err(error) => return Err(error).context("Cannot open the working file safely"),
        }
    } else {
        None
    };
    let odb = checkout.repo.odb().context("Cannot access the Git objects for the selected change")?;
    let old = change.old_id.map(|id| odb.read_header(id).map(|(bytes, _)| bytes as u64))
        .transpose().context("Cannot determine the size of the original Git file")?.unwrap_or_default();
    let new = if key.group == Group::Staged {
        change.new_id.map(|id| odb.read_header(id).map(|(bytes, _)| bytes as u64))
            .transpose().context("Cannot determine the size of the staged Git file")?.unwrap_or_default()
    } else {
        working.as_ref().map_or(0, |(_, size)| *size)
    };
    if old.saturating_add(new) > MAX_PREVIEW_BYTES as u64 {
        return Ok(Preview::Detail(PREVIEW_TOO_LARGE, None));
    }
    let diff = selected_diff(&checkout, change)?;
    let index = diff.deltas().position(|delta| change.matches(&delta) && checkout.contains_delta(&delta))
        .context("The selected Git change is out of date. Refresh the list and try again.")?;
    let source = working.map(|(path, _)| path);
    let patch = Patch::from_diff(&diff, index).context("Cannot read the Git patch")?;
    let Some(mut patch) = patch else {
        let delta = diff.get_delta(index).context("The selected Git change is unavailable")?;
        return if delta.old_file().is_binary() || delta.new_file().is_binary() {
            Ok(Preview::Detail("Binary file. Text diff unavailable.", None))
        } else {
            Ok(Preview::Detail("No text differences.", source))
        };
    };
    if patch.num_hunks() == 0 {
        let delta = patch.delta();
        return if delta.old_file().is_binary() || delta.new_file().is_binary() {
            Ok(Preview::Detail("Binary file. Text diff unavailable.", None))
        } else {
            Ok(Preview::Detail("No text differences.", source))
        };
    }
    if patch.size(true, true, true) > MAX_PREVIEW_BYTES {
        return Ok(Preview::Detail(PREVIEW_TOO_LARGE, None));
    }
    let buffer = patch.to_buf().context("Cannot format the Git patch")?;
    if buffer.len() > MAX_PREVIEW_BYTES {
        return Ok(Preview::Detail(PREVIEW_TOO_LARGE, None));
    }
    let Ok(patch) = buffer.as_str() else {
        return Ok(Preview::Detail("The patch contains non-UTF-8 text.", None));
    };
    let files = DiffFile::parse(patch).context("Cannot display the Git patch")?;
    Ok(Preview::Text { files, source })
}

fn selected_diff<'repo>(checkout: &'repo Checkout, change: &Change) -> Result<Diff<'repo>> {
    let mut options = DiffOptions::new();
    options.update_index(false).disable_pathspec_match(true).ignore_submodules(true).include_typechange(true)
        .max_size(MAX_PREVIEW_BYTES as i64);
    for raw in [&change.key.old_path, &change.key.new_path].into_iter().filter(|path| !path.is_empty()) {
        git_path(raw)?;
        options.pathspec(std::str::from_utf8(raw)?).context("Cannot select the Git path for this comparison")?;
    }
    let index = checkout.repo.index().context("Cannot open the Git index")?;
    let mut diff = if change.key.group == Group::Staged {
        let head = checkout.head_tree()?;
        checkout.repo.diff_tree_to_index(head.as_ref(), Some(&index), Some(&mut options))
    } else {
        options.include_untracked(true).show_untracked_content(true).recurse_untracked_dirs(true);
        checkout.repo.diff_index_to_workdir(Some(&index), Some(&mut options))
    }.context("Cannot compare the selected Git versions")?;
    if change.status == Delta::Renamed {
        let has_side = |path: &[u8], id, original| diff.deltas().any(|delta| {
            let file = if original { delta.old_file() } else { delta.new_file() };
            file.path_bytes() == Some(path) && file_id(file) == id
        });
        ensure!(has_side(&change.key.old_path, change.old_id, true)
            && (change.key.group != Group::Staged || has_side(&change.key.new_path, change.new_id, false)),
            "The selected Git change is out of date. Refresh the list and try again.");
        let mut options = DiffFindOptions::new();
        options.renames(true).for_untracked(change.key.group != Group::Staged);
        diff.find_similar(Some(&mut options)).context("Cannot match the Git rename")?;
    }
    Ok(diff)
}

fn git_path(raw: &[u8]) -> Result<&Path> {
    let name = std::str::from_utf8(raw).context("The Git path is not UTF-8")?;
    let path = Path::new(name);
    ensure!(!name.is_empty() && path.components().all(|part| matches!(part, Component::Normal(part)
        if !part.eq_ignore_ascii_case(OsStr::new(".git")))),
        "The Git path is not relative");
    #[cfg(windows)]
    ensure!(!name.contains([':', '\\']) && !name.split('/').any(|part| part.ends_with(['.', ' '])),
        "The Git path contains an unsupported Windows component");
    Ok(path)
}

fn file_id(file: GitFile<'_>) -> Option<Oid> {
    let id = file.id();
    (!id.is_zero()).then_some(id)
}

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use cap_fs_ext::{DirExt as _, FollowSymlinks, MetadataExt as _, OpenOptionsFollowExt as _};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, Metadata, OpenOptions, ReadDir};
use gpui_kit::EntityId;
use gpui_kit::component::input::{Position, Rope};

use super::text::Pattern;

const FILE_LIMIT: usize = 5_000;
const MATCH_LIMIT: usize = 10_000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Path,
    Text,
}

pub(super) struct Snapshot {
    pub(super) id: EntityId,
    pub(super) text: Rope,
}

#[derive(Clone)]
pub(super) struct Hit {
    pub(super) path: Arc<Path>,
    pub(super) position: Option<Position>,
    pub(super) preview: String,
    pub(super) buffer: Option<EntityId>,
    pub(super) stamp: Option<Stamp>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Stamp {
    device: u64,
    inode: u64,
    len: u64,
    modified: Option<SystemTime>,
}

impl Stamp {
    pub(super) fn read(file: &File) -> io::Result<Self> {
        let metadata = Metadata::from_file(file)?;
        Ok(Self {
            device: metadata.dev(), inode: metadata.ino(), len: metadata.len(),
            modified: file.metadata()?.modified().ok(),
        })
    }
}

pub(super) struct SearchRoot {
    pub(super) path: PathBuf,
    dir: Dir,
}

impl SearchRoot {
    pub(super) fn open(path: PathBuf) -> io::Result<Self> {
        let mut components = path.components().peekable();
        let mut anchor = PathBuf::new();
        while let Some(Component::Prefix(_) | Component::RootDir) = components.peek() {
            anchor.push(components.next().expect("peeked path component").as_os_str());
        }
        if !anchor.is_absolute() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let anchor = Dir::open_ambient_dir(anchor, ambient_authority())?;
        check_dir(&anchor)?;
        let dir = descend(&anchor, components)?;
        Ok(Self { path, dir })
    }

    pub(super) fn open_file(&self, relative: &Path) -> io::Result<(File, Stamp)> {
        if !eligible(relative) {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        let parent = relative.parent().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let dir = descend(&self.dir, parent.components())?;
        let name = relative.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        open_file(&dir, name)
    }
}

pub(super) struct Results {
    pub(super) root: Arc<SearchRoot>,
    pub(super) hits: Vec<Hit>,
    pub(super) partial: bool,
    pub(super) omitted: usize,
}

pub(super) fn search(
    root: Arc<SearchRoot>, mode: Mode, query: &str, snapshots: BTreeMap<PathBuf, Snapshot>, preview: usize,
    cancel: &AtomicBool,
) -> io::Result<Results> {
    let mut result = Results { root, hits: Vec::new(), partial: false, omitted: 0 };
    if query.is_empty() || (mode == Mode::Text && query.contains('\n')) {
        return Ok(result);
    }
    let pattern = Pattern::new(query);
    let mut files = 0;
    for (path, snapshot) in &snapshots {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        if !eligible(path) {
            continue;
        }
        let path: Arc<Path> = Arc::from(path.as_path());
        match mode {
            Mode::Path if display_relative(&path).contains(query) => {
                if files == FILE_LIMIT {
                    result.partial = true;
                    break;
                }
                result.hits.push(Hit {
                    path, position: None, preview: String::new(), buffer: Some(snapshot.id), stamp: None,
                });
                files += 1;
            }
            Mode::Text => {
                let (matches, truncated) = pattern.matcher(preview, MATCH_LIMIT - result.hits.len())
                    .rope(&snapshot.text, cancel)?;
                if (!matches.is_empty() || truncated) && files == FILE_LIMIT {
                    result.partial = true;
                    break;
                }
                files += usize::from(!matches.is_empty());
                result.hits.extend(matches.into_iter().map(|hit| Hit {
                    path: path.clone(), position: Some(hit.position), preview: hit.preview,
                    buffer: Some(snapshot.id), stamp: None,
                }));
                result.partial |= truncated;
            }
            _ => {}
        }
        if result.partial {
            break;
        }
    }

    let root = result.root.clone();
    let mut parent = PathBuf::new();
    let mut stack: Vec<(Dir, ReadDir)> = vec![(root.dir.try_clone()?, root.dir.entries()?)];
    while !result.partial {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let Some((dir, entries)) = stack.last_mut() else { break };
        let Some(entry) = entries.next() else {
            stack.pop();
            parent.pop();
            continue;
        };
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                result.omitted += 1;
                continue;
            }
        };
        let name = entry.file_name();
        if excluded(&name) {
            continue;
        }
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(_) => {
                result.omitted += 1;
                continue;
            }
        };
        if kind.is_dir() {
            match open_directory(dir, &name).and_then(|child| Ok((child.entries()?, child))) {
                Ok((entries, child)) => {
                    stack.push((child, entries));
                    parent.push(&name);
                }
                Err(_) => result.omitted += 1,
            }
            continue;
        }
        let path = parent.join(&name);
        if !kind.is_file() || snapshots.contains_key(&path) {
            continue;
        }
        let path: Arc<Path> = Arc::from(path.as_path());
        if mode == Mode::Path {
            if display_relative(&path).contains(query) {
                if files == FILE_LIMIT {
                    result.partial = true;
                    break;
                }
                result.hits.push(Hit { path, position: None, preview: String::new(), buffer: None, stamp: None });
                files += 1;
            }
            continue;
        }
        let scanned = (|| {
            let (mut file, stamp) = open_file(dir, &name)?;
            let (matches, truncated) = pattern.matcher(preview, MATCH_LIMIT - result.hits.len())
                .file(&mut file, cancel)?;
            if Stamp::read(&file)? != stamp {
                return Err(io::Error::other("File changed during search"));
            }
            Ok::<_, io::Error>((matches, truncated, stamp))
        })();
        match scanned {
            Ok((matches, truncated, stamp)) => {
                if (!matches.is_empty() || truncated) && files == FILE_LIMIT {
                    result.partial = true;
                    break;
                }
                files += usize::from(!matches.is_empty());
                result.hits.extend(matches.into_iter().map(|hit| Hit {
                    path: path.clone(), position: Some(hit.position), preview: hit.preview,
                    buffer: None, stamp: Some(stamp.clone()),
                }));
                result.partial |= truncated;
            }
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted && cancel.load(Ordering::Relaxed) => {
                return Err(error);
            }
            Err(_) => result.omitted += 1,
        }
    }
    result.hits.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(result)
}

pub(super) fn display_relative(path: &Path) -> String {
    path.iter().map(|part| part.to_string_lossy()).collect::<Vec<_>>().join("/")
}

fn eligible(path: &Path) -> bool {
    let mut components = path.components().peekable();
    components.peek().is_some()
        && components.all(|part| matches!(part, Component::Normal(name) if !excluded(name)))
}

fn excluded(name: &OsStr) -> bool {
    [".git", ".svn", ".hg", ".jj", ".sl", ".repo", "CVS", ".DS_Store", "Thumbs.db", ".classpath",
        ".settings", "target", ".cargo-home", ".rustup-home"]
        .iter().any(|entry| name.eq_ignore_ascii_case(OsStr::new(entry)))
}

fn descend<'a>(root: &Dir, components: impl Iterator<Item = Component<'a>>) -> io::Result<Dir> {
    let mut directory = root.try_clone()?;
    for component in components {
        let Component::Normal(name) = component else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        directory = open_directory(&directory, name)?;
    }
    Ok(directory)
}

fn open_directory(parent: &Dir, name: &OsStr) -> io::Result<Dir> {
    let directory = parent.open_dir_nofollow(name)?;
    check_dir(&directory)?;
    Ok(directory)
}

fn check_dir(directory: &Dir) -> io::Result<()> {
    let metadata = directory.try_clone()?.into_std_file().metadata()?;
    if !metadata.is_dir() || redirected(&metadata) {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    Ok(())
}

fn open_file(parent: &Dir, name: &OsStr) -> io::Result<(File, Stamp)> {
    if !parent.symlink_metadata(name)?.is_file() {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_fs_ext::OpenOptionsSyncExt as _;
        options.nonblock(true);
    }
    let file = parent.open_with(name, &options)?.into_std();
    let metadata = file.metadata()?;
    if !metadata.is_file() || redirected(&metadata) {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    let stamp = Stamp::read(&file)?;
    Ok((file, stamp))
}

#[cfg(windows)]
fn redirected(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn redirected(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

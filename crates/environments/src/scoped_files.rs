use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{ambient_authority, fs::{Dir, OpenOptions}};

fn invalid_path() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "Expected an ordinary path within the selected local directory")
}

fn ordinary_name(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else { return false };
    if name.is_empty() || name.ends_with(['.', ' ']) || name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return false;
    }
    let serial = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
    !matches!(serial, Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

pub(crate) fn relative(path: &Path) -> io::Result<PathBuf> {
    path.components().map(|component| match component {
        Component::Normal(name) if ordinary_name(name) => Ok(name),
        _ => Err(invalid_path()),
    }).collect()
}

#[cfg(windows)]
fn is_reparse(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse(metadata: &Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn descend(mut directory: Dir, relative_path: &Path) -> io::Result<Dir> {
    for name in relative_path {
        directory = directory.open_dir_nofollow(name)?;
        let metadata = directory.try_clone()?.into_std_file().metadata()?;
        if !metadata.is_dir() || is_reparse(&metadata) {
            return Err(invalid_path());
        }
    }
    Ok(directory)
}

#[cfg(windows)]
fn volume(path: &Path) -> io::Result<(PathBuf, PathBuf)> {
    use std::path::Prefix;
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else { return Err(invalid_path()) };
    let disk = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter.to_ascii_uppercase(),
        _ => return Err(invalid_path()),
    };
    if parts.next() != Some(Component::RootDir) {
        return Err(invalid_path());
    }
    Ok((PathBuf::from(format!("{}:\\", char::from(disk))), relative(parts.as_path())?))
}

#[cfg(not(windows))]
fn volume(path: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let root = Path::new("/");
    let tail = path.strip_prefix(root).map_err(|_| invalid_path())?;
    Ok((root.to_owned(), relative(tail)?))
}

pub(crate) fn open_root(path: &Path) -> io::Result<(Dir, PathBuf)> {
    let (volume, tail) = volume(path)?;
    let directory = Dir::open_ambient_dir(&volume, ambient_authority())?;
    let directory = descend(directory, &tail)?;
    let canonical_name = std::fs::canonicalize(volume.join(tail))?;
    Ok((directory, canonical_name))
}

pub(crate) fn open_directory(root: &Dir, path: &Path) -> io::Result<Dir> {
    descend(root.try_clone()?, &relative(path)?)
}

pub(crate) fn open_file(root: &Dir, path: &Path) -> io::Result<File> {
    let path = relative(path)?;
    let name = path.file_name().ok_or_else(invalid_path)?;
    let parent = path.parent().ok_or_else(invalid_path)?;
    let directory = open_directory(root, parent)?;
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let file = directory.open_with(name, &options)?.into_std();
    let metadata = file.metadata()?;
    if !metadata.is_file() || is_reparse(&metadata) {
        return Err(invalid_path());
    }
    Ok(file)
}

pub(crate) fn fingerprint(file: &File) -> io::Result<String> {
    let mut hash = blake3::Hasher::new();
    hash.update_reader(file)?;
    Ok(hash.finalize().to_hex().to_string())
}

use std::fs::File;
use std::io;
use std::path::{Component, Path};

use cap_fs_ext::{DirExt as _, FollowSymlinks, OpenOptionsFollowExt as _};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};

pub(crate) struct ScopedRoot(Dir);

impl ScopedRoot {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let mut components = path.components().peekable();
        let anchor = components.by_ref().take_while(|component| {
            matches!(component, Component::Prefix(_) | Component::RootDir)
        }).collect::<std::path::PathBuf>();
        if !anchor.is_absolute() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let directory = Dir::open_ambient_dir(&anchor, ambient_authority())?;
        let relative = path.strip_prefix(&anchor).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(Self(descend(directory, relative)?))
    }

    pub(crate) fn verify_file(&self, relative: &Path) -> io::Result<u64> {
        Ok(self.open_file(relative)?.metadata()?.len())
    }

    pub(crate) fn open_file(&self, relative: &Path) -> io::Result<File> {
        let parent = relative.parent().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let name = relative.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let directory = descend(self.0.try_clone()?, parent)?;
        if !directory.symlink_metadata(name)?.is_file() {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        #[cfg(unix)]
        {
            use cap_fs_ext::OpenOptionsSyncExt as _;
            options.nonblock(true);
        }
        let file = directory.open_with(name, &options)?.into_std();
        let metadata = file.metadata()?;
        if !metadata.is_file() || redirected(&metadata) {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(file)
    }
}

fn descend(mut directory: Dir, relative: &Path) -> io::Result<Dir> {
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        directory = directory.open_dir_nofollow(name)?;
        let metadata = directory.try_clone()?.into_std_file().metadata()?;
        if !metadata.is_dir() || redirected(&metadata) {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
    }
    Ok(directory)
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

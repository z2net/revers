use std::fs::{self, File};
use std::io::{BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tempfile::NamedTempFile;

use super::catalog::{IMPORT_LIMIT, ProfileChoice, REVISION};
use super::source::{SourceBundle, SourceKind, require_local_path};
use crate::scoped_files::ScopedRoot;

// JSON can escape a byte to six bytes. The record carries at most two bounded snapshots plus metadata.
const STORE_LIMIT: u64 = IMPORT_LIMIT * (6 * 2 + 1);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedProfile {
    pub choice: ProfileChoice,
    pub bundle: SourceBundle,
    pub digest: String,
    pub commands: String,
    pub partial: bool,
}

impl SavedProfile {
    pub(crate) fn new(choice: ProfileChoice, bundle: SourceBundle, partial: bool, commands: String) -> Result<Self> {
        bundle.validate()?;
        let digest = digest(&(&choice, &bundle, partial, &commands))?;
        Ok(Self { choice, bundle, digest, partial, commands })
    }

    pub(crate) fn validate(&self) -> Result<()> {
        self.bundle.validate()?;
        ensure!(self.digest == digest(&(&self.choice, &self.bundle, self.partial, &self.commands))?, "Keymap profile digest changed");
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedProfiles {
    schema: u32,
    pub active: Option<SavedProfile>,
    pub previous: Option<SavedProfile>,
    pub has_previous: bool,
}

impl Default for SavedProfiles {
    fn default() -> Self { Self { schema: 1, active: None, previous: None, has_previous: false } }
}

impl SavedProfiles {
    pub(crate) fn activate(&self, new: Option<SavedProfile>) -> Self {
        if self.active == new { return self.clone() }
        Self { schema: self.schema, active: new, previous: self.active.clone(), has_previous: true }
    }

    fn validate(&self) -> Result<()> {
        ensure!(self.schema == 1, "Unsupported local keymap profile format");
        for profile in [&self.active, &self.previous].into_iter().flatten() { profile.validate()? }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct KeymapStore {
    directory: PathBuf,
}

pub(crate) enum OfficialCache {
    Missing,
    Ready(SourceBundle),
    Damaged(String),
}

pub(crate) struct PreparedWrite {
    temporary: NamedTempFile,
    destination: PathBuf,
    existed: bool,
    _lock: File,
}

impl PreparedWrite {
    pub(crate) fn commit(self) -> Result<()> {
        if self.existed { self.temporary.persist(&self.destination)?; }
        else { self.temporary.persist_noclobber(&self.destination)?; }
        Ok(())
    }
}

impl KeymapStore {
    pub(crate) fn new(settings_directory: &Path) -> Result<Self> {
        require_local_path(settings_directory)?;
        Ok(Self { directory: settings_directory.join("keymaps") })
    }

    pub(crate) fn read(&self) -> Result<Option<SavedProfiles>> {
        let profiles: Option<SavedProfiles> = self.read_file("profiles.json")?;
        if let Some(profiles) = &profiles { profiles.validate()? }
        Ok(profiles)
    }

    pub(crate) fn prepare(&self, expected: Option<&SavedProfiles>, next: &SavedProfiles) -> Result<PreparedWrite> {
        next.validate()?;
        let (directory, lock) = self.lock()?;
        ensure!(self.read()?.as_ref() == expected, "Keymap profiles changed on disk. Reload before applying");
        let temporary = write_temp(&directory, next)?;
        Ok(PreparedWrite { temporary, destination: directory.join("profiles.json"), existed: expected.is_some(), _lock: lock })
    }

    pub(crate) fn official(&self) -> Result<OfficialCache> {
        let snapshot: Option<StoredOfficialCache> = match self.read_file("official.json") {
            Ok(snapshot) => snapshot,
            Err(error) if error.downcast_ref::<serde_json::Error>().is_some_and(|error| !error.is_io()) => {
                return Ok(OfficialCache::Damaged(error.to_string()));
            }
            Err(error) => return Err(error),
        };
        let Some(snapshot) = snapshot else { return Ok(OfficialCache::Missing) };
        let verified = (|| -> Result<SourceBundle> {
            validate_official(&snapshot.bundle)?;
            ensure!(snapshot.digest == digest(&snapshot.bundle)?, "Official keymap cache no longer matches its digest");
            Ok(snapshot.bundle)
        })();
        Ok(match verified { Ok(bundle) => OfficialCache::Ready(bundle), Err(error) => OfficialCache::Damaged(error.to_string()) })
    }

    pub(crate) fn cache_official(&self, bundle: &SourceBundle) -> Result<()> {
        validate_official(bundle)?;
        let (directory, _lock) = self.lock()?;
        let record = OfficialCacheRef { bundle, digest: digest(bundle)? };
        write_temp(&directory, &record)?.persist(directory.join("official.json"))?;
        Ok(())
    }

    fn read_file<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let read = || -> Result<Option<T>> {
            let file = match ScopedRoot::open(&self.directory).and_then(|root| root.open_file(Path::new(name))) {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            ensure!(file.metadata()?.len() <= STORE_LIMIT, "Local keymap cache exceeds its storage limit");
            Ok(Some(serde_json::from_reader(BufReader::new(file.take(STORE_LIMIT)))?))
        };
        read().with_context(|| format!("Cannot read local keymap record {name}"))
    }

    fn lock(&self) -> Result<(PathBuf, File)> {
        fs::create_dir_all(&self.directory).context("Cannot create the local keymap directory")?;
        ScopedRoot::open(&self.directory).context("Cannot open the local keymap directory without links")?;
        let directory = self.directory.canonicalize()?;
        let lock_path = directory.join("profiles.lock");
        if let Ok(metadata) = fs::symlink_metadata(&lock_path) {
            ensure!(metadata.is_file(), "The keymap lock must be an ordinary file");
        }
        let lock = File::options().create(true).truncate(false).read(true).write(true).open(lock_path)?;
        lock.try_lock().context("Another window is saving keymap profiles")?;
        Ok((directory, lock))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredOfficialCache {
    bundle: SourceBundle,
    digest: String,
}

#[derive(Serialize)]
struct OfficialCacheRef<'a> {
    bundle: &'a SourceBundle,
    digest: String,
}

fn validate_official(bundle: &SourceBundle) -> Result<()> {
    ensure!(matches!(&bundle.kind, Some(SourceKind::Official { revision }) if revision == REVISION)
        && bundle.user_keymap.is_none() && bundle.settings.is_none(), "Expected the pinned official keymap bundle");
    bundle.validate()
}

fn write_temp(directory: &Path, value: &impl Serialize) -> Result<NamedTempFile> {
    let mut temporary = NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut temporary, value)?;
    temporary.write_all(b"\n")?;
    temporary.as_file().sync_all()?;
    Ok(temporary)
}

fn digest(value: &impl Serialize) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    serde_json::to_writer(&mut hasher, value)?;
    Ok(hasher.finalize().to_hex().to_string())
}

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::catalog::{Kind, SourceFile};
use crate::language::Language;
use crate::source::{FileIdentity, Root, file_identity};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Folder {
    #[serde(with = "native_path")]
    pub path: PathBuf,
    pub identity: FileIdentity,
    ancestors: Vec<FileIdentity>,
    #[cfg(target_os = "linux")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    btrfs_uuid: Option<[u8; 16]>,
    #[serde(default)]
    pub fixed_source: bool,
}

impl Folder {
    pub fn read(path: &Path) -> io::Result<Self> {
        let selected = Root::open(path)?;
        let identity = file_identity(selected.handle())?;
        let path = fs::canonicalize(path)?;
        let mut ancestors = Vec::new();
        for ancestor in path.ancestors() {
            if !ancestor.as_os_str().is_empty() {
                ancestors.push(file_identity(Root::open(ancestor)?.handle())?);
            }
        }
        if ancestors.first() != Some(&identity) {
            return Err(io::Error::other("Folder changed while validating it"));
        }
        Ok(Self {
            path,
            identity,
            ancestors,
            #[cfg(target_os = "linux")]
            btrfs_uuid: selected.btrfs_uuid()?,
            fixed_source: false,
        })
    }

    pub fn check(&self) -> io::Result<Root> {
        let current = Self::read(&self.path)?;
        let root = Root::open(&self.path)?;
        if current.ancestors != self.ancestors || file_identity(root.handle())? != self.identity {
            return Err(io::Error::other("Folder identity or location changed"));
        }
        Ok(root)
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.contains(other) || other.contains(self)
    }

    pub fn contains(&self, other: &Self) -> bool {
        other.ancestors.contains(&self.identity)
    }

    pub fn same_location(&self, other: &Self) -> bool {
        self.path == other.path && self.ancestors == other.ancestors
    }

    pub(super) fn shares_volume_with_destination(&self, destination: &Self) -> io::Result<bool> {
        let same_device = self.identity.0 == destination.identity.0;
        #[cfg(target_os = "linux")]
        if let Some(source_uuid) = self.btrfs_uuid {
            let destination_uuid = match destination.btrfs_uuid {
                Some(uuid) => Some(uuid),
                None if same_device => return Ok(true),
                // Older journals omitted the UUID. st_dev can differ within one Btrfs volume.
                None => destination.check()?.btrfs_uuid()?,
            };
            return Ok(destination_uuid == Some(source_uuid));
        }
        Ok(same_device)
    }

    pub fn session_key(&self) -> String {
        // Use the volume marker, directory identity and path within the volume.
        // A drive letter or Linux mountpoint is only a location.
        let depth = self
            .ancestors
            .iter()
            .take_while(|id| id.0 == self.identity.0)
            .count();
        let volume_root = self.path.ancestors().nth(depth.saturating_sub(1));
        let relative = volume_root.and_then(|root| self.path.strip_prefix(root).ok());
        let mut hash = blake3::Hasher::new();
        hash.update(&self.identity.0.to_le_bytes());
        hash.update(&self.identity.1.to_le_bytes());
        native_path::hash(&mut hash, relative.unwrap_or(&self.path).as_os_str());
        hash.finalize().to_hex().to_string()
    }
}

#[cfg(target_os = "linux")]
#[test]
fn btrfs_subvolumes_on_one_filesystem_share_the_volume() {
    let temp = tempfile::tempdir().unwrap();
    let mut source = Folder::read(temp.path()).unwrap();
    let mut destination = source.clone();
    source.btrfs_uuid = Some([1; 16]);
    destination.identity.0 += 1;
    destination.btrfs_uuid = source.btrfs_uuid;
    assert!(source.shares_volume_with_destination(&destination).unwrap());

    destination.btrfs_uuid = Some([2; 16]);
    assert!(!source.shares_volume_with_destination(&destination).unwrap());

    destination.identity.0 = source.identity.0;
    destination.btrfs_uuid = None;
    let saved = serde_json::to_string(&destination).unwrap();
    let old_destination: Folder = serde_json::from_str(&saved).unwrap();
    assert!(
        source
            .shares_volume_with_destination(&old_destination)
            .unwrap()
    );
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub source: Folder,
    pub destination: Folder,
    pub members: Vec<Member>,
    pub attempt: u64,
    pub state: State,
    pub error: Option<String>,
    pub disk_full: bool,
}

impl Job {
    pub fn needs_source(&self) -> bool {
        !matches!(
            self.state,
            State::Imported | State::Undoing | State::UndoConflict
        ) && self.members.iter().any(|member| {
            !member.published
                && member
                    .stage
                    .as_ref()
                    .is_none_or(|stage| stage.digest.is_none())
        })
    }

    pub fn new(
        source: Folder,
        destination: Folder,
        mut files: Vec<SourceFile>,
    ) -> io::Result<Self> {
        files.sort_by(|a, b| a.relative.cmp(&b.relative));
        if files.is_empty()
            || files.len() > 2
            || files.iter().any(|file| {
                file.relative.file_name().is_none()
                    || !file
                        .relative
                        .components()
                        .all(|part| matches!(part, std::path::Component::Normal(_)))
            })
            || (files.len() == 2
                && (files[0].kind == files[1].kind
                    || files[0].relative.parent() != files[1].relative.parent()))
        {
            return Err(io::Error::other(
                "Choose one file or a JPEG and RAW from the same folder",
            ));
        }
        let key = serde_json::to_vec(&(source.identity, destination.identity, &files))?;
        let id = blake3::hash(&key).to_hex().to_string();
        let members = files
            .into_iter()
            .map(|source| Member {
                source,
                stage: None,
                published: false,
            })
            .collect();
        Ok(Self {
            id,
            source,
            destination,
            members,
            attempt: 0,
            state: State::Pending,
            error: None,
            disk_full: false,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Deferred,
    SourceConflict,
    Pending,
    Copying,
    WaitingForSource,
    NeedsAttention,
    Imported,
    Undoing,
    UndoConflict,
}

impl State {
    pub fn label(self, language: Language) -> &'static str {
        match self {
            Self::Deferred => {
                language.text("Queued · waiting for card", "Vorgemerkt · wartet auf Karte")
            }
            Self::SourceConflict => language.text(
                "Import request conflict",
                "Konflikt bei der Importvormerkung",
            ),
            Self::Pending => language.text("Pending", "Ausstehend"),
            Self::Copying => language.text("Copying", "Wird kopiert"),
            Self::WaitingForSource => language.text("Waiting for source", "Wartet auf Quelle"),
            Self::NeedsAttention => language.text("Needs attention", "Aktion erforderlich"),
            Self::Imported => language.text("Imported", "Importiert"),
            Self::Undoing => language.text("Undoing import", "Übernahme wird rückgängig gemacht"),
            Self::UndoConflict => {
                language.text("Could not undo import", "Rückgängig fehlgeschlagen")
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Member {
    pub source: SourceFile,
    pub stage: Option<Stage>,
    pub published: bool,
}

impl Member {
    pub fn type_dir(&self) -> &'static str {
        match self.source.kind {
            Kind::Jpeg => "JPEG",
            Kind::Raw => "RAW",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stage {
    #[serde(with = "native_path")]
    pub output: PathBuf,
    pub temporary: String,
    pub parent: FileIdentity,
    pub owner: Option<Stamp>,
    pub digest: Option<[u8; 32]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    identity: FileIdentity,
    created: Option<(bool, u64, u32)>,
}

impl Stamp {
    pub fn read(file: &File) -> io::Result<Self> {
        Ok(Self {
            identity: file_identity(file)?,
            created: file.metadata()?.created().ok().map(system_time::parts),
        })
    }

    pub fn can_remove(&self) -> bool {
        self.created.is_some() && self.identity.1 != 0
    }

    pub fn reliable(&self) -> bool {
        self.identity.1 != 0
    }

    pub fn same_identity(&self, other: &Self) -> bool {
        self.reliable() && self.identity == other.identity
    }
}

pub mod system_time {
    use std::time::{Duration, SystemTime};

    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    pub fn parts(time: SystemTime) -> (bool, u64, u32) {
        let (before, offset) = match time.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(offset) => (false, offset),
            Err(error) => (true, error.duration()),
        };
        (before, offset.as_secs(), offset.subsec_nanos())
    }

    pub fn serialize<S: Serializer>(time: &SystemTime, serializer: S) -> Result<S::Ok, S::Error> {
        parts(*time).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<SystemTime, D::Error> {
        let (before, secs, nanos) = <(bool, u64, u32)>::deserialize(deserializer)?;
        if nanos >= 1_000_000_000 {
            return Err(D::Error::custom("Invalid timestamp"));
        }
        let offset = Duration::new(secs, nanos);
        let time = if before {
            SystemTime::UNIX_EPOCH.checked_sub(offset)
        } else {
            SystemTime::UNIX_EPOCH.checked_add(offset)
        };
        time.ok_or_else(|| D::Error::custom("Timestamp is out of range"))
    }
}

pub mod native_path {
    use std::ffi::{OsStr, OsString};
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[cfg(unix)]
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    #[cfg(windows)]
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    pub fn hash(hash: &mut blake3::Hasher, path: &OsStr) {
        #[cfg(unix)]
        let bytes = path.as_bytes();
        #[cfg(windows)]
        let bytes: Vec<_> = path.encode_wide().flat_map(u16::to_le_bytes).collect();
        hash.update(&(bytes.len() as u64).to_le_bytes());
        #[cfg(unix)]
        hash.update(bytes);
        #[cfg(windows)]
        hash.update(&bytes);
    }

    pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        #[cfg(unix)]
        let units = path.as_os_str().as_bytes();
        #[cfg(windows)]
        let units: Vec<_> = path.as_os_str().encode_wide().collect();
        units.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
        let units = Vec::deserialize(deserializer)?;
        #[cfg(unix)]
        let path = OsString::from_vec(units);
        #[cfg(windows)]
        let path = OsString::from_wide(&units);
        Ok(path.into())
    }
}

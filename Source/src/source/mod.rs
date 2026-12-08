#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::{BTRFS_MAGIC, btrfs_info};
#[cfg(target_os = "linux")]
pub use linux::{Directory, Root};
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::identity;
#[cfg(target_os = "macos")]
pub use macos::{Directory, Root};
#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
pub use windows::{Directory, Root};

use std::fs::{File, Metadata};
use std::io;
use std::time::SystemTime;

use crate::catalog::SourceFile;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct FileIdentity(pub u64, pub u64);

pub enum Entry {
    Directory,
    File {
        len: u64,
        modified: SystemTime,
        identity: FileIdentity,
    },
}

impl Entry {
    fn classify(file: &File, metadata: &Metadata) -> io::Result<Option<Self>> {
        if metadata.is_dir() {
            return Ok(Some(Self::Directory));
        }
        if metadata.is_file() {
            return Ok(Some(Self::File {
                len: metadata.len(),
                modified: metadata.modified()?,
                identity: identity(file, metadata)?,
            }));
        }
        Ok(None)
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux::identity;
#[cfg(windows)]
pub(crate) use windows::identity;

pub fn file_identity(file: &File) -> io::Result<FileIdentity> {
    identity(file, &file.metadata()?)
}

pub fn validate(file: &File, source: &SourceFile) -> io::Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.len() != source.len
        || metadata.modified()? != source.modified
        || identity(file, &metadata)? != source.identity
    {
        return Err(io::Error::other(
            "Source file changed since scanning. Rescan the folder.",
        ));
    }
    Ok(())
}

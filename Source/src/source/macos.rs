use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
use std::path::{Component, Path};

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, open, openat, statat};

use super::{Entry, FileIdentity};

pub struct Root(File);
pub struct Directory(File);

impl Root {
    pub fn handle(&self) -> &File {
        &self.0
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Ok(Self(open(path, flags, Mode::empty())?.into()))
    }

    pub fn directory(&self, relative: &Path) -> io::Result<Directory> {
        let mut current = self.0.try_clone()?;
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return Err(io::Error::other("Invalid relative source directory"));
            };
            current = open_child(
                &current,
                Path::new(name),
                OFlags::RDONLY | OFlags::DIRECTORY,
                Mode::empty(),
            )?;
        }
        Ok(Directory(current))
    }

    pub fn open_file(&self, relative: &Path) -> io::Result<File> {
        let parent = relative
            .parent()
            .ok_or_else(|| io::Error::other("Missing source parent"))?;
        let name = relative
            .file_name()
            .ok_or_else(|| io::Error::other("Missing source filename"))?;
        read_file(&self.directory(parent)?.0, Path::new(name))
    }
}

impl Directory {
    pub fn entries(&self) -> io::Result<impl Iterator<Item = io::Result<OsString>> + use<>> {
        Ok(Dir::read_from(&self.0)?.filter_map(|entry| match entry {
            Ok(entry) => {
                let bytes = entry.file_name().to_bytes();
                if matches!(bytes, b"." | b"..") {
                    None
                } else {
                    Some(Ok(OsStr::from_bytes(bytes).to_owned()))
                }
            }
            Err(error) => Some(Err(error.into())),
        }))
    }

    pub fn inspect(&self, name: &OsStr, include_files: bool) -> io::Result<Option<Entry>> {
        let stat = statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let flags = match FileType::from_raw_mode(stat.st_mode.into()) {
            FileType::Directory => OFlags::DIRECTORY,
            FileType::RegularFile if include_files => OFlags::NONBLOCK,
            _ => return Ok(None),
        };
        match open_child(
            &self.0,
            Path::new(name),
            OFlags::RDONLY | flags,
            Mode::empty(),
        ) {
            Ok(file) => Entry::classify(&file, &file.metadata()?),
            Err(error) if matches!(error.raw_os_error(), Some(libc::EXDEV | libc::ELOOP)) => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

// Each lookup accepts one basename relative to a pinned directory. Compare devices while
// both handles are open so traversal cannot cross a mount, even if names change.
pub(crate) fn open_child(
    parent: &File,
    name: &Path,
    flags: OFlags,
    mode: Mode,
) -> io::Result<File> {
    if name.file_name() != Some(name.as_os_str()) {
        return Err(io::Error::other("Invalid path component"));
    }
    let child = File::from(openat(
        parent,
        name,
        flags | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        mode,
    )?);
    if child.metadata()?.dev() != parent.metadata()?.dev() {
        return Err(io::Error::from_raw_os_error(libc::EXDEV));
    }
    Ok(child)
}

pub(crate) fn read_file(parent: &File, name: &Path) -> io::Result<File> {
    let file = open_child(
        parent,
        name,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY,
        Mode::empty(),
    )?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Expected a regular file"));
    }
    Ok(file)
}

pub(crate) fn identity(file: &File, metadata: &Metadata) -> io::Result<FileIdentity> {
    // Darwin's exFAT driver can report UINT64_MAX for newly created files until remount.
    // Accepting it would give distinct files the same persistent identity.
    if matches!(metadata.ino(), 0 | u64::MAX) {
        return Err(io::Error::other(
            "The volume has not assigned a stable file ID. Eject and remount it, then rescan.",
        ));
    }
    unsafe extern "C" {
        fn imagesort_volume_uuid(fd: i32, uuid: *mut u8) -> i32;
    }
    let mut uuid = [0; 16];
    // The descriptor remains live and the output has room for one UUID.
    if unsafe { imagesort_volume_uuid(file.as_raw_fd(), uuid.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let hash = blake3::hash(&uuid);
    let volume = u64::from_le_bytes(hash.as_bytes()[..8].try_into().unwrap());
    Ok(FileIdentity(volume, metadata.ino()))
}

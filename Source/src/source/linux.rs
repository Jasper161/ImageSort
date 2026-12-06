use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata};
use std::io;
use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
use std::path::Path;

use rustix::fs::{Mode, OFlags, ResolveFlags, fstatfs, open, openat2};
use rustix::io::Errno;
use rustix::ioctl::{self, Updater, opcode};

use super::{Entry, FileIdentity};

pub struct Root(File);

pub struct Directory(File);

pub(crate) const BTRFS_MAGIC: u32 = 0x9123683e;

#[repr(C)]
pub(crate) struct BtrfsInfo {
    max_device_id: u64,
    pub device_count: u64,
    pub uuid: [u8; 16],
    // The remaining Linux btrfs_ioctl_fs_info_args fields include input flags.
    rest: [u8; 992],
}

pub(crate) fn btrfs_info(root: &File) -> io::Result<BtrfsInfo> {
    const FS_INFO: ioctl::Opcode = opcode::read::<BtrfsInfo>(0x94, 31);
    let mut info = BtrfsInfo {
        max_device_id: 0,
        device_count: 0,
        uuid: [0; 16],
        rest: [0; 992],
    };
    // BTRFS_IOC_FS_INFO reads and writes this initialized, 1024-byte UAPI structure.
    unsafe { ioctl::ioctl(root, Updater::<FS_INFO, _>::new(&mut info))? };
    Ok(info)
}

impl Root {
    pub fn handle(&self) -> &File {
        &self.0
    }

    pub(crate) fn btrfs_uuid(&self) -> Option<[u8; 16]> {
        if fstatfs(self.handle()).ok()?.f_type as u32 == BTRFS_MAGIC {
            return btrfs_info(self.handle()).ok().map(|info| info.uuid);
        }
        None
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let handle = open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        Ok(Self(handle.into()))
    }

    pub fn directory(&self, relative: &Path) -> io::Result<Directory> {
        if relative.as_os_str().is_empty() {
            return Ok(Directory(self.0.try_clone()?));
        }
        Ok(Directory(open_beneath(
            &self.0,
            relative,
            OFlags::RDONLY | OFlags::DIRECTORY,
        )?))
    }

    pub fn open_file(&self, relative: &Path) -> io::Result<File> {
        let handle = open_beneath(&self.0, relative, OFlags::PATH)?;
        if !handle.metadata()?.is_file() {
            return Err(io::Error::other(
                "Source member is no longer a regular file",
            ));
        }
        File::open(descriptor_path(&handle))
    }
}

impl Directory {
    pub fn entries(&self) -> io::Result<impl Iterator<Item = io::Result<OsString>> + use<>> {
        Ok(fs::read_dir(descriptor_path(&self.0))?.map(|entry| entry.map(|e| e.file_name())))
    }

    pub fn inspect(&self, name: &OsStr, include_files: bool) -> io::Result<Option<Entry>> {
        let handle = match open_beneath(&self.0, Path::new(name), OFlags::PATH) {
            Ok(handle) => handle,
            Err(Errno::LOOP | Errno::XDEV) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let metadata = handle.metadata()?;
        if include_files || metadata.is_dir() {
            return Entry::classify(&handle, &metadata);
        }
        Ok(None)
    }
}

fn descriptor_path(file: &File) -> String {
    format!("/proc/self/fd/{}", file.as_raw_fd())
}

fn open_beneath(parent: &File, path: &Path, flags: OFlags) -> rustix::io::Result<File> {
    let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV;
    openat2(
        parent,
        path,
        flags | OFlags::CLOEXEC,
        Mode::empty(),
        resolve,
    )
    .map(File::from)
}

pub(crate) fn identity(_: &File, metadata: &Metadata) -> io::Result<FileIdentity> {
    Ok(FileIdentity(metadata.dev(), metadata.ino()))
}

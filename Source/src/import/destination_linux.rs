use std::fmt::Write as _;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags, ResolveFlags, fstatfs, major, minor, openat2};

use crate::import::model::Folder;
use crate::source::{BTRFS_MAGIC, Root, btrfs_info};

pub(super) fn read_file(parent: &File, name: &Path) -> io::Result<File> {
    let handle = open(parent, name, OFlags::PATH, Mode::empty())?;
    if !handle.metadata()?.is_file() {
        return Err(io::Error::other("Destination entry is not a regular file"));
    }
    use std::os::fd::AsRawFd;
    File::open(format!("/proc/self/fd/{}", handle.as_raw_fd()))
}

pub(super) fn open(parent: &File, name: &Path, flags: OFlags, mode: Mode) -> io::Result<File> {
    let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV;
    Ok(openat2(parent, name, flags | OFlags::CLOEXEC, mode, resolve)?.into())
}

pub(super) fn local(root: &Root) -> io::Result<bool> {
    // ext, XFS, Btrfs, F2FS, FAT, exFAT, NTFS, overlayfs and tmpfs.
    let kind = fstatfs(root.handle())?.f_type as u32;
    Ok(matches!(
        kind,
        0xef53
            | 0x58465342
            | BTRFS_MAGIC
            | 0xf2f52010
            | 0x4d44
            | 0x2011bab0
            | 0x5346544e
            | 0x794c7630
            | 0x01021994
    ))
}

pub fn is_fixed(folder: &Folder) -> io::Result<bool> {
    let root = folder.check()?;
    let kind = fstatfs(root.handle())?.f_type as u32;
    if matches!(kind, 0x794c7630 | 0x01021994) {
        return Ok(true);
    }
    let pending = if kind == BTRFS_MAGIC {
        let info = btrfs_info(root.handle())?;
        let mut uuid = String::with_capacity(36);
        for (index, byte) in info.uuid.iter().enumerate() {
            if matches!(index, 4 | 6 | 8 | 10) {
                uuid.push('-');
            }
            write!(uuid, "{byte:02x}").expect("writing to a String");
        }
        // st_dev identifies the subvolume. Check all backing devices of the filesystem.
        let devices = Path::new("/sys/fs/btrfs").join(uuid).join("devices");
        let blocks = fs::read_dir(devices)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()?;
        if blocks.is_empty() || blocks.len() as u64 != info.device_count {
            return Ok(false);
        }
        blocks
    } else {
        let dev = folder.identity.0;
        vec![Path::new("/sys/dev/block").join(format!("{}:{}", major(dev), minor(dev)))]
    };
    fixed_devices(pending)
}

fn fixed_devices(mut pending: Vec<PathBuf>) -> io::Result<bool> {
    let mut seen = std::collections::HashSet::new();
    while let Some(block) = pending.pop() {
        let Ok(block) = fs::canonicalize(block) else {
            return Ok(false);
        };
        if !seen.insert(block.clone()) {
            continue;
        }
        let mut found = false;
        for ancestor in block.ancestors() {
            if fs::read_link(ancestor.join("subsystem")).is_ok_and(|link| {
                matches!(
                    link.file_name().and_then(|s| s.to_str()),
                    Some("usb" | "mmc")
                )
            }) {
                return Ok(false);
            }
            if let Ok(value) = fs::read_to_string(ancestor.join("removable")) {
                found = true;
                if value.trim() != "0" {
                    return Ok(false);
                }
            }
        }
        if let Ok(slaves) = fs::read_dir(block.join("slaves")) {
            for slave in slaves {
                pending.push(slave?.path());
                found = true;
            }
        }
        if !found {
            return Ok(false);
        }
    }
    Ok(true)
}

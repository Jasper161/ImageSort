use std::fs::{self, File};
use std::io;
use std::path::Path;

use rustix::fs::{
    AtFlags, Mode, OFlags, RenameFlags, ResolveFlags, fstatfs, fstatvfs, major, minor, mkdirat,
    openat2, renameat_with, statat, unlinkat,
};

use super::component;
use crate::import::model::{Folder, Stamp};
use crate::source::{Root, file_identity};

pub struct Destination(Root);
pub struct Parent(File);

impl Destination {
    pub fn open(folder: &Folder) -> io::Result<Self> {
        let root = folder.check()?;
        if !local(&root)? {
            return Err(io::Error::other(
                "Destination must be on a supported local filesystem",
            ));
        }
        Ok(Self(root))
    }

    pub fn parent(&self, path: &Path, create: bool) -> io::Result<Parent> {
        let mut current = self.0.handle().try_clone()?;
        for part in path.iter() {
            let name = component(Path::new(part))?;
            if create {
                match mkdirat(&current, name, Mode::from_bits_truncate(0o777)) {
                    Ok(()) | Err(rustix::io::Errno::EXIST) => (),
                    Err(error) => return Err(error.into()),
                }
            }
            let next = open(
                &current,
                Path::new(name),
                OFlags::RDONLY | OFlags::DIRECTORY,
                Mode::empty(),
            )?;
            // Also sync existing parents since an earlier attempt may have died after mkdir.
            if create {
                current.sync_all()?;
            }
            current = next;
        }
        Ok(Parent(current))
    }
}

impl Parent {
    pub fn available_bytes(&self) -> io::Result<u64> {
        let space = fstatvfs(&self.0)?;
        Ok(space.f_bavail.saturating_mul(space.f_frsize))
    }

    pub fn occupied(&self, name: &Path) -> io::Result<bool> {
        match statat(&self.0, component(name)?, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(true),
            Err(rustix::io::Errno::NOENT) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    pub fn read(&self, name: &Path) -> io::Result<File> {
        component(name)?;
        let handle = open(&self.0, name, OFlags::PATH, Mode::empty())?;
        if !handle.metadata()?.is_file() {
            return Err(io::Error::other("Destination entry is not a regular file"));
        }
        use std::os::fd::AsRawFd;
        File::open(format!("/proc/self/fd/{}", handle.as_raw_fd()))
    }

    pub fn create(&self, name: &Path) -> io::Result<File> {
        component(name)?;
        open(
            &self.0,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
            Mode::from_bits_truncate(0o666),
        )
    }

    pub fn remove_owned(&self, name: &Path, owner: &Stamp) -> io::Result<()> {
        let file = self.read(name)?;
        if !owner.can_remove() || Stamp::read(&file)? != *owner {
            return Err(io::Error::other(
                "Temporary file ownership could not be verified",
            ));
        }
        unlinkat(&self.0, component(name)?, AtFlags::empty())?;
        self.sync()
    }

    pub fn remove_incomplete(&self, name: &Path, file: File, owner: &Stamp) -> io::Result<()> {
        let entry = self.read(name)?;
        // The original handle prevents inode reuse even on filesystems without birth times.
        if !owner.same_identity(&Stamp::read(&entry)?) {
            return Err(io::Error::other("The incomplete stage was replaced"));
        }
        unlinkat(&self.0, component(name)?, AtFlags::empty())?;
        drop(file);
        self.sync()
    }

    pub fn publish(&self, temporary: &Path, output: &Path) -> io::Result<()> {
        self.move_to(temporary, self, output)
    }

    pub fn move_to(&self, name: &Path, parent: &Self, output: &Path) -> io::Result<()> {
        renameat_with(
            &self.0,
            component(name)?,
            &parent.0,
            component(output)?,
            RenameFlags::NOREPLACE,
        )?;
        Ok(())
    }

    pub fn sync(&self) -> io::Result<()> {
        self.0.sync_all()
    }

    pub fn identity(&self) -> io::Result<crate::source::FileIdentity> {
        file_identity(&self.0)
    }
}

fn open(parent: &File, name: &Path, flags: OFlags, mode: Mode) -> io::Result<File> {
    let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV;
    Ok(openat2(parent, name, flags | OFlags::CLOEXEC, mode, resolve)?.into())
}

fn local(root: &Root) -> io::Result<bool> {
    // ext, XFS, Btrfs, F2FS, FAT, exFAT, NTFS, overlayfs and tmpfs.
    let kind = fstatfs(root.handle())?.f_type as u32;
    Ok(matches!(
        kind,
        0xef53
            | 0x58465342
            | 0x9123683e
            | 0xf2f52010
            | 0x4d44
            | 0x2011bab0
            | 0x5346544e
            | 0x794c7630
            | 0x01021994
    ))
}

pub fn is_local(folder: &Folder) -> io::Result<bool> {
    local(&folder.check()?)
}

pub fn is_fixed(folder: &Folder) -> io::Result<bool> {
    let root = folder.check()?;
    let kind = fstatfs(root.handle())?.f_type as u32;
    if matches!(kind, 0x794c7630 | 0x01021994) {
        return Ok(true);
    }
    let dev = folder.identity.0;
    let block = Path::new("/sys/dev/block").join(format!("{}:{}", major(dev), minor(dev)));
    let mut pending = vec![block];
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

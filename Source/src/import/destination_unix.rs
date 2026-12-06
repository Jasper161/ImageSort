use std::fs::File;
use std::io;
use std::path::Path;

use super::component;
use crate::import::model::{Folder, Stamp};
use crate::source::{Root, file_identity};
use rustix::fs::{
    AtFlags, Mode, OFlags, RenameFlags, fstatvfs, mkdirat, renameat_with, statat, unlinkat,
};

#[cfg(target_os = "linux")]
#[path = "destination_linux.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "destination_macos.rs"]
mod os;
pub use os::is_fixed;
use os::{local, open, read_file};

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
                rustix::fs::fsync(&current)?;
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
        read_file(&self.0, name)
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
        Ok(rustix::fs::fsync(&self.0)?)
    }

    pub fn identity(&self) -> io::Result<crate::source::FileIdentity> {
        file_identity(&self.0)
    }
}

pub fn is_local(folder: &Folder) -> io::Result<bool> {
    local(&folder.check()?)
}

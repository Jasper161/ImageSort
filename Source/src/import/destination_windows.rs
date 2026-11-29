use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::{
    ffi::{OsStrExt, OsStringExt},
    fs::OpenOptionsExt,
    io::AsRawHandle,
};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::{
    BusType1394 as BUS_TYPE_FIREWIRE, BusTypeMmc as BUS_TYPE_MMC, BusTypeSd as BUS_TYPE_SD,
    BusTypeUsb as BUS_TYPE_USB, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_GENERIC_READ, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FileDispositionInfo, GetDiskFreeSpaceExW, GetDriveTypeW, GetVolumeInformationByHandleW,
    GetVolumePathNameW, MOVEFILE_WRITE_THROUGH, MoveFileExW, SetFileInformationByHandle,
};
use windows_sys::Win32::System::{
    IO::DeviceIoControl,
    Ioctl::{
        IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
        STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
    },
    WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
};

use super::component;
use crate::import::model::{Folder, Stamp};
use crate::source::windows::{check_directory, is_reparse, open_read_only};
use crate::source::{FileIdentity, file_identity};

pub struct Destination {
    folder: Folder,
    // Pin the canonical hierarchy during path-based Win32 operations.
    _ancestors: Vec<File>,
}

pub struct Parent {
    path: PathBuf,
    handles: Vec<File>,
}

impl Destination {
    pub fn open(folder: &Folder) -> io::Result<Self> {
        if !is_local(folder)? {
            return Err(io::Error::other("Destination must be on a local volume"));
        }
        let mut ancestors = Vec::new();
        let paths: Vec<_> = folder
            .path
            .ancestors()
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
        for path in paths.into_iter().rev() {
            let handle = open_read_only(path)?;
            check_directory(&handle)?;
            ancestors.push(handle);
        }
        folder.check()?;
        if file_identity(
            ancestors
                .last()
                .ok_or_else(|| io::Error::other("Missing destination root"))?,
        )? != folder.identity
        {
            return Err(io::Error::other("Destination folder changed"));
        }
        Ok(Self {
            folder: folder.clone(),
            _ancestors: ancestors,
        })
    }

    pub fn parent(&self, path: &Path, create: bool) -> io::Result<Parent> {
        let mut current = self.folder.path.clone();
        let mut handles = vec![
            self._ancestors
                .last()
                .expect("checked destination root")
                .try_clone()?,
        ];
        for part in path.iter() {
            current.push(component(Path::new(part))?);
            if create {
                match fs::create_dir(&current) {
                    Ok(()) => (),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(error) => return Err(error),
                }
            }
            let handle = open_read_only(&current)?;
            check_directory(&handle)?;
            if file_identity(&handle)?.0 != self.folder.identity.0 {
                return Err(io::Error::other("Destination crosses a volume boundary"));
            }
            handles.push(handle);
        }
        Ok(Parent {
            path: current,
            handles,
        })
    }
}

impl Parent {
    pub fn available_bytes(&self) -> io::Result<u64> {
        let path = wide(&self.path);
        let mut bytes = 0;
        // The validated directory handles remain open during this volume query.
        let success = unsafe {
            GetDiskFreeSpaceExW(
                path.as_ptr(),
                &mut bytes,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if success == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(bytes)
    }

    fn join(&self, name: &Path) -> io::Result<PathBuf> {
        Ok(self.path.join(component(name)?))
    }

    pub fn occupied(&self, name: &Path) -> io::Result<bool> {
        match fs::symlink_metadata(self.join(name)?) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub fn read(&self, name: &Path) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.join(name)?)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || is_reparse(&metadata) {
            return Err(io::Error::other("Destination entry is not a regular file"));
        }
        Ok(file)
    }

    pub fn create(&self, name: &Path) -> io::Result<File> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.join(name)?)
    }

    pub fn pin_identity(&self, name: &Path) -> io::Result<File> {
        // Keep the identity alive without preventing the existing write or final rename.
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.join(name)?)
    }

    pub fn remove_owned(&self, name: &Path, owner: &Stamp) -> io::Result<()> {
        let file = OpenOptions::new()
            .access_mode(FILE_GENERIC_READ | DELETE)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.join(name)?)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || is_reparse(&metadata)
            || !owner.can_remove()
            || Stamp::read(&file)? != *owner
        {
            return Err(io::Error::other(
                "Temporary file ownership could not be verified",
            ));
        }
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // Delete the verified handle, so a change to the name cannot redirect cleanup.
        if unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                (&raw const disposition).cast(),
                std::mem::size_of_val(&disposition) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn remove_incomplete(&self, name: &Path, file: File, owner: &Stamp) -> io::Result<()> {
        drop(file);
        self.remove_owned(name, owner)
    }

    pub fn publish(&self, temporary: &Path, output: &Path) -> io::Result<()> {
        self.move_to(temporary, self, output)
    }

    pub fn move_to(&self, name: &Path, parent: &Self, output: &Path) -> io::Result<()> {
        let source = wide(&self.join(name)?);
        let output = wide(&parent.join(output)?);
        // Both directories are held. No replacement or cross-volume copy flags.
        if unsafe { MoveFileExW(source.as_ptr(), output.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn sync(&self) -> io::Result<()> {
        // Windows publication requests write-through and staging flushes the file handle.
        // A Windows directory handle does not provide the Linux directory fsync contract.
        Ok(())
    }

    pub fn identity(&self) -> io::Result<FileIdentity> {
        file_identity(self.handles.last().expect("checked parent handle"))
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn volume(folder: &Folder) -> io::Result<PathBuf> {
    let path = wide(&folder.path);
    let mut root = vec![0u16; 32768];
    if unsafe { GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let end = root
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(root.len());
    Ok(std::ffi::OsString::from_wide(&root[..end]).into())
}

pub fn is_local(folder: &Folder) -> io::Result<bool> {
    let root = wide(&volume(folder)?);
    Ok(matches!(
        unsafe { GetDriveTypeW(root.as_ptr()) },
        DRIVE_FIXED | DRIVE_REMOVABLE
    ))
}

pub fn is_fixed(folder: &Folder) -> io::Result<bool> {
    let volume = volume(folder)?;
    if unsafe { GetDriveTypeW(wide(&volume).as_ptr()) } != DRIVE_FIXED {
        return Ok(false);
    }
    let name = volume.to_string_lossy();
    let name = name.trim_end_matches('\\');
    let drive = name.strip_prefix(r"\\?\").unwrap_or(name);
    let device = if drive.len() == 2 && drive.ends_with(':') {
        format!(r"\\.\{drive}")
    } else {
        name.to_owned()
    };
    let Ok(file) = OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(device)
    else {
        return Ok(false);
    };
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut descriptor = [0u32; 256];
    let mut returned = 0;
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            std::mem::size_of_val(&query) as u32,
            descriptor.as_mut_ptr().cast(),
            std::mem::size_of_val(&descriptor) as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 || (returned as usize) < std::mem::size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
        return Ok(false);
    }
    // The buffer is aligned and the returned descriptor covers these fields.
    let descriptor = unsafe { &*descriptor.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>() };
    Ok(!descriptor.RemovableMedia
        && !matches!(
            descriptor.BusType,
            BUS_TYPE_USB | BUS_TYPE_SD | BUS_TYPE_MMC | BUS_TYPE_FIREWIRE | 0
        ))
}

pub fn is_ntfs(file: &File) -> bool {
    let mut name = [0u16; 32];
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    ok != 0 && name[..5] == [78, 84, 70, 83, 0]
}

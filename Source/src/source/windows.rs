use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::mem::MaybeUninit;
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::path::{Component, Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetFileInformationByHandle,
};

use super::{Entry, FileIdentity};

pub struct Root {
    path: PathBuf,
    handle: File,
}

pub struct Directory {
    path: PathBuf,
    // Keep the checked directories open without delete sharing while using their paths.
    _handles: Vec<File>,
}

impl Root {
    pub fn handle(&self) -> &File {
        &self.handle
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let handle = source_options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(path)?;
        check_directory(&handle)?;
        let path = fs::canonicalize(path)?;
        Ok(Self { path, handle })
    }

    pub fn directory(&self, relative: &Path) -> io::Result<Directory> {
        let mut path = self.path.clone();
        let root = open_read_only(&path)?;
        let metadata = check_directory(&root)?;
        if identity(&root, &metadata)? != identity(&self.handle, &self.handle.metadata()?)? {
            return Err(io::Error::other("Source root changed. Rescan the folder."));
        }
        let mut handles = vec![root];
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return Err(io::Error::other("Invalid relative source path"));
            };
            path.push(name);
            let handle = open_read_only(&path)?;
            check_directory(&handle)?;
            handles.push(handle);
        }
        Ok(Directory {
            path,
            _handles: handles,
        })
    }

    pub fn open_file(&self, relative: &Path) -> io::Result<File> {
        let parent = self.directory(relative.parent().expect("source file has a parent"))?;
        let file = open_read_only(
            &parent
                .path
                .join(relative.file_name().expect("source basename")),
        )?;
        if is_reparse(&file.metadata()?) {
            return Err(io::Error::other(
                "Source file became a link or reparse point",
            ));
        }
        Ok(file)
    }
}

impl Directory {
    pub fn entries(&self) -> io::Result<impl Iterator<Item = io::Result<OsString>> + use<>> {
        Ok(fs::read_dir(&self.path)?.map(|entry| entry.map(|e| e.file_name())))
    }

    pub fn inspect(&self, name: &OsStr, include_files: bool) -> io::Result<Option<Entry>> {
        let path = self.path.join(name);
        let metadata = fs::symlink_metadata(&path)?;
        if is_reparse(&metadata) {
            return Ok(None);
        }
        if metadata.is_dir() {
            return Ok(Some(Entry::Directory));
        }
        if !include_files || !metadata.is_file() {
            return Ok(None);
        }
        let file = source_options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .open(&path)?;
        let metadata = file.metadata()?;
        if is_reparse(&metadata) {
            return Ok(None);
        }
        Entry::classify(&file, &metadata)
    }
}

pub(crate) fn open_read_only(path: &Path) -> io::Result<File> {
    source_options().read(true).open(path)
}

fn source_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    options
}

pub(crate) fn check_directory(file: &File) -> io::Result<Metadata> {
    let metadata = file.metadata()?;
    if !metadata.is_dir() || is_reparse(&metadata) {
        return Err(io::Error::other(
            "Source directory is a link, reparse point, or non-directory",
        ));
    }
    Ok(metadata)
}

pub(crate) fn is_reparse(metadata: &Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

pub(crate) fn identity(file: &File, _: &Metadata) -> io::Result<FileIdentity> {
    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // The file handle is live, and the API initializes the struct on success.
    let info = unsafe {
        if GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) == 0 {
            return Err(io::Error::last_os_error());
        }
        info.assume_init()
    };
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok(FileIdentity(u64::from(info.dwVolumeSerialNumber), index))
}

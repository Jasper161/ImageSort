use std::{ffi::CStr, io, os::fd::AsRawFd};

use crate::import::model::Folder;
use crate::source::Root;
pub(super) use crate::source::macos::{open_child as open, read_file};

pub(super) fn local(root: &Root) -> io::Result<bool> {
    let mount = rustix::fs::fstatfs(root.handle())?;
    // Darwin returns the filesystem type in a NUL-terminated f_fstypename buffer.
    let kind = unsafe { CStr::from_ptr(mount.f_fstypename.as_ptr()) };
    // Import recovery needs a stable identity from creation through rename and remount.
    Ok(mount.f_flags & libc::MNT_LOCAL as u32 != 0 && matches!(kind.to_bytes(), b"apfs" | b"hfs"))
}

pub fn is_fixed(folder: &Folder) -> io::Result<bool> {
    unsafe extern "C" {
        fn imagesort_internal_volume(fd: i32) -> bool;
    }
    let root = folder.check()?;
    // Foundation checks the volume of this live directory handle.
    Ok(unsafe { imagesort_internal_volume(root.handle().as_raw_fd()) })
}

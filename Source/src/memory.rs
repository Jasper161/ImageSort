const GIB: u64 = 1 << 30;
pub const SAVING_PREVIEW_CACHE_BYTES: usize = 128 << 20;
pub const SAVING_THUMBNAIL_CACHE_BYTES: usize = 8 << 20;
pub const SAVING_ORIGINAL_CACHE_BYTES: usize = 16 << 20;
pub const SAVING_TEXTURE_CACHE_BYTES: usize = 16 << 20;
pub const SAVING_DECODE_BYTES: usize = 256 << 20;
pub const SAVING_PREVIEW_EDGE: usize = 2048;
pub const SAVING_LOOKAHEAD: isize = 8;

pub fn default_ram_saving() -> bool {
    saves_by_default(total_memory())
}

fn saves_by_default(total: Option<u64>) -> bool {
    total.is_some_and(|total| total > 0 && total <= 8 * GIB)
}

#[cfg(windows)]
fn total_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;

    let mut kib = 0;
    // The API writes the number of installed KiB to this variable.
    let success = unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) };
    (success != 0).then(|| kib.checked_mul(1024)).flatten()
}

#[cfg(windows)]
pub fn available_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // The struct is initialized and its size is set as required by Win32.
    let success = unsafe { GlobalMemoryStatusEx(&mut status) };
    (success != 0).then_some(status.ullAvailPhys)
}

#[cfg(target_os = "macos")]
fn total_memory() -> Option<u64> {
    unsafe extern "C" {
        fn imagesort_total_memory() -> u64;
    }
    // NSProcessInfo returns the installed memory in bytes.
    let bytes = unsafe { imagesort_total_memory() };
    (bytes != 0).then_some(bytes)
}

#[cfg(target_os = "macos")]
pub fn available_memory() -> Option<u64> {
    unsafe extern "C" {
        fn imagesort_available_memory() -> u64;
    }
    // The native helper returns zero if Mach cannot supply VM statistics.
    let bytes = unsafe { imagesort_available_memory() };
    (bytes != 0).then_some(bytes)
}

#[cfg(target_os = "linux")]
fn total_memory() -> Option<u64> {
    meminfo("MemTotal:")
}

#[cfg(target_os = "linux")]
pub fn available_memory() -> Option<u64> {
    meminfo("MemAvailable:")
}

#[cfg(target_os = "linux")]
fn meminfo(key: &str) -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    info.lines()
        .find_map(|line| line.strip_prefix(key))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)
}

#[test]
fn saving_defaults_to_enabled_through_eight_gib_of_physical_ram() {
    assert!(saves_by_default(Some(4 * GIB)));
    assert!(saves_by_default(Some(8 * GIB)));
    assert!(!saves_by_default(Some(8 * GIB + 1)));
    assert!(!saves_by_default(Some(16 * GIB)));
    assert!(!saves_by_default(None));
}

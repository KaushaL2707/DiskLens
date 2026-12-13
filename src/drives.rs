use std::path::PathBuf;
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives,
};

pub struct Drive {
    pub root: PathBuf,
    pub total: u64,
    pub free: u64,
}

pub fn list() -> Vec<Drive> {
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for i in 0..26 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = char::from(b'A' + i);
        let root = format!("{letter}:\\");
        let wide: Vec<_> = root.encode_utf16().chain([0]).collect();
        let (mut free, mut total) = (0, 0);
        // Query fixed drives only. Removable and network locations use the picker.
        unsafe {
            if GetDriveTypeW(wide.as_ptr()) == 3
                && GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, std::ptr::null_mut())
                    != 0
                && total > 0
            {
                drives.push(Drive {
                    root: root.into(),
                    total,
                    free,
                });
            }
        }
    }
    drives
}

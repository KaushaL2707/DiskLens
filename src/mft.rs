use crate::{
    cache::{Directory, Report, Tree},
    scan,
};
use ntfs_reader::{MftScan, ROOT_RECORD, Volume};
use std::{
    collections::HashMap,
    ffi::OsString,
    io,
    path::Path,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW, GetVolumeInformationW,
};

fn device(root: &Path) -> Option<String> {
    let &[letter, b':', b'\\'] = root.as_os_str().as_encoded_bytes() else {
        return None;
    };
    if !letter.is_ascii_alphabetic() {
        return None;
    }
    let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
    let mut fs = [0u16; 32];
    // Only a fixed NTFS drive root may be opened as a volume.
    unsafe {
        if GetDriveTypeW(drive.as_ptr()) != 3
            || GetVolumeInformationW(
                drive.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs.as_mut_ptr(),
                fs.len() as u32,
            ) == 0
        {
            return None;
        }
    }
    fs[..5]
        .iter()
        .copied()
        .eq("NTFS\0".encode_utf16())
        .then(|| format!(r"\\.\{}:", letter as char))
}

pub fn scan_or_fallback(
    root: &Path,
    cancel: &AtomicBool,
    progress: &AtomicU64,
) -> io::Result<Report> {
    if let Some(path) = device(root)
        && let Ok(volume) = Volume::new(path)
        && let Ok(report) = read(volume, root, cancel, progress)
    {
        return Ok(report);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    scan::scan(root, cancel, progress)
}

enum Item {
    Directory(u64),
    File(u64),
}

// Full NTFS references include a sequence number, so a reused slot cannot adopt stale children.
type Children = HashMap<u64, Vec<(OsString, Item)>>;

fn read(
    volume: Volume,
    root: &Path,
    cancel: &AtomicBool,
    progress: &AtomicU64,
) -> io::Result<Report> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let mut scan = MftScan::new(volume).map_err(io::Error::other)?;
    let mut children = Children::new();
    let mut root_id = None;
    let mut skipped = 0;
    let mut files = 0;
    while let Some(chunk) = scan.next_chunk().map_err(io::Error::other)? {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if root_id.is_none() {
            root_id = chunk
                .record(ROOT_RECORD)
                .filter(|r| r.is_directory() && r.is_used())
                .map(|r| r.reference());
        }
        for file in chunk.files() {
            let Some(info) = file.standard_information() else {
                skipped += 1;
                continue;
            };
            if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                skipped += 1;
                continue;
            }
            let dir = file.is_directory();
            let size = if dir {
                0
            } else {
                file.data_streams()
                    .find(|stream| stream.name.is_none())
                    .map_or(0, |s| s.size)
            };
            let mut links = file.hard_links().peekable();
            if links.peek().is_none() {
                skipped += 1;
            }
            for link in links {
                let name = link.to_os_string();
                if Path::new(&name).file_name() != Some(name.as_os_str())
                    || name
                        .as_encoded_bytes()
                        .iter()
                        .any(|b| matches!(b, 0 | b':'))
                {
                    skipped += 1;
                    continue;
                }
                let item = if dir {
                    Item::Directory(file.reference())
                } else {
                    files += 1;
                    Item::File(size)
                };
                children
                    .entry(link.parent_reference())
                    .or_default()
                    .push((name, item));
            }
        }
        progress.store(files, Ordering::Relaxed);
    }
    let root_id = root_id.ok_or(io::ErrorKind::InvalidData)?;
    if !children.contains_key(&root_id) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // Live NTFS writes can invalidate individual records during a scan.
    skipped += scan.corrupt_records();
    drop(scan);
    let report = summarize(root, root_id, children, skipped, cancel)?;
    progress.store(report.files, Ordering::Relaxed);
    Ok(report)
}

fn summarize(
    root: &Path,
    root_id: u64,
    mut children: Children,
    skipped: u64,
    cancel: &AtomicBool,
) -> io::Result<Report> {
    let mut tree = Tree::default();
    tree.reserve_folder();
    let mut pending = vec![(root_id, 0usize)];
    while let Some((id, parent)) = pending.pop() {
        let Some(items) = children.remove(&id) else {
            continue;
        };
        let mut dir = Directory::default();
        for (name, item) in items {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            match item {
                Item::Directory(child) => {
                    let index = tree.reserve_folder();
                    dir.add_dir(name, index);
                    pending.push((child, index));
                }
                Item::File(size) => dir.add_file(name, size),
            }
        }
        tree.finish(parent, dir);
    }
    tree.add_skips(
        skipped
            + children
                .values()
                .map(|items| items.len() as u64)
                .sum::<u64>(),
    );
    drop(children);
    Report::build(root, tree, true, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_and_network_paths_never_select_a_volume() {
        for path in [
            r"C:\Users",
            r"C:",
            r"\\host\share\",
            r"\\.\C:",
            r"C:\folder\..",
        ] {
            assert!(device(Path::new(path)).is_none());
        }
    }

    #[test]
    fn links_empty_folders_and_disconnected_children() {
        let root = Path::new(r"C:\");
        let children = HashMap::from([
            (
                5,
                vec![
                    ("first".into(), Item::Directory(7)),
                    ("empty".into(), Item::Directory(8)),
                    ("a".into(), Item::File(4)),
                ],
            ),
            (
                7,
                vec![
                    ("link".into(), Item::File(4)),
                    ("big".into(), Item::File(10)),
                ],
            ),
            (9, vec![("unreachable".into(), Item::File(1000))]),
        ]);
        let mut r = summarize(root, 5, children, 1, &AtomicBool::new(false)).unwrap();
        assert!(r.mft);
        assert_eq!((r.files, r.folders, r.skipped, r.bytes), (3, 2, 2, 18));
        assert_eq!(
            r.entries.iter().map(|e| e.bytes).collect::<Vec<_>>(),
            [14, 4, 0]
        );
        assert_eq!(r.largest[0].path, root.join(r"first\big"));
        r.browse(0);
        assert_eq!((r.files, r.bytes, r.largest.len()), (2, 14, 2));
        assert_eq!(r.skipped, 2);
        r.up();
        assert_eq!(r.bytes, 18);
    }
}

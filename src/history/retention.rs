use flate2::read::GzDecoder;
use std::{
    fs::{self, File},
    io::{self, Read},
    os::windows::fs::MetadataExt,
    path::Path,
    time::Duration,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

fn legacy_suffix(suffix: &str) -> bool {
    let Some(stem) = suffix
        .strip_suffix(").tmp")
        .or_else(|| suffix.strip_suffix(").damaged"))
    else {
        return false;
    };
    let Some((pid, thread)) = stem.split_once("-ThreadId(") else {
        return false;
    };
    pid.parse::<u32>().is_ok() && thread.parse::<u64>().is_ok()
}

pub(super) fn snapshot_dir(current: &Path) -> io::Result<&Path> {
    let dir = current.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if dir.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(dir)
}

pub(super) fn prune(current: &Path, max_bytes: u64, max_count: usize) -> io::Result<()> {
    let dir = snapshot_dir(current)?;
    let mut result = Ok(());
    let mut snapshots = Vec::new();
    let mut remove = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let path = item.path();
        if path == current {
            continue;
        }
        let name = item.file_name();
        let Some((key, suffix)) = name.to_str().and_then(|n| n.split_once('.')) else {
            continue;
        };
        if key.len() != 16
            || !key
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            continue;
        }
        let meta = item.metadata()?;
        if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            continue;
        }
        let modified = meta.modified()?;
        // Another scan may still be preparing its replacement file.
        if suffix != "gz"
            && (!legacy_suffix(suffix)
                || modified.elapsed().unwrap_or_default() < Duration::from_secs(86400))
        {
            continue;
        }
        let mut magic = [0; 4];
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    result = Err(e);
                }
                continue;
            }
        };
        if GzDecoder::new(file).read_exact(&mut magic).is_err() || &magic != b"DL01" {
            continue;
        }
        if suffix == "gz" {
            snapshots.push((modified, path, meta.len()));
        } else {
            remove.push(path);
        }
    }
    // Never evict the baseline just committed, even if it exceeds the budget alone.
    snapshots.sort_unstable_by_key(|s| std::cmp::Reverse(s.0));
    let mut remaining = max_bytes.saturating_sub(current.metadata()?.len());
    for (i, (_, path, bytes)) in snapshots.into_iter().enumerate() {
        if i + 1 >= max_count || bytes > remaining {
            remaining = 0;
            remove.push(path);
        } else {
            remaining -= bytes;
        }
    }
    for path in remove {
        if let Err(e) = fs::remove_file(path)
            && e.kind() != io::ErrorKind::NotFound
        {
            result = Err(e);
        }
    }
    result
}

#[cfg(test)]
mod tests;

mod retention;

use crate::cache::Report;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::{OsStr, OsString},
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, BufReader, BufWriter, Read, Write},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub struct Change {
    pub name: OsString,
    pub before: Option<u64>,
    pub after: Option<u64>,
    pub index: Option<usize>,
}

#[derive(Default)]
pub struct Comparison {
    pub previous: Option<SystemTime>,
    pub coverage_changed: bool,
    pub saved: bool,
    pub cleanup_failed: bool,
    pub reset: bool,
    changes: HashMap<usize, Vec<Change>>,
    added: HashSet<usize>,
}

impl Comparison {
    pub fn rows(&self, report: &Report) -> &[Change] {
        self.changes
            .get(report.folder_ids().last().unwrap())
            .map_or(&[], Vec::as_slice)
    }

    pub fn is_new(&self, report: &Report) -> bool {
        report.folder_ids().iter().any(|id| self.added.contains(id))
    }
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn check(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(io::ErrorKind::Interrupted.into())
    } else {
        Ok(())
    }
}

fn write_name(out: &mut impl Write, name: &OsStr) -> io::Result<()> {
    let units: Vec<_> = name.encode_wide().collect();
    out.write_all(
        &u16::try_from(units.len())
            .map_err(|_| invalid())?
            .to_le_bytes(),
    )?;
    for unit in units {
        out.write_all(&unit.to_le_bytes())?;
    }
    Ok(())
}

fn number(input: &mut impl Read) -> io::Result<u64> {
    let mut buf = [0; 8];
    input.read_exact(&mut buf)?;
    Ok(u64::from_le_bytes(buf))
}

fn read_name(input: &mut impl Read, max: usize) -> io::Result<OsString> {
    let mut pair = [0; 2];
    input.read_exact(&mut pair)?;
    let n = usize::from(u16::from_le_bytes(pair));
    if n == 0 || n > max {
        return Err(invalid());
    }
    let mut units = Vec::with_capacity(n);
    for _ in 0..n {
        input.read_exact(&mut pair)?;
        units.push(u16::from_le_bytes(pair));
    }
    Ok(OsString::from_wide(&units))
}

// Breadth-first sibling groups let us stream the previous tree without loading every path.
fn encode(report: &Report, mut out: impl Write, cancel: &AtomicBool) -> io::Result<()> {
    out.write_all(b"DL01")?;
    write_name(&mut out, report.path.as_os_str())?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    for n in [now, report.skipped, report.bytes, report.folders] {
        out.write_all(&n.to_le_bytes())?;
    }
    let mut queue = VecDeque::from([0]);
    while let Some(id) = queue.pop_front() {
        check(cancel)?;
        out.write_all(&(report.subfolders(id).count() as u64).to_le_bytes())?;
        for (_, name, child, size) in report.subfolders(id) {
            write_name(&mut out, name)?;
            out.write_all(&size.to_le_bytes())?;
            queue.push_back(child);
        }
    }
    Ok(())
}

fn compare(report: &Report, mut input: impl Read, cancel: &AtomicBool) -> io::Result<Comparison> {
    let mut magic = [0; 4];
    input.read_exact(&mut magic)?;
    if &magic != b"DL01" || Path::new(&read_name(&mut input, 32768)?) != report.path {
        return Err(invalid());
    }
    let previous = UNIX_EPOCH
        .checked_add(Duration::from_secs(number(&mut input)?))
        .ok_or_else(invalid)?;
    let mut result = Comparison {
        previous: Some(previous),
        coverage_changed: number(&mut input)? != report.skipped,
        ..Default::default()
    };
    let mut queue = VecDeque::from([(Some(0), number(&mut input)?)]);
    let mut remaining = number(&mut input)?;
    if remaining > 20_000_000 {
        return Err(invalid());
    }
    let mut matched = Vec::new();
    while let Some((current, mut old_files)) = queue.pop_front() {
        check(cancel)?;
        let count = number(&mut input)?;
        remaining = remaining.checked_sub(count).ok_or_else(invalid)?;
        let mut children = HashMap::new();
        let mut new_files = 0;
        if let Some(id) = current {
            matched.push(id);
            new_files = report.folder_bytes(id);
            for (index, name, child, size) in report.subfolders(id) {
                children.insert(name, (index, child, size));
                new_files -= size;
            }
        }
        for _ in 0..count {
            let name = read_name(&mut input, 255)?;
            let before = number(&mut input)?;
            old_files = old_files.checked_sub(before).ok_or_else(invalid)?;
            let found = children.remove(name.as_os_str());
            queue.push_back((found.map(|f| f.1), before));
            let after = found.map(|f| f.2);
            if let Some(id) = current
                && after != Some(before)
            {
                result.changes.entry(id).or_default().push(Change {
                    name,
                    before: Some(before),
                    after,
                    index: found.map(|f| f.0),
                });
            }
        }
        let Some(id) = current else { continue };
        for (name, (index, child, after)) in children {
            result.added.insert(child);
            result.changes.entry(id).or_default().push(Change {
                name: name.into(),
                before: None,
                after: Some(after),
                index: Some(index),
            });
        }
        if old_files != new_files {
            result.changes.entry(id).or_default().push(Change {
                name: "Files in this folder".into(),
                before: Some(old_files),
                after: Some(new_files),
                index: None,
            });
        }
    }
    if remaining != 0 || input.read(&mut [0])? != 0 {
        return Err(invalid());
    }
    // A parent may be unchanged even though two children grew and shrank by the same amount.
    for id in matched.into_iter().rev() {
        for (index, name, child, size) in report.subfolders(id) {
            if let Some(rows) = result.changes.get(&child)
                && rows
                    .iter()
                    .map(|r| i128::from(r.after.unwrap_or(0)) - i128::from(r.before.unwrap_or(0)))
                    .sum::<i128>()
                    == 0
            {
                result.changes.entry(id).or_default().push(Change {
                    name: name.into(),
                    before: Some(size),
                    after: Some(size),
                    index: Some(index),
                });
            }
        }
    }
    for rows in result.changes.values_mut() {
        rows.sort_unstable_by_key(|r| {
            std::cmp::Reverse(r.before.unwrap_or(0).abs_diff(r.after.unwrap_or(0)))
        });
    }
    Ok(result)
}

pub struct Pending {
    comparison: Comparison,
    temp: PathBuf,
    target: PathBuf,
}

impl Pending {
    pub fn commit(mut self) -> Comparison {
        self.comparison.saved = retention::snapshot_dir(&self.target).is_ok()
            && fs::rename(&self.temp, &self.target).is_ok();
        if self.comparison.saved {
            self.temp.clear();
            self.comparison.cleanup_failed =
                retention::prune(&self.target, 32 * 1024 * 1024, 8).is_err();
        }
        std::mem::take(&mut self.comparison)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.temp.as_os_str().is_empty() && retention::snapshot_dir(&self.temp).is_ok() {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

fn location(root: &Path, mft: bool, dir: &Path) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    root.hash(&mut hasher);
    mft.hash(&mut hasher);
    if let Some(prefix) = root.ancestors().last() {
        let wide: Vec<_> = prefix.as_os_str().encode_wide().chain([0]).collect();
        let mut serial = 0;
        unsafe {
            windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW(
                wide.as_ptr(),
                std::ptr::null_mut(),
                0,
                &mut serial,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            );
        }
        serial.hash(&mut hasher);
    }
    dir.join(format!("{:016x}.gz", hasher.finish()))
}

pub fn prepare(report: &Report, cancel: &AtomicBool) -> io::Result<Pending> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?;
    let dir = PathBuf::from(base).join("DiskLens").join("Snapshots");
    fs::create_dir_all(&dir)?;
    let target = location(&report.path, report.mft, &dir);
    prepare_at(report, cancel, target)
}

fn prepare_at(report: &Report, cancel: &AtomicBool, target: PathBuf) -> io::Result<Pending> {
    check(cancel)?;
    retention::snapshot_dir(&target)?;
    let comparison = match File::open(&target) {
        Ok(file) => match compare(report, BufReader::new(GzDecoder::new(file)), cancel) {
            Ok(c) => c,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::InvalidData
                        | io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::InvalidInput
                ) =>
            {
                Comparison {
                    reset: true,
                    ..Default::default()
                }
            }
            Err(e) => return Err(e),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Comparison::default(),
        Err(e) => return Err(e),
    };
    let temp = target.with_extension(format!(
        "{}-{:?}.tmp",
        std::process::id(),
        std::thread::current().id()
    ));
    let file = File::create_new(&temp)?;
    let pending = Pending {
        comparison,
        temp,
        target,
    };
    let mut out = BufWriter::with_capacity(65536, GzEncoder::new(file, Compression::fast()));
    encode(report, &mut out, cancel)?;
    out.into_inner()
        .map_err(|e| e.into_error())?
        .finish()?
        .sync_all()?;
    Ok(pending)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::Directory;

    fn sample(second: bool) -> Report {
        let mut dirs: Vec<_> = (0..5).map(|_| Directory::default()).collect();
        dirs[0].add_dir("photos".into(), 1);
        dirs[0].add_dir(if second { "新" } else { "gone" }.into(), 2);
        dirs[0].add_file("loose".into(), if second { 12 } else { 4 });
        dirs[1].add_dir("larger".into(), 3);
        dirs[1].add_dir("smaller".into(), 4);
        dirs[2].add_file("data".into(), if second { 3 } else { 6 });
        dirs[3].add_file("data".into(), if second { 8 } else { 5 });
        dirs[4].add_file("data".into(), if second { 2 } else { 5 });
        dirs[0].skipped = u64::from(second);
        Report::build(
            Path::new(r"Z:\test"),
            dirs.into(),
            false,
            &AtomicBool::new(false),
        )
        .unwrap()
    }

    #[test]
    fn persisted_changes_and_cancelled_rescan() -> io::Result<()> {
        let first = sample(false);
        let mut second = sample(true);
        let cancel = AtomicBool::new(false);
        let dir = std::env::temp_dir().join(format!("disklens-history-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let target = location(&first.path, false, &dir);
        assert_ne!(target, location(&first.path, true, &dir));
        let baseline = prepare_at(&first, &cancel, target.clone())?.commit();
        assert!(baseline.previous.is_none() && baseline.saved);
        let original = fs::read(&target)?;
        drop(prepare_at(&second, &cancel, target.clone())?);
        assert!(prepare_at(&second, &AtomicBool::new(true), target.clone()).is_err());
        assert_eq!(original, fs::read(&target)?);
        let previous = prepare_at(&second, &cancel, target.clone())?.commit();
        assert!(previous.previous.is_some() && previous.saved && previous.coverage_changed);
        let rows = previous.rows(&second);
        assert_eq!(rows.len(), 4);
        assert_eq!((rows[0].before, rows[0].after), (Some(4), Some(12)));
        assert_eq!(rows[1].after, None);
        assert_eq!(rows[2].name, OsStr::new("新"));
        assert_eq!(rows[2].before, None);
        assert_eq!(rows[3].after, rows[3].before);
        second.browse(rows[2].index.unwrap());
        assert!(previous.is_new(&second));
        second.up();
        second.browse(rows[3].index.unwrap());
        assert_eq!(previous.rows(&second).len(), 2);
        second.up();
        let same = prepare_at(&second, &cancel, target.clone())?.commit();
        assert!(same.rows(&second).is_empty());
        fs::write(&target, &original[..original.len() - 4])?;
        let recovered = prepare_at(&first, &cancel, target.clone())?;
        let result = recovered.commit();
        assert!(
            result.reset && result.saved && result.previous.is_none() && !result.cleanup_failed
        );
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
        fs::remove_file(target)?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}

use super::{Report, Tree};
use std::{
    collections::{BTreeSet, HashSet},
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_DELETE, FILE_SHARE_READ, GetFileInformationByHandle,
};

pub enum State {
    Idle,
    Running(Job),
    Done(Summary),
    Cleaning(thread::JoinHandle<Result<(), String>>),
    Failed,
}

#[derive(Default)]
pub struct Selection {
    pub group: usize,
    pub selected: BTreeSet<usize>,
    pub reviewing: bool,
}

#[derive(Default)]
struct Progress {
    done: AtomicU64,
    total: AtomicU64,
    read: AtomicU64,
    cancel: AtomicBool,
}

pub struct Job {
    progress: Arc<Progress>,
    handle: thread::JoinHandle<Option<Summary>>,
}

impl Job {
    pub fn progress(&self) -> (u64, u64, u64) {
        (
            self.progress.done.load(Relaxed),
            self.progress.total.load(Relaxed),
            self.progress.read.load(Relaxed),
        )
    }

    pub fn stopping(&self) -> bool {
        self.progress.cancel.load(Relaxed)
    }
}

impl State {
    pub fn clean(&mut self, selection: Selection) {
        if !matches!(self, Self::Done(_)) {
            return;
        }
        if let Self::Done(summary) = std::mem::replace(self, Self::Idle) {
            *self = Self::Cleaning(thread::spawn(move || {
                summary.recycle(&selection, crate::recycle::send)
            }));
        }
    }

    pub fn finish_cleanup(&mut self) -> Option<Result<(), String>> {
        if let Self::Cleaning(task) = self
            && task.is_finished()
            && let Self::Cleaning(task) = std::mem::replace(self, Self::Idle)
        {
            return Some(task.join().unwrap_or_else(|_| {
                Err("Cleanup interrupted. Check the Recycle Bin and rescan.".into())
            }));
        }
        None
    }

    pub fn start(report: &Report) -> Self {
        let progress = Arc::<Progress>::default();
        let worker = progress.clone();
        let tree = report.tree.clone();
        let folder = *report.trail.last().unwrap();
        let root = report.path.clone();
        let handle = thread::spawn(move || find(tree, folder, root, &worker));
        Self::Running(Job { progress, handle })
    }

    pub fn stop(&self) {
        if let Self::Running(job) = self {
            job.progress.cancel.store(true, Relaxed);
        }
    }

    pub fn poll(&mut self) -> bool {
        if matches!(self, Self::Cleaning(_)) {
            return true;
        }
        let Self::Running(job) = self else {
            return false;
        };
        if !job.handle.is_finished() {
            return true;
        }
        if let Self::Running(job) = std::mem::replace(self, Self::Idle) {
            let cancelled = job.stopping();
            *self = match job.handle.join() {
                Ok(Some(summary)) if !cancelled => Self::Done(summary),
                Ok(_) => Self::Idle,
                Err(_) => Self::Failed,
            };
        }
        false
    }
}

#[derive(Clone, Copy, Default)]
pub struct FileRef {
    parent: u32,
    name: u32,
}

pub struct Group {
    pub bytes: u64,
    pub paths: Vec<FileRef>,
    ids: Vec<FileId>,
}

impl Group {
    fn extra(&self) -> u64 {
        self.bytes * (self.paths.len() as u64 - 1)
    }
}

pub struct Summary {
    pub groups: Vec<Group>,
    pub skipped: u64,
    pub savings: u64,
    tree: Arc<Tree>,
    root: PathBuf,
    parents: Vec<FileRef>,
}

impl Summary {
    fn recycle(
        &self,
        selection: &Selection,
        send: impl FnOnce(&[PathBuf], crate::recycle::Check) -> Result<(), String>,
    ) -> Result<(), String> {
        let invalid = "Select copies from one group and keep at least one file.";
        let group = self.groups.get(selection.group).ok_or(invalid)?;
        let chosen = &selection.selected;
        if !selection.reviewing
            || chosen.is_empty()
            || chosen.last().is_some_and(|&i| i >= group.paths.len())
        {
            return Err(invalid.into());
        }
        let keep = (0..group.paths.len())
            .find(|i| !chosen.contains(i))
            .ok_or(invalid)?;
        let changed = "A copy changed, is locked or cannot be checked. Rescan and review again.";
        let checked = |index: usize| -> Result<(PathBuf, File), String> {
            let path = self.path(&group.paths[index]);
            let meta = crate::cleanup::local_path(&path).map_err(|e| e.to_string())?;
            if !meta.is_file() || (index != keep && meta.permissions().readonly()) {
                return Err("Read-only or unavailable copy. No files moved.".into());
            }
            let sharing = if index == keep {
                FILE_SHARE_READ
            } else {
                FILE_SHARE_READ | FILE_SHARE_DELETE
            };
            let (file, id) = open_shared(&path, group.bytes, sharing).map_err(|_| changed)?;
            if group.ids[index] != id {
                return Err(changed.into());
            }
            Ok((path, file))
        };
        let (_, mut original) = checked(keep)?;
        let mut paths = Vec::new();
        let mut expected = std::collections::HashMap::new();
        let mut guards = Vec::new();
        let mut buf = vec![0; 128 * 1024];
        let progress = Progress::default();
        for &index in chosen {
            let (path, mut copy) = checked(index)?;
            if identical(&mut original, &mut copy, group.bytes, &mut buf, &progress) != Ok(true) {
                return Err(changed.into());
            }
            expected.insert(path.clone(), group.ids[index]);
            paths.push(path);
            guards.push(copy);
        }
        // Hold the survivor against writes and deletion through the shell operation.
        let bytes = group.bytes;
        send(
            &paths,
            Box::new(move |path| {
                expected.get(path).is_some_and(|wanted| {
                    crate::cleanup::local_path(path).is_ok()
                        && open_shared(path, bytes, FILE_SHARE_READ | FILE_SHARE_DELETE)
                            .is_ok_and(|(_, id)| id == *wanted)
                })
            }),
        )
    }

    pub fn path(&self, file: &FileRef) -> PathBuf {
        let mut parts = vec![self.tree.names.get(file.name)];
        let mut parent = file.parent;
        while parent != 0 {
            let dir = self.parents[parent as usize];
            parts.push(self.tree.names.get(dir.name));
            parent = dir.parent;
        }
        let mut path = self.root.clone();
        path.extend(parts.into_iter().rev());
        path
    }
}

fn find(tree: Arc<Tree>, folder: usize, root: PathBuf, progress: &Progress) -> Option<Summary> {
    // Keep one parent link per visited folder instead of millions of absolute paths.
    let mut files = Vec::with_capacity(tree.dirs[folder].files as usize);
    let mut parents = vec![FileRef::default()];
    let mut stack = vec![(folder, 0)];
    while let Some((id, parent)) = stack.pop() {
        if progress.cancel.load(Relaxed) {
            return None;
        }
        for row in tree.children(id) {
            let entry = FileRef {
                parent,
                name: row.name,
            };
            if row.dir != 0 {
                stack.push((row.dir as usize, parents.len() as u32));
                parents.push(entry);
            } else if row.bytes > 0 {
                files.push((row.bytes, entry));
            }
        }
    }
    files.sort_unstable_by_key(|f| std::cmp::Reverse(f.0));
    let candidates = files.chunk_by(|a, b| a.0 == b.0).filter(|g| g.len() > 1);
    progress
        .total
        .store(candidates.clone().map(|g| g.len() as u64).sum(), Relaxed);

    let mut result = Summary {
        groups: Vec::new(),
        skipped: 0,
        savings: 0,
        tree,
        root,
        parents,
    };
    let mut buf = vec![0; 128 * 1024];
    let mut matching = Vec::new();
    for same_size in candidates {
        let bytes = same_size[0].0;
        matching.clear();
        for &(_, file) in same_size {
            if progress.cancel.load(Relaxed) {
                return None;
            }
            match digest(&result.path(&file), bytes, true, &mut buf, progress) {
                Ok(hash) => matching.push((hash, file)),
                Err(_) => result.skipped += 1,
            }
            progress.done.fetch_add(1, Relaxed);
        }
        matching.sort_unstable_by_key(|e| e.0);
        for sample in matching.chunk_by(|a, b| a.0 == b.0).filter(|g| g.len() > 1) {
            if progress.cancel.load(Relaxed) {
                return None;
            }
            if bytes <= SAMPLE * 2 {
                result.verify(sample, bytes, &mut buf, progress)?;
                continue;
            }
            let mut full = Vec::with_capacity(sample.len());
            for &(_, file) in sample {
                if progress.cancel.load(Relaxed) {
                    return None;
                }
                match digest(&result.path(&file), bytes, false, &mut buf, progress) {
                    Ok(hash) => full.push((hash, file)),
                    Err(_) => result.skipped += 1,
                }
            }
            full.sort_unstable_by_key(|e| e.0);
            for group in full.chunk_by(|a, b| a.0 == b.0).filter(|g| g.len() > 1) {
                result.verify(group, bytes, &mut buf, progress)?;
            }
        }
    }
    result
        .groups
        .sort_unstable_by_key(|g| std::cmp::Reverse(g.extra()));
    result.savings = result.groups.iter().map(Group::extra).sum();
    Some(result)
}

pub(crate) type FileId = (u32, u32, u32);

fn open(path: &Path, bytes: u64) -> io::Result<(File, FileId)> {
    open_shared(path, bytes, FILE_SHARE_READ)
}

pub(crate) fn open_shared(path: &Path, bytes: u64, sharing: u32) -> io::Result<(File, FileId)> {
    let file = File::options()
        .read(true)
        .share_mode(sharing)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL)
        .open(path)?;
    // SAFETY: the open file owns the handle and info is writable for the call.
    let info = unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(file.as_raw_handle(), &mut info) == 0 {
            return Err(io::Error::last_os_error());
        }
        info
    };
    let excluded = FILE_ATTRIBUTE_DIRECTORY
        | FILE_ATTRIBUTE_REPARSE_POINT
        | FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    let length = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
    if length != bytes || info.nNumberOfLinks != 1 || info.dwFileAttributes & excluded != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((
        file,
        (
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ),
    ))
}

const SAMPLE: u64 = 4096;
type Digest = [u8; 32];

fn digest(
    path: &Path,
    bytes: u64,
    sample: bool,
    buf: &mut [u8],
    progress: &Progress,
) -> io::Result<Digest> {
    let (mut file, _) = open(path, bytes)?;
    if sample && bytes > SAMPLE * 2 {
        let (head, tail) = buf[..2 * SAMPLE as usize].split_at_mut(SAMPLE as usize);
        file.read_exact(head)?;
        file.seek(SeekFrom::Start(bytes - SAMPLE))?;
        file.read_exact(tail)?;
        progress.read.fetch_add(SAMPLE * 2, Relaxed);
        return Ok(*blake3::hash(&buf[..2 * SAMPLE as usize]).as_bytes());
    }
    let mut hash = blake3::Hasher::new();
    let mut left = bytes;
    while left > 0 {
        if progress.cancel.load(Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = left.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..n])?;
        hash.update(&buf[..n]);
        progress.read.fetch_add(n as u64, Relaxed);
        left -= n as u64;
    }
    Ok(*hash.finalize().as_bytes())
}

impl Summary {
    fn verify(
        &mut self,
        group: &[(Digest, FileRef)],
        bytes: u64,
        buf: &mut [u8],
        progress: &Progress,
    ) -> Option<()> {
        let mut pending: Vec<_> = group.iter().map(|e| e.1).collect();
        'retry: while pending.len() > 1 {
            if progress.cancel.load(Relaxed) {
                return None;
            }
            let first = pending.pop().unwrap();
            let Ok((mut original, id)) = open(&self.path(&first), bytes) else {
                self.skipped += 1;
                continue;
            };
            let mut paths = vec![first];
            let mut ids = vec![id];
            let mut seen = HashSet::from([id]);
            let mut unmatched = Vec::new();
            while let Some(other) = pending.pop() {
                if progress.cancel.load(Relaxed) {
                    return None;
                }
                let Ok((mut file, id)) = open(&self.path(&other), bytes) else {
                    self.skipped += 1;
                    continue;
                };
                if !seen.insert(id) {
                    self.skipped += 1;
                    continue;
                }
                match identical(&mut original, &mut file, bytes, buf, progress) {
                    Ok(true) => {
                        paths.push(other);
                        ids.push(id);
                    }
                    Ok(false) => unmatched.push(other),
                    Err(ReadError::Other) => self.skipped += 1,
                    Err(ReadError::Cancelled) => return None,
                    Err(ReadError::Reference) => {
                        self.skipped += 1;
                        pending.extend(unmatched);
                        pending.extend_from_slice(&paths[1..]);
                        pending.push(other);
                        continue 'retry;
                    }
                }
            }
            if paths.len() > 1 {
                self.groups.push(Group { bytes, paths, ids });
            }
            pending = unmatched;
        }
        Some(())
    }
}

#[derive(Debug, PartialEq)]
enum ReadError {
    Reference,
    Other,
    Cancelled,
}

fn identical(
    a: &mut (impl Read + Seek),
    b: &mut impl Read,
    mut left: u64,
    buf: &mut [u8],
    progress: &Progress,
) -> Result<bool, ReadError> {
    a.rewind().map_err(|_| ReadError::Reference)?;
    let (first, second) = buf.split_at_mut(buf.len() / 2);
    while left > 0 {
        if progress.cancel.load(Relaxed) {
            return Err(ReadError::Cancelled);
        }
        let n = left.min(first.len() as u64) as usize;
        a.read_exact(&mut first[..n])
            .map_err(|_| ReadError::Reference)?;
        b.read_exact(&mut second[..n])
            .map_err(|_| ReadError::Other)?;
        progress.read.fetch_add(2 * n as u64, Relaxed);
        if first[..n] != second[..n] {
            return Ok(false);
        }
        left -= n as u64;
    }
    Ok(true)
}

#[cfg(test)]
mod tests;

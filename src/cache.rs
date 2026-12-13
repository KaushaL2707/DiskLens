pub mod duplicates;

use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    ffi::{OsStr, OsString},
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const LARGEST_LIMIT: usize = 100;

#[derive(Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub bytes: u64,
    pub is_dir: bool,
}

#[derive(Default)]
pub struct Directory {
    rows: Vec<(OsString, u64, usize)>,
    pub skipped: u64,
}

impl Directory {
    pub fn add_file(&mut self, name: OsString, bytes: u64) {
        self.rows.push((name, bytes, 0));
    }
    pub fn add_dir(&mut self, name: OsString, id: usize) {
        self.rows.push((name, 0, id));
    }
}

#[derive(Clone, Copy)]
struct Row {
    bytes: u64,
    name: u32,
    // Directory zero is the root, so no child points back to it.
    dir: u32,
}

#[derive(Default)]
struct Folder {
    start: u32,
    len: u32,
    bytes: u64,
    files: u32,
    folders: u32,
    skipped: u64,
}

impl Folder {
    fn range(&self) -> std::ops::Range<usize> {
        self.start as usize..self.start as usize + self.len as usize
    }
}

#[derive(Default)]
struct Names {
    bytes: Vec<u8>,
    recent: Vec<u32>,
}

impl Names {
    fn get(&self, offset: u32) -> &OsStr {
        let start = offset as usize;
        let size = u16::from_le_bytes([self.bytes[start], self.bytes[start + 1]]) as usize;
        // SAFETY: offsets only come from insert; the exact OsStr bytes never leave this process.
        unsafe { OsStr::from_encoded_bytes_unchecked(&self.bytes[start + 2..start + 2 + size]) }
    }

    fn insert(&mut self, name: &OsStr) -> Option<u32> {
        let bytes = name.as_encoded_bytes();
        let length = u16::try_from(bytes.len()).ok()?;
        let offset = u32::try_from(self.bytes.len()).ok()?;
        if offset > 65536 {
            // A bounded table shares common names. Collisions only replace a cache slot.
            if self.recent.is_empty() {
                self.recent.resize(1 << 19, u32::MAX);
            }
            let mut hash = DefaultHasher::new();
            name.hash(&mut hash);
            let slot = hash.finish() as usize % self.recent.len();
            let existing = self.recent[slot];
            if existing != u32::MAX && self.get(existing) == name {
                return Some(existing);
            }
            self.recent[slot] = offset;
        }
        self.bytes.extend_from_slice(&length.to_le_bytes());
        self.bytes.extend_from_slice(bytes);
        Some(offset)
    }
}

#[derive(Default)]
pub struct Tree {
    dirs: Vec<Folder>,
    rows: Vec<Row>,
    names: Names,
    too_large: bool,
}

impl Tree {
    pub fn reserve_folder(&mut self) -> usize {
        let id = self.dirs.len();
        self.dirs.push(Folder::default());
        id
    }

    pub fn unreadable(&mut self, id: usize) {
        self.dirs[id].start = u32::MAX;
    }

    pub fn finish(&mut self, id: usize, dir: Directory) {
        let folder = &mut self.dirs[id];
        folder.start = self.rows.len() as u32;
        folder.len = dir.rows.len() as u32;
        folder.skipped = dir.skipped;
        for (name, bytes, child) in dir.rows {
            let Some(offset) = self.names.insert(&name) else {
                self.too_large = true;
                return;
            };
            self.rows.push(Row {
                bytes,
                name: offset,
                dir: child as u32,
            });
        }
    }

    pub fn add_skips(&mut self, count: u64) {
        self.dirs[0].skipped += count;
    }

    fn children(&self, id: usize) -> &[Row] {
        if self.dirs[id].start == u32::MAX {
            return &[];
        }
        &self.rows[self.dirs[id].range()]
    }

    fn history_folder(&self, root: &Path) -> Option<usize> {
        let path = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("DiskLens");
        let mut rel = path.iter();
        for part in root {
            if !part.eq_ignore_ascii_case(rel.next()?) {
                return None;
            }
        }
        let app = rel.try_fold(0, |parent, name| {
            self.children(parent)
                .iter()
                .find(|r| r.dir != 0 && self.names.get(r.name).eq_ignore_ascii_case(name))
                .map(|r| r.dir as usize)
        })?;
        let children = self.children(app);
        let snapshots = children.iter().find(|r| {
            r.dir != 0
                && self
                    .names
                    .get(r.name)
                    .eq_ignore_ascii_case(OsStr::new("Snapshots"))
        })?;
        Some(if app != 0 && children.len() == 1 {
            app
        } else {
            snapshots.dir as usize
        })
    }
}

#[cfg(test)]
impl From<Vec<Directory>> for Tree {
    fn from(dirs: Vec<Directory>) -> Self {
        let mut tree = Tree::default();
        for dir in dirs {
            let id = tree.reserve_folder();
            tree.finish(id, dir);
        }
        tree
    }
}

pub struct Report {
    tree: Arc<Tree>,
    trail: Vec<usize>,
    pub path: PathBuf,
    pub mft: bool,
    pub entries: Vec<Entry>,
    pub largest: Vec<Entry>,
    pub files: u64,
    pub folders: u64,
    pub skipped: u64,
    pub bytes: u64,
}

impl Report {
    pub fn folder_ids(&self) -> &[usize] {
        &self.trail
    }

    pub fn folder_bytes(&self, id: usize) -> u64 {
        self.tree.dirs[id].bytes
    }

    pub fn subfolders(&self, id: usize) -> impl Iterator<Item = (usize, &OsStr, usize, u64)> {
        self.tree
            .children(id)
            .iter()
            .enumerate()
            .filter(|(_, row)| row.dir != 0)
            .map(|(index, row)| {
                (
                    index,
                    self.tree.names.get(row.name),
                    row.dir as usize,
                    row.bytes,
                )
            })
    }

    pub fn build(root: &Path, mut tree: Tree, mft: bool, cancel: &AtomicBool) -> io::Result<Self> {
        if tree.too_large
            || tree.rows.len() >= u32::MAX as usize
            || tree.dirs.len() >= u32::MAX as usize
        {
            return Err(io::Error::other(
                "This location exceeds the in-memory index limit. Choose a smaller folder.",
            ));
        }
        tree.names.recent = Vec::new();
        let excluded = tree.history_folder(root);
        // Parent IDs precede descendants in both scanners.
        for index in (0..tree.dirs.len()).rev() {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let (parents, children) = tree.dirs.split_at_mut(index + 1);
            let dir = &mut parents[index];
            if dir.start == u32::MAX {
                continue;
            }
            let rows = &mut tree.rows[dir.range()];
            let mut n = 0;
            for i in 0..rows.len() {
                let mut row = rows[i];
                if row.dir == 0 {
                    dir.files += 1;
                } else {
                    if Some(row.dir as usize) == excluded {
                        continue;
                    }
                    let child = &children[row.dir as usize - index - 1];
                    if child.start == u32::MAX {
                        dir.skipped += 1;
                        continue;
                    }
                    dir.files += child.files;
                    dir.folders += child.folders + 1;
                    dir.skipped += child.skipped;
                    row.bytes = child.bytes;
                }
                dir.bytes = dir
                    .bytes
                    .checked_add(row.bytes)
                    .ok_or(io::ErrorKind::InvalidData)?;
                rows[n] = row;
                n += 1;
            }
            dir.len = n as u32;
            rows[..n].sort_unstable_by(|a, b| {
                b.bytes
                    .cmp(&a.bytes)
                    .then_with(|| tree.names.get(a.name).cmp(tree.names.get(b.name)))
            });
        }
        let mut report = Self {
            tree: Arc::new(tree),
            trail: vec![0],
            path: root.to_owned(),
            mft,
            entries: Vec::new(),
            largest: Vec::new(),
            files: 0,
            folders: 0,
            skipped: 0,
            bytes: 0,
        };
        report.populate();
        Ok(report)
    }

    pub fn can_go_up(&self) -> bool {
        self.trail.len() > 1
    }

    pub fn browse(&mut self, index: usize) {
        let child = &self.tree.children(*self.trail.last().unwrap())[index];
        if child.dir != 0 {
            self.trail.push(child.dir as usize);
            self.path.push(self.tree.names.get(child.name));
            self.populate();
        }
    }

    pub fn up(&mut self) {
        if self.can_go_up() {
            self.trail.pop();
            self.path.pop();
            self.populate();
        }
    }

    fn populate(&mut self) {
        let id = *self.trail.last().unwrap();
        let dir = &self.tree.dirs[id];
        self.bytes = dir.bytes;
        self.files = dir.files.into();
        self.folders = dir.folders.into();
        // Unresolved MFT records have no reliable parent, so show a drive-wide count.
        self.skipped = if self.mft {
            self.tree.dirs[0].skipped
        } else {
            dir.skipped
        };
        self.entries = self
            .tree
            .children(id)
            .iter()
            .map(|r| Entry {
                path: self.path.join(self.tree.names.get(r.name)),
                bytes: r.bytes,
                is_dir: r.dir != 0,
            })
            .collect();

        // Each folder total bounds its files. Only queue the next largest sibling in each folder.
        self.largest.clear();
        let mut heap = BinaryHeap::new();
        if let Some(first) = self.tree.children(id).first() {
            heap.push((first.bytes, Reverse(0usize), id, self.path.clone()));
        }
        while let Some((bytes, Reverse(i), current, path)) = heap.pop() {
            let rows = self.tree.children(current);
            let row = &rows[i];
            if row.dir == 0 {
                self.largest.push(Entry {
                    path: path.join(self.tree.names.get(row.name)),
                    bytes,
                    is_dir: false,
                });
                if self.largest.len() == LARGEST_LIMIT {
                    break;
                }
            } else if let Some(first) = self.tree.children(row.dir as usize).first() {
                heap.push((
                    first.bytes,
                    Reverse(0),
                    row.dir as usize,
                    path.join(self.tree.names.get(row.name)),
                ));
            }
            if let Some(next) = rows.get(i + 1) {
                heap.push((next.bytes, Reverse(i + 1), current, path));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_preserve_windows_encoding_and_share_duplicates() {
        use std::os::windows::ffi::OsStringExt;
        let mut names = Names::default();
        for i in 0..6000 {
            names.insert(OsStr::new(&format!("file-name-{i}"))).unwrap();
        }
        let name = OsString::from_wide(&[0xd800, 97]);
        let first = names.insert(&name).unwrap();
        assert_eq!(names.insert(&name), Some(first));
        assert_eq!(names.get(first), name);
    }

    #[test]
    fn child_rankings_are_independent_of_the_root_top_100() {
        let root = Path::new(r"Z:\");
        let mut dirs: Vec<_> = (0..4).map(|_| Directory::default()).collect();
        for i in 0..100 {
            dirs[0].add_file(i.to_string().into(), 100);
        }
        dirs[0].add_dir("small".into(), 1);
        dirs[0].add_dir("denied".into(), 2);

        dirs[1].add_dir("empty".into(), 3);
        dirs[1].add_file("résumé".into(), 7);
        dirs[1].skipped = 1;
        let mut tree = Tree::from(dirs);
        tree.unreadable(2);
        let mut report = Report::build(root, tree, false, &AtomicBool::new(false)).unwrap();
        assert_eq!(
            (report.files, report.folders, report.skipped, report.bytes),
            (101, 2, 2, 10007)
        );
        assert_eq!(report.largest.len(), 100);
        assert!(report.largest.iter().all(|e| e.bytes == 100));
        report.browse(100);
        assert_eq!(report.largest[0].path, root.join(r"small\résumé"));
        assert_eq!(
            (report.files, report.folders, report.skipped, report.bytes),
            (1, 1, 1, 7)
        );
        report.browse(1);
        assert!(report.entries.is_empty() && report.largest.is_empty());
        report.up();
        report.up();
        assert_eq!(report.path, root);
        assert_eq!(report.entries.len(), 101);
    }
}

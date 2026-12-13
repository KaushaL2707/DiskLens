use crate::cache::{Directory, Report, Tree};
use std::{
    ffi::OsString,
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    sync::{Condvar, Mutex},
    thread,
};

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

struct Queue {
    tree: Tree,
    pending: Vec<(PathBuf, usize)>,
    active: usize,
}

impl Queue {
    fn finish(&mut self, id: usize, mut dir: Directory, children: &mut Vec<(PathBuf, OsString)>) {
        for (path, name) in children.drain(..) {
            let child = self.tree.reserve_folder();
            dir.add_dir(name, child);
            self.pending.push((path, child));
        }
        self.tree.finish(id, dir);
    }
}

fn read(
    items: fs::ReadDir,
    children: &mut Vec<(PathBuf, OsString)>,
    cancel: &AtomicBool,
    progress: &AtomicU64,
) -> Directory {
    let mut dir = Directory::default();
    for item in items {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok((item, meta)) = item.and_then(|item| item.metadata().map(|meta| (item, meta)))
        else {
            dir.skipped += 1;
            continue;
        };
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            dir.skipped += 1;
        } else if meta.is_dir() {
            children.push((item.path(), item.file_name()));
        } else {
            dir.add_file(item.file_name(), meta.len());
            progress.fetch_add(1, Ordering::Relaxed);
        }
    }
    dir
}

pub fn scan(root: &Path, cancel: &AtomicBool, progress: &AtomicU64) -> io::Result<Report> {
    progress.store(0, Ordering::Relaxed);
    let mut children = Vec::new();
    let dir = read(fs::read_dir(root)?, &mut children, cancel, progress);
    let mut state = Queue {
        tree: Tree::default(),
        pending: Vec::new(),
        active: 0,
    };
    state.tree.reserve_folder();
    state.finish(0, dir, &mut children);
    let workers = if state.pending.is_empty() {
        0
    } else {
        thread::available_parallelism()
            .map_or(4, usize::from)
            .min(12)
    };
    let queue = Mutex::new(state);
    let ready = Condvar::new();
    let worker = || {
        let mut children = Vec::new();
        let mut state = queue.lock().unwrap();
        loop {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let Some((path, id)) = state.pending.pop() else {
                // New work is possible while another worker is reading a directory.
                if state.active == 0 {
                    break;
                }
                state = ready.wait(state).unwrap();
                continue;
            };
            state.active += 1;
            drop(state);
            let dir = fs::read_dir(path).map(|items| read(items, &mut children, cancel, progress));
            state = queue.lock().unwrap();
            state.active -= 1;
            if let Ok(dir) = dir {
                if !children.is_empty() {
                    ready.notify_all();
                }
                state.finish(id, dir, &mut children);
            } else {
                state.tree.unreadable(id);
            }
        }
        ready.notify_all();
    };

    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(worker);
        }
    });
    if cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let report = Report::build(root, queue.into_inner().unwrap().tree, false, cancel)?;
    progress.store(report.files, Ordering::Relaxed);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "manual read-only full-drive timing"]
    fn benchmark_c() -> io::Result<()> {
        let start = std::time::Instant::now();
        let report = scan(
            Path::new(r"C:\"),
            &AtomicBool::new(false),
            &AtomicU64::new(0),
        )?;
        println!(
            "fallback {:.3}s files {} folders {} skipped {} bytes {}",
            start.elapsed().as_secs_f64(),
            report.files,
            report.folders,
            report.skipped,
            report.bytes
        );
        assert_eq!(
            report.bytes,
            report.entries.iter().map(|entry| entry.bytes).sum::<u64>()
        );
        Ok(())
    }

    #[test]
    fn nested_totals_and_largest_files() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("disklens-test-{}", std::process::id()));
        fs::create_dir(&root)?;
        let nested = root.join("folder").join("nested");
        fs::create_dir_all(&nested)?;
        fs::create_dir(root.join("empty"))?;
        fs::write(root.join("loose"), [0; 200])?;
        for size in 1..=101 {
            fs::write(nested.join(size.to_string()), vec![0; size])?;
        }
        let progress = AtomicU64::new(0);
        let result = scan(&root, &AtomicBool::new(false), &progress);
        fs::remove_dir_all(&root)?;
        let report = result?;
        assert_eq!((report.files, report.folders, report.skipped), (102, 3, 0));
        assert_eq!(progress.load(Ordering::Relaxed), 102);
        assert_eq!(report.bytes, 5351);
        assert_eq!(report.entries.len(), 3);
        assert_eq!(report.entries[0].bytes, 5151);
        assert!(report.entries[0].is_dir);
        assert_eq!(report.entries[1].path, root.join("loose"));
        assert_eq!(report.entries[2].bytes, 0);
        assert_eq!(report.largest.len(), 100);
        assert_eq!(report.largest[0].bytes, 200);
        assert_eq!(report.largest[99].path, nested.join("3"));
        assert!(report.largest.windows(2).all(|w| w[0].bytes >= w[1].bytes));
        Ok(())
    }

    #[test]
    fn parallel_subtrees_preserve_row_totals_and_top_100() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("disklens-wide-{}", std::process::id()));
        fs::create_dir(&root)?;
        for group in 0..2 {
            for child in 1..=60 {
                let path = root.join(group.to_string()).join(child.to_string());
                fs::create_dir_all(&path)?;
                fs::write(path.join("data"), vec![0; group * 60 + child])?;
            }
        }
        let progress = AtomicU64::new(0);
        let result = scan(&root, &AtomicBool::new(false), &progress);
        fs::remove_dir_all(&root)?;
        let report = result?;
        assert_eq!(progress.load(Ordering::Relaxed), 120);
        assert_eq!(
            (report.files, report.folders, report.skipped, report.bytes),
            (120, 122, 0, 7260)
        );
        assert_eq!(report.entries.len(), 2);
        assert_eq!(report.entries[0].bytes, 5430);
        assert_eq!(report.entries[1].bytes, 1830);
        assert_eq!(
            report.largest.iter().map(|e| e.bytes).collect::<Vec<_>>(),
            (21..=120).rev().collect::<Vec<_>>()
        );
        Ok(())
    }

    #[test]
    fn cached_navigation_survives_removal() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("disklens-cache-{}", std::process::id()));
        fs::create_dir(&root)?;
        let nested = root.join("photos").join("empty");
        fs::create_dir_all(&nested)?;
        fs::write(root.join("photos").join("café"), [0; 3])?;
        fs::write(root.join("loose"), [0; 2])?;
        let result = scan(&root, &AtomicBool::new(false), &AtomicU64::new(0));
        let fresh = scan(
            &root.join("photos"),
            &AtomicBool::new(false),
            &AtomicU64::new(0),
        );
        fs::remove_dir_all(&root)?;
        let mut report = result?;
        let fresh = fresh?;
        report.browse(0);
        assert_eq!(report.entries, fresh.entries);
        assert_eq!(report.largest, fresh.largest);
        assert_eq!((report.files, report.folders, report.bytes), (1, 1, 3));
        assert_eq!(report.entries[1].path, nested);
        assert_eq!(report.largest[0].path, root.join("photos").join("café"));
        report.browse(1);
        assert!(report.entries.is_empty() && report.largest.is_empty());
        report.up();
        assert_eq!(report.entries[1].path, nested);
        report.up();
        assert_eq!((report.files, report.folders, report.bytes), (2, 2, 5));
        Ok(())
    }

    #[test]
    fn cancellation_and_invalid_root_return_errors() {
        let progress = AtomicU64::new(0);
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let result = scan(root, &AtomicBool::new(true), &progress);
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::Interrupted));
        assert!(scan(&root.join("Cargo.toml"), &AtomicBool::new(false), &progress).is_err());
    }
}

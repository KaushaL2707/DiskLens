use super::*;
use std::fs;

#[test]
#[ignore = "Windows Recycle Bin integration with three disposable copies"]
fn recycle_disposable_copies() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("disklens-test-copies-{}", std::process::id()));
    fs::create_dir(&dir)?;
    for file in ["original.txt", "copy1.txt", "copy2.txt"] {
        fs::write(dir.join(file), b"test fixture")?;
    }
    let p = Progress::default();
    let report = crate::scan::scan(&dir, &p.cancel, &p.done)?;
    let summary = find(report.tree, 0, dir.clone(), &p).unwrap();
    let survivor = summary.path(&summary.groups[0].paths[2]);
    summary
        .recycle(
            &Selection {
                group: 0,
                selected: [0, 1].into(),
                reviewing: true,
            },
            crate::recycle::send,
        )
        .unwrap();
    assert_eq!(fs::read_dir(&dir)?.count(), 1);
    assert_eq!(fs::read(survivor)?, b"test fixture");
    fs::remove_dir_all(dir)
}

#[test]
fn verifies_only_current_subtree_and_counts_extra_copies() -> io::Result<()> {
    let root = std::env::temp_dir().join(format!("disklens-dupes-{}", std::process::id()));
    fs::create_dir(&root)?;
    let scope = root.join("projects");
    let nested = scope.join("archive");
    fs::create_dir_all(&nested)?;
    let mut data = vec![42; 256 * 1024 + 13];
    for path in [
        root.join("outside"),
        scope.join("a"),
        nested.join("b"),
        nested.join("résumé"),
    ] {
        fs::write(path, &data)?;
    }
    data[130_000] = 0;
    fs::write(scope.join("different-middle"), &data)?;
    for file in ["tiny", "copy", "gone", "resized", "linked"] {
        fs::write(scope.join(file), b"abc")?;
    }
    fs::hard_link(scope.join("linked"), scope.join("alias"))?;
    fs::write(scope.join("other"), b"xyz")?;
    fs::write(scope.join("empty"), [])?;
    fs::write(nested.join("empty"), [])?;
    fs::write(scope.join("unique"), b"unique")?;

    let p = Progress::default();
    let mut report = crate::scan::scan(&root, &p.cancel, &p.done)?;
    report.browse(report.entries.iter().position(|e| e.path == scope).unwrap());
    fs::remove_file(scope.join("gone"))?;
    fs::remove_file(scope.join("unique"))?;
    fs::write(scope.join("resized"), b"different length")?;
    let p = Progress::default();
    let mut result = find(report.tree.clone(), report.trail[1], scope.clone(), &p).unwrap();
    assert_eq!(p.total.load(Relaxed), 11);
    assert_eq!(p.done.load(Relaxed), 11);
    assert_eq!(result.skipped, 4);
    assert_eq!(result.savings, data.len() as u64 * 2 + 3);
    assert_eq!(result.groups.len(), 2);
    let large = &result.groups[0];
    assert_eq!(large.paths.len(), 3);
    let paths: Vec<_> = large.paths.iter().map(|f| result.path(f)).collect();
    assert!(paths.contains(&nested.join("résumé")));
    assert!(
        paths
            .iter()
            .all(|p| p.starts_with(&scope) && p != &scope.join("different-middle"))
    );
    assert_eq!(result.groups[1].paths.len(), 2);

    let alias = ([0; 32], large.paths[0]);
    result
        .verify(&[alias, alias], data.len() as u64, &mut [0; 8192], &p)
        .unwrap();
    assert_eq!((result.groups.len(), result.skipped), (2, 5));
    let mut state = State::start(&report);
    state.stop();
    while state.poll() {
        std::thread::yield_now();
    }
    assert!(matches!(state, State::Idle));
    fs::remove_dir_all(root)
}

#[test]
fn comparison_detects_mismatch_read_failures_and_cancellation() {
    let p = Progress::default();
    let compare =
        |a: &[u8], mut b: &[u8]| identical(&mut io::Cursor::new(a), &mut b, 5, &mut [0; 4], &p);
    assert_eq!(compare(b"12345", b"12346"), Ok(false));
    assert_eq!(compare(b"12", b"12345"), Err(ReadError::Reference));
    assert_eq!(compare(b"12345", b"12"), Err(ReadError::Other));
    p.cancel.store(true, Relaxed);
    assert_eq!(compare(b"12345", b"12345"), Err(ReadError::Cancelled));
}

#[test]
fn cleanup_protects_survivor_and_rechecks_before_sending() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("disklens-copies-review-{}", std::process::id()));
    fs::create_dir(&dir)?;
    for name in ["a", "b", "c"] {
        fs::write(dir.join(name), b"copy")?;
    }
    let p = Progress::default();
    let report = crate::scan::scan(&dir, &p.cancel, &p.done)?;
    let summary = find(report.tree, 0, dir.clone(), &p).unwrap();
    let paths: Vec<_> = summary.groups[0]
        .paths
        .iter()
        .map(|f| summary.path(f))
        .collect();
    let mut selection = Selection::default();
    let never = |_: &[PathBuf], _: crate::recycle::Check| -> Result<(), String> {
        panic!("invalid selection reached shell")
    };
    assert!(summary.recycle(&selection, never).is_err());
    selection.selected.extend([0, 1]);
    assert!(summary.recycle(&selection, never).is_err());
    selection.reviewing = true;
    summary
        .recycle(&selection, |sent, check| {
            assert!(check(&sent[0]));
            assert!(!check(&paths[2]));
            assert_eq!(sent, &paths[..2]);
            assert!(File::options().write(true).open(&paths[2]).is_err());
            Ok(())
        })
        .unwrap();
    selection.selected.insert(2);
    assert!(summary.recycle(&selection, never).is_err());
    selection.selected.remove(&2);
    fs::write(&paths[1], b"edit")?;
    assert!(summary.recycle(&selection, never).is_err());
    fs::remove_file(&paths[2])?;
    assert!(summary.recycle(&selection, never).is_err());
    fs::remove_dir_all(dir)
}

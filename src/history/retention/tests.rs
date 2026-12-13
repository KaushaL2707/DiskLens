use super::prune;
use flate2::{Compression, write::GzEncoder};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

fn fixture() -> io::Result<PathBuf> {
    let id = std::process::id();
    let thread = std::thread::current().id();
    let dir = std::env::temp_dir().join(format!("disklens-retention-{id}-{thread:?}"));
    fs::create_dir(&dir)?;
    Ok(dir)
}

fn gzip(path: &Path, magic: &[u8], age_hours: u64) -> io::Result<()> {
    let mut writer = GzEncoder::new(File::create_new(path)?, Compression::fast());
    writer.write_all(magic)?;
    let modified = SystemTime::now() - Duration::from_secs(age_hours * 3600);
    writer.finish()?.set_modified(modified)
}

#[test]
fn evicts_oldest_by_count_then_bytes_but_keeps_current() -> io::Result<()> {
    let dir = fixture()?;
    let [current, oldest, middle, newest] = [1, 2, 3, 4].map(|i| dir.join(format!("{i:016x}.gz")));
    for (path, age) in [(&current, 5), (&oldest, 4), (&middle, 3), (&newest, 2)] {
        gzip(path, b"DL01", age)?;
    }
    prune(&current, u64::MAX, 3)?;
    assert!(!oldest.exists() && middle.exists() && newest.exists());
    let size = current.metadata()?.len();
    prune(&current, 2 * size, 8)?;
    assert!(!middle.exists() && newest.exists());
    prune(&current, size - 1, 8)?;
    assert!(current.exists() && !newest.exists());
    fs::remove_file(current)?;
    fs::remove_dir(dir)
}

#[test]
fn locked_snapshot_does_not_block_other_cleanup() -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = fixture()?;
    let [current, locked, old] = [1, 2, 3].map(|i| dir.join(format!("{i:016x}.gz")));
    for path in [&current, &locked, &old] {
        gzip(path, b"DL01", 2)?;
    }
    let handle = File::options().read(true).share_mode(0).open(&locked)?;
    assert!(prune(&current, 1, 1).is_err());
    drop(handle);
    assert!(!old.exists() && locked.exists() && current.exists());
    fs::remove_file(current)?;
    fs::remove_file(locked)?;
    fs::remove_dir(dir)
}

#[test]
fn cleans_only_stale_disklens_artifacts() -> io::Result<()> {
    let dir = fixture()?;
    let current = dir.join("0123456789abcdef.gz");
    let active = dir.join("0123456789abcdef.123-ThreadId(4).tmp");
    let unrelated = dir.join("0123456789abcdeg.gz");
    let wrong_magic = dir.join("123456789abcdef0.gz");
    let folder = dir.join("ffffffffffffffff.gz");
    fs::create_dir(&folder)?;
    gzip(&current, b"DL01", 0)?;
    gzip(&active, b"DL01", 1)?;
    gzip(&unrelated, b"DL01", 48)?;
    gzip(&wrong_magic, b"OTHER", 48)?;
    for ext in ["tmp", "damaged"] {
        let path = dir.join(format!("0123456789abcdef.123-ThreadId(5).{ext}"));
        gzip(&path, b"DL01", 25)?;
        prune(&current, 1, 1)?;
        assert!(!path.exists());
    }
    for path in [current, active, unrelated, wrong_magic] {
        assert!(path.is_file());
        fs::remove_file(path)?;
    }
    fs::remove_dir(folder)?;
    fs::remove_dir(dir)
}

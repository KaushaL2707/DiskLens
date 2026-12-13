use std::{
    fs, io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Component, Path, PathBuf, Prefix},
    thread::{self, JoinHandle},
};
use windows::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_LocalAppData, FOLDERID_Profile, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, GetDriveTypeW,
};

type Task = JoinHandle<Result<(Vec<Item>, Option<String>), String>>;
pub enum State {
    Scanning(Task),
    Cleaning(Task),
    Ready {
        items: Vec<Item>,
        reviewing: bool,
        message: Option<String>,
    },
    Failed(String),
}

pub struct Item {
    pub name: &'static str,
    pub path: PathBuf,
    pub bytes: u64,
    pub files: u64,
    pub blocked: Option<String>,
    pub selected: bool,
    fingerprint: blake3::Hash,
}

impl State {
    pub fn scan() -> Self {
        Self::Scanning(thread::spawn(|| Ok((list()?, None))))
    }

    pub fn clean(&mut self) -> bool {
        let Self::Ready {
            items,
            reviewing: true,
            ..
        } = self
        else {
            return false;
        };
        if !items.iter().any(|i| i.selected) {
            return false;
        }
        let reviewed = std::mem::take(items);
        *self = Self::Cleaning(thread::spawn(move || {
            let message = match validate(&reviewed, &locations()?).and_then(|paths| {
                crate::recycle::send(
                    &paths,
                    Box::new(move |path| {
                        reviewed
                            .iter()
                            .any(|i| i.selected && i.path == path && unchanged(i))
                    }),
                )
            }) {
                Ok(()) => {
                    "Moved selected caches to the Recycle Bin. Refresh any earlier drive scan."
                        .to_string()
                }
                Err(reason) => format!("Cleanup stopped. {reason} Check the refreshed list."),
            };
            Ok((list()?, Some(message)))
        }));
        true
    }

    pub fn poll(&mut self) -> bool {
        let (Self::Scanning(task) | Self::Cleaning(task)) = self else {
            return false;
        };
        if !task.is_finished() {
            return true;
        }
        let (Self::Scanning(task) | Self::Cleaning(task)) =
            std::mem::replace(self, Self::Failed(String::new()))
        else {
            unreachable!()
        };
        *self = match task.join() {
            Ok(Ok((items, message))) => Self::Ready {
                items,
                reviewing: false,
                message,
            },
            Ok(Err(error)) => Self::Failed(error),
            Err(_) => {
                Self::Failed("Cache check stopped unexpectedly. Refresh to check again.".into())
            }
        };
        false
    }
}

type Location = (&'static str, PathBuf);

fn known_folder(id: &windows_core::GUID) -> Result<PathBuf, String> {
    // The shell allocates this absolute path for the current Windows account.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map_err(|e| e.to_string())?;
        let result = PathBuf::from(std::ffi::OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0.cast()));
        Ok(result)
    }
}

fn locations() -> Result<Vec<Location>, String> {
    let profile = known_folder(&FOLDERID_Profile)?;
    let local = known_folder(&FOLDERID_LocalAppData)?;
    Ok(vec![
        ("Gradle", profile.join(r".gradle\caches")),
        ("Cargo downloads", profile.join(r".cargo\registry\cache")),
        ("npm", local.join(r"npm-cache\_cacache")),
        ("Yarn", local.join(r"Yarn\Cache")),
        ("pip", local.join(r"pip\Cache")),
        ("NuGet HTTP", local.join(r"NuGet\v3-cache")),
        ("Dart & Flutter packages", local.join(r"Pub\Cache\hosted")),
    ])
}

fn safe_attributes(meta: &fs::Metadata) -> io::Result<()> {
    if meta.file_attributes()
        & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_SYSTEM)
        != 0
    {
        return Err(io::Error::other(
            "Contains a link, offline item or system file.",
        ));
    }
    Ok(())
}

pub fn local_path(path: &Path) -> io::Result<fs::Metadata> {
    let invalid = || io::Error::other("Use a regular path on a local fixed drive.");
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(invalid());
    };
    if !matches!(prefix.kind(), Prefix::Disk(_))
        || !path.is_absolute()
        || path.file_name().is_none()
    {
        return Err(invalid());
    }
    let mut ancestors: Vec<_> = path.ancestors().collect();
    let root = ancestors.pop().ok_or_else(invalid)?;
    let wide: Vec<_> = root.as_os_str().encode_wide().chain([0]).collect();
    if unsafe { GetDriveTypeW(wide.as_ptr()) } != 3 {
        return Err(invalid());
    }
    for dir in ancestors.into_iter().rev() {
        let name = dir.file_name().ok_or_else(invalid)?;
        if dir.parent() == Some(root)
            && [
                "Windows",
                "Program Files",
                "Program Files (x86)",
                "ProgramData",
                "System Volume Information",
            ]
            .iter()
            .any(|s| name.eq_ignore_ascii_case(s))
        {
            return Err(io::Error::other(
                "System and installed application folders are excluded.",
            ));
        }
        let raw = name.as_encoded_bytes();
        if raw.ends_with(b".")
            || raw.ends_with(b" ")
            || raw.contains(&b':')
            || name.eq_ignore_ascii_case("$Recycle.Bin")
        {
            return Err(invalid());
        }
        let meta = dir.symlink_metadata()?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("Linked folders and files are excluded."));
        }
        if dir.parent() == Some(root)
            && !dir
                .canonicalize()?
                .file_name()
                .is_some_and(|resolved| resolved.eq_ignore_ascii_case(name))
        {
            return Err(invalid());
        }
        if dir == path {
            safe_attributes(&meta)?;
            return Ok(meta);
        }
    }
    Err(invalid())
}

fn inventory(item: &mut Item) -> io::Result<()> {
    let path = &item.path;
    let meta = local_path(path)?;
    if !meta.is_dir() {
        return Err(io::Error::other("Expected a cache folder."));
    }
    let mut hash = blake3::Hasher::new();
    hash.update(&meta.creation_time().to_le_bytes());
    let mut stack = vec![path.to_owned()];
    while let Some(dir) = stack.pop() {
        let mut entries = fs::read_dir(&dir)?.collect::<io::Result<Vec<_>>>()?;
        entries.sort_by_cached_key(|e| e.file_name());
        for entry in entries {
            let meta = entry.metadata()?;
            safe_attributes(&meta)?;
            let path = entry.path();
            hash.update(path.as_os_str().as_encoded_bytes());
            hash.update(&[0, meta.is_dir() as u8]);
            hash.update(&meta.creation_time().to_le_bytes());
            if meta.is_dir() {
                // Windows can update a directory timestamp after its children have settled.
                stack.push(path);
            } else {
                hash.update(&meta.len().to_le_bytes());
                hash.update(&meta.last_write_time().to_le_bytes());
                item.files += 1;
                item.bytes = item
                    .bytes
                    .checked_add(meta.len())
                    .ok_or(io::ErrorKind::InvalidData)?;
            }
        }
    }
    item.fingerprint = hash.finalize();
    Ok(())
}

fn inspect((name, path): Location) -> Option<Item> {
    let mut item = Item {
        name,
        path,
        bytes: 0,
        files: 0,
        blocked: None,
        selected: false,
        fingerprint: blake3::hash(&[]),
    };
    match inventory(&mut item) {
        Ok(()) if item.files == 0 => return None,
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => item.blocked = Some(e.to_string()),
    }
    Some(item)
}

fn list() -> Result<Vec<Item>, String> {
    let mut items: Vec<_> = locations()?.into_iter().filter_map(inspect).collect();
    items.sort_by_key(|i| (i.blocked.is_some(), std::cmp::Reverse(i.bytes)));
    Ok(items)
}

fn unchanged(item: &Item) -> bool {
    inspect((item.name, item.path.clone()))
        .is_some_and(|now| now.blocked.is_none() && now.fingerprint == item.fingerprint)
}

fn validate(items: &[Item], allowed: &[Location]) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for item in items.iter().filter(|i| i.selected) {
        if item.blocked.is_some() || !allowed.iter().any(|(_, p)| p == &item.path) {
            return Err("Unsupported cache location.".into());
        }
        if !unchanged(item) {
            return Err(format!("{} changed or became unavailable.", item.name));
        }
        paths.push(item.path.clone());
    }
    if paths.is_empty() {
        return Err("No caches selected.".into());
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleanup_requires_selected_unchanged_allowed_folders() -> io::Result<()> {
        let dir =
            std::env::temp_dir().join(format!("disklens-cache-review-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let sub = dir.join("nested");
        fs::create_dir(&sub)?;
        fs::write(sub.join("a"), b"abc")?;
        fs::write(dir.join("b"), b"data")?;
        let allowed = [("test", dir.clone())];
        let mut items = [inspect(allowed[0].clone()).unwrap()];
        assert_eq!((items[0].files, items[0].bytes), (2, 7));
        assert!(validate(&items, &allowed).is_err());
        items[0].selected = true;
        assert!(validate(&items, &[]).is_err());
        for _ in 0..4 {
            assert_eq!(
                validate(&items, &allowed).unwrap(),
                std::slice::from_ref(&dir)
            );
        }
        fs::rename(sub.join("a"), sub.join("c"))?;
        assert!(validate(&items, &allowed).is_err());
        assert!(local_path(Path::new(r"C:\Windows\System32")).is_err());
        assert!(local_path(Path::new(r"\\host\share\abc")).is_err());
        assert!(local_path(Path::new(r"C:\")).is_err());
        assert!(local_path(&dir.join(r"..\nested")).is_err());
        fs::remove_dir_all(dir)
    }
}

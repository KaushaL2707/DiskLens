use crate::{
    cleanup,
    duplicates::{FileId, open_shared},
    recycle, view,
};
use eframe::egui::*;
use std::{
    fs::File,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
    time::Duration,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    id: FileId,
    modified: u64,
}

pub struct Review {
    path: PathBuf,
    bytes: u64,
    stamp: Stamp,
    task: Option<JoinHandle<Result<(), String>>>,
}

fn inspect(path: &Path, bytes: u64) -> Result<(File, Stamp), String> {
    let meta = cleanup::local_path(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.permissions().readonly() || path.to_str().is_none() {
        return Err("Choose a regular, writable file on a local drive.".into());
    }
    let (file, id) = open_shared(path, bytes, FILE_SHARE_READ | FILE_SHARE_DELETE)
        .map_err(|_| "This file changed, is linked or is in use. Rescan and try again.")?;
    let modified = file
        .metadata()
        .map_err(|e| e.to_string())?
        .last_write_time();
    Ok((file, Stamp { id, modified }))
}

fn move_checked(
    path: PathBuf,
    bytes: u64,
    stamp: Stamp,
    send: impl FnOnce(&[PathBuf], recycle::Check) -> Result<(), String>,
) -> Result<(), String> {
    let (_guard, now) = inspect(&path, bytes)?;
    if now != stamp {
        return Err("The file changed during review. Rescan and try again.".into());
    }
    let target = path.clone();
    send(
        &[path],
        Box::new(move |p| {
            p == target && inspect(p, bytes).is_ok_and(|(_, current)| current == stamp)
        }),
    )
}

impl Review {
    pub fn new(path: PathBuf, bytes: u64) -> Result<Self, String> {
        let (_, stamp) = inspect(&path, bytes)?;
        Ok(Self {
            path,
            bytes,
            stamp,
            task: None,
        })
    }

    pub fn show(&mut self, ctx: &Context) -> Option<Result<bool, String>> {
        if self.task.as_ref().is_some_and(|t| t.is_finished()) {
            return Some(
                self.task
                    .take()
                    .unwrap()
                    .join()
                    .unwrap_or_else(|_| {
                        Err("Cleanup stopped. Check the Recycle Bin and rescan.".into())
                    })
                    .map(|()| true),
            );
        }
        let modal=Modal::new(Id::new("review_file")).show(ctx, |ui| {
            ui.set_width(470.);
            ui.add_space(8.);
            ui.label(view::heading("Move this file to the Recycle Bin?",21.));
            ui.add_space(6.);
            ui.label(view::heading(view::size(self.bytes),17.).color(view::ACCENT));
            ScrollArea::vertical().max_height(125.).show(ui,|ui| {
                ui.add(Label::new(self.path.display().to_string()).wrap());
            });
            ui.add_space(8.);
            ui.label(view::muted("Check the path before continuing. Cancel any Windows prompt for permanent deletion."));
            ui.add_space(10.);
            if self.task.is_some(){
                ui.horizontal(|ui|{ui.spinner(); ui.label("Waiting for Windows…");});
                ctx.request_repaint_after(Duration::from_millis(100));
                return false;
            }
            ui.horizontal(|ui|{
                let cancel=view::button(ui,"Cancel",false).clicked();
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    if view::button(ui,"Move to Recycle Bin",true).clicked() {
                        let (path,bytes,stamp)=(self.path.clone(),self.bytes,self.stamp);
                        self.task=Some(thread::spawn(move||move_checked(path,bytes,stamp,recycle::send)));
                        ctx.request_repaint();
                    }
                });
                cancel
            }).inner
        });
        (self.task.is_none() && (modal.inner || modal.should_close())).then_some(Ok(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    #[ignore = "Windows Recycle Bin integration with newly created fixtures"]
    fn recycle_test_file_and_folder() {
        let dir = std::env::temp_dir().join(format!("disklens-review-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("disklens-disposable.txt");
        fs::write(&file, b"disklens").unwrap();
        let review = Review::new(file.clone(), 8).unwrap();
        move_checked(file.clone(), 8, review.stamp, recycle::send).unwrap();
        assert!(!file.try_exists().unwrap());
        fs::write(dir.join("disposable-cache"), b"test data").unwrap();
        let expected = dir.clone();
        recycle::send(std::slice::from_ref(&dir), Box::new(move |p| p == expected)).unwrap();
        assert!(!dir.try_exists().unwrap());
    }
    #[test]
    fn only_the_reviewed_file_can_be_sent() {
        let dir = std::env::temp_dir().join(format!("disklens-file-review-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("a.txt");
        fs::write(&path, b"one").unwrap();
        assert!(Review::new(dir.clone(), 0).is_err());
        assert!(Review::new(path.clone(), 5).is_err());
        let review = Review::new(path.clone(), 3).unwrap();
        move_checked(path.clone(), 3, review.stamp, |paths, check| {
            assert_eq!(paths, std::slice::from_ref(&path));
            assert!(check(&path));
            assert!(!check(&dir));
            fs::rename(&path, dir.join("old")).unwrap();
            fs::write(&path, b"two").unwrap();
            assert!(!check(&path));
            Ok(())
        })
        .unwrap();
        assert!(
            move_checked(path, 3, review.stamp, |_, _| panic!("replacement was sent")).is_err()
        );
        fs::remove_dir_all(dir).unwrap();
    }
}

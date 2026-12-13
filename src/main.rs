#![windows_subsystem = "windows"]

mod cache;
mod changes_view;
mod cleanup;
mod cleanup_view;
mod drives;
mod duplicate_view;
mod file_review;
mod history;
mod mft;
mod recycle;
mod scan;
mod treemap;
mod view;

use cache::duplicates;
use eframe::egui::*;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

struct Job {
    root: PathBuf,
    progress: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    handle: thread::JoinHandle<std::io::Result<Completed>>,
}

struct Completed {
    report: cache::Report,
    elapsed: Duration,
    history: std::io::Result<history::Pending>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Tab {
    Contents,
    Treemap,
    Largest,
    Changes,
    Duplicates,
}

struct Results {
    root: PathBuf,
    report: cache::Report,
    elapsed: Duration,
    tab: Tab,
    changes: Result<history::Comparison, String>,
    duplicates: duplicates::State,
    selection: duplicates::Selection,
}

#[derive(Default)]
struct DiskLens {
    drives: Vec<drives::Drive>,
    job: Option<Job>,
    results: Option<Results>,
    caches: Option<cleanup::State>,
    file: Option<file_review::Review>,
    notice: Option<String>,
    error: Option<String>,
}

enum Action {
    Home,
    Scan(PathBuf),
    Browse(usize),
    Up,
    Contents,
    Reveal(PathBuf),
    ReviewFile(PathBuf, u64),
    FindDuplicates,
    StopDuplicates,
    DevCaches,
    CloseCaches,
    RecycleCaches,
    RecycleDuplicates,
    Cancel,
}

impl DiskLens {
    fn release_snapshot(&mut self) {
        if let Some(old) = self.results.take() {
            // Freeing millions of names can stall the UI thread.
            thread::spawn(move || drop(old));
        }
    }

    fn act(&mut self, action: Action) {
        self.error = None;
        self.notice = None;
        if let Some(job) = self.job.take() {
            job.cancel.store(true, Ordering::Relaxed);
        }
        if matches!(
            action,
            Action::Browse(_) | Action::Up | Action::Home | Action::Scan(_)
        ) && let Some(results) = &mut self.results
        {
            results.duplicates.stop();
            results.duplicates = duplicates::State::Idle;
            results.selection = Default::default();
        }
        match action {
            Action::ReviewFile(path, bytes) => match file_review::Review::new(path, bytes) {
                Ok(review) => self.file = Some(review),
                Err(message) => self.error = Some(message),
            },
            Action::DevCaches => {
                if let Some(results) = &mut self.results {
                    results.duplicates.stop();
                }
                self.caches = Some(cleanup::State::scan());
            }
            Action::CloseCaches => {
                self.caches = None;
                self.drives = drives::list();
            }
            Action::RecycleCaches => {
                if self.caches.as_mut().unwrap().clean()
                    && let Some(results) = &mut self.results
                {
                    results.duplicates = duplicates::State::Idle;
                    results.selection = Default::default();
                }
            }
            Action::RecycleDuplicates => {
                let results = self.results.as_mut().unwrap();
                results
                    .duplicates
                    .clean(std::mem::take(&mut results.selection));
            }
            Action::FindDuplicates => {
                let results = self.results.as_mut().unwrap();
                results.selection = Default::default();
                results.duplicates = duplicates::State::start(&results.report);
            }
            Action::StopDuplicates => self.results.as_ref().unwrap().duplicates.stop(),
            Action::Browse(index) => self.results.as_mut().unwrap().report.browse(index),
            Action::Up => self.results.as_mut().unwrap().report.up(),
            Action::Contents => self.results.as_mut().unwrap().tab = Tab::Contents,
            Action::Home => {
                self.release_snapshot();
                self.drives = drives::list();
            }
            Action::Scan(root) => {
                let cancel = Arc::<AtomicBool>::default();
                let progress = Arc::<AtomicU64>::default();
                let (dir, stop, count) = (root.clone(), cancel.clone(), progress.clone());
                self.job = Some(Job {
                    root,
                    cancel,
                    progress,
                    handle: thread::spawn(move || {
                        let start = Instant::now();
                        let report = mft::scan_or_fallback(&dir, &stop, &count)?;
                        let history = history::prepare(&report, &stop);
                        Ok(Completed {
                            report,
                            history,
                            elapsed: start.elapsed(),
                        })
                    }),
                });
            }
            Action::Reveal(path) => {
                let Some(windows) = std::env::var_os("WINDIR")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                else {
                    self.error = Some("Could not locate Windows Explorer.".into());
                    return;
                };
                if let Err(e) = path.try_exists().and_then(|exists| {
                    if !exists {
                        return Err(std::io::ErrorKind::NotFound.into());
                    }
                    std::process::Command::new(windows.join("explorer.exe"))
                        .arg("/select,")
                        .arg(path)
                        .spawn()
                }) {
                    self.error = Some(format!("Could not show this item in Explorer. {e}"));
                }
            }
            Action::Cancel => {}
        }
    }

    fn poll(&mut self, ctx: &Context) {
        let Some(job) = &self.job else { return };
        if !job.handle.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(80));
            return;
        }
        let job = self.job.take().unwrap();
        match job.handle.join() {
            Ok(Ok(Completed {
                mut report,
                elapsed,
                history,
            })) => {
                let mut tab = Tab::Treemap;
                if let Some(previous) = &self.results
                    && previous.root == job.root
                {
                    tab = previous.tab;
                    if let Ok(relative) = previous.report.path.strip_prefix(&job.root) {
                        for name in relative {
                            let Some(i) = report
                                .entries
                                .iter()
                                .position(|e| e.is_dir && e.path.file_name() == Some(name))
                            else {
                                break;
                            };
                            report.browse(i);
                        }
                    }
                }
                self.release_snapshot();
                self.results = Some(Results {
                    root: job.root,
                    report,
                    elapsed,
                    tab,
                    duplicates: duplicates::State::Idle,
                    selection: Default::default(),
                    changes: history
                        .map(history::Pending::commit)
                        .map_err(|e| format!("Could not compare or save the local snapshot. {e}")),
                })
            }
            Ok(Err(e)) => self.error = Some(format!("Could not scan {}. {e}", job.root.display())),
            Err(_) => self.error = Some("The scan stopped unexpectedly.".into()),
        }
    }
}

impl eframe::App for DiskLens {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        if let Some(state) = &mut self.caches
            && state.poll()
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if let Some(results) = &mut self.results {
            if let Some(outcome) = results.duplicates.finish_cleanup() {
                match outcome {
                    Ok(()) => self.notice = Some(
                        "Selected copies moved to the Recycle Bin. Rescan to update this snapshot."
                            .into(),
                    ),
                    Err(e) => self.error = Some(e),
                }
            }
            if results.duplicates.poll() {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        let cleaning = self
            .results
            .as_ref()
            .is_some_and(|r| matches!(r.duplicates, duplicates::State::Cleaning(_)));
        let mut action = None;
        TopBottomPanel::top("header")
            .frame(
                Frame::new()
                    .inner_margin(Margin::symmetric(30, 15))
                    .fill(view::BASE),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    view::brand(ui);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.caches.is_some() || cleaning {
                            ui.label(view::muted("\u{e72e}  Safe cleanup"));
                            return;
                        }
                        if view::button(ui, "\u{e8d5}   Choose folder", true).clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .set_title("Choose a folder to scan")
                                .pick_folder()
                        {
                            action = Some(Action::Scan(path));
                        }
                        ui.add_space(12.0);
                        if self.job.is_none() && view::button(ui, "Dev caches", false).clicked() {
                            action = Some(Action::DevCaches);
                        }
                    });
                });
            });
        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(view::BASE)
                    .inner_margin(Margin::symmetric(30, 0)),
            )
            .show(ctx, |ui| {
                ui.separator();
                ui.add_space(18.0);
                if let Some(message) = self.error.as_ref().or(self.notice.as_ref()).cloned() {
                    ui.horizontal(|ui| {
                        let color = if self.error.is_some() {
                            Color32::LIGHT_RED
                        } else {
                            view::ACCENT
                        };
                        if ui.button("Dismiss").clicked() {
                            self.error = None;
                            self.notice = None;
                        }
                        ui.colored_label(color, message);
                    });
                    ui.add_space(8.0);
                }
                let next = if let Some(state) = &mut self.caches {
                    cleanup_view::show(ui, state)
                } else if let Some(job) = &self.job {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.25);
                        ui.add(Spinner::new().size(40.0).color(view::ACCENT));
                        ui.add_space(16.0);
                        ui.label(view::heading("Scanning", 26.0));
                        ui.add(Label::new(job.root.display().to_string()).truncate());
                        let files = job.progress.load(Ordering::Relaxed);
                        ui.label(view::muted(if files == 0 {
                            "Reading filesystem metadata…".into()
                        } else {
                            format!("{files} files found")
                        }));
                        ui.add_space(16.0);
                        view::button(ui, "Cancel", false)
                            .clicked()
                            .then_some(Action::Cancel)
                    })
                    .inner
                } else if let Some(results) = &mut self.results {
                    ui.add_enabled_ui(!cleaning, |ui| view::results(ui, results))
                        .inner
                } else {
                    view::home(ui, &self.drives)
                };
                action = action.take().or(next);
            });
        if let Some(file) = &mut self.file {
            if let Some(outcome) = file.show(ctx) {
                self.file = None;
                match outcome {
                    Ok(false) => (),
                    Ok(true) => {
                        if let Some(results) = &mut self.results {
                            results.duplicates.stop();
                            results.duplicates = duplicates::State::Idle;
                            results.selection = Default::default();
                        }
                        self.notice = Some(
                            "File moved to the Recycle Bin. Rescan to update this snapshot.".into(),
                        );
                    }
                    Err(message) => self.error = Some(message),
                }
            }
        } else if let Some(action) = action {
            self.act(action);
            ctx.request_repaint();
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(concat!("DiskLens ", env!("CARGO_PKG_VERSION")))
            .with_inner_size([960., 610.])
            .with_min_inner_size([780., 510.])
            .with_icon(view::icon()),
        ..Default::default()
    };
    eframe::run_native(
        "DiskLens",
        options,
        Box::new(|cc| {
            view::setup(&cc.egui_ctx);
            Ok(Box::new(DiskLens {
                drives: drives::list(),
                ..Default::default()
            }))
        }),
    )
}

use crate::{
    Action, Results,
    duplicates::State,
    view::{ACCENT, button, heading, muted, size},
};
use eframe::egui::*;

pub fn show(ui: &mut Ui, data: &mut Results) -> Option<Action> {
    let height = (ui.available_height() - 42.).max(50.);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), height),
        Layout::top_down(Align::Min),
        |ui| {
            let State::Done(summary) = &data.duplicates else {
                return ui
                    .vertical_centered(|ui| {
                        ui.add_space((height * 0.5 - 58.).max(0.));
                        if matches!(data.duplicates, State::Cleaning(_)) {
                            ui.add(Spinner::new().size(24.).color(ACCENT));
                            ui.label(heading("Rechecking copies and moving them to the Recycle Bin…", 18.));
                            return None;
                        }
                        if let State::Running(job) = &data.duplicates {
                            let (checked, total, read) = job.progress();
                            ui.add(Spinner::new().size(24.).color(ACCENT));
                            if job.stopping() {
                                ui.label(muted("Stopping duplicate check…"));
                                return None;
                            }
                            ui.label(heading(
                                if total == 0 {
                                    "Grouping files by size…".into()
                                } else {
                                    format!("Checking duplicates  ·  {checked} of {total} candidates visited  ·  {} read",size(read))
                                },
                                18.,
                            ));
                            return button(ui, "Cancel", false)
                                .clicked()
                                .then_some(Action::StopDuplicates);
                        }
                        if matches!(data.duplicates, State::Failed) {
                            ui.colored_label(
                                Color32::LIGHT_RED,
                                "The duplicate check stopped unexpectedly.",
                            );
                        } else {
                            ui.label(heading("Find identical files", 20.));
                        }
                        ui.label(muted(
                            "Compare files in this folder and its subfolders byte for byte.",
                        ));
                        ui.label(muted(
                            "This check saves no hashes and leaves your files untouched.",
                        ));
                        button(ui, "Find duplicates", true)
                            .clicked()
                            .then_some(Action::FindDuplicates)
                    })
                    .inner;
            };

            let mut action = None;
            let groups = &summary.groups;
            let selection = &mut data.selection;
            let id = ui.make_persistent_id(("duplicate_groups", &data.report.path));
            if selection.reviewing {
                let group = &groups[selection.group];
                let selected = &selection.selected;
                let Some(keep) = (0..group.paths.len()).find(|i| !selected.contains(i)) else {
                    *selection = Default::default();
                    return None;
                };
                ui.label(muted("Copies are rechecked. Cancel any permanent deletion prompt. Empty the Recycle Bin to free space."));
                ScrollArea::vertical()
                    .id_salt((id, "review", selection.group))
                    .max_height((ui.available_height() - 50.).max(48.))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.label(heading("Keep this copy", 16.).color(ACCENT));
                        ui.label(summary.path(&group.paths[keep]).display().to_string());
                        ui.separator();
                        ui.label(heading(format!("Move to Recycle Bin  ·  {} selected  ·  {}", selected.len(), size(group.bytes * selected.len() as u64)), 16.));
                        for &index in selected {
                            ui.label(summary.path(&group.paths[index]).display().to_string());
                        }
                    });
                ui.horizontal(|ui| {
                    if button(ui, "Cancel", false).clicked() {
                        selection.reviewing = false;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, "Move to Recycle Bin", true).clicked() {
                            action = Some(Action::RecycleDuplicates);
                        }
                    });
                });
                return action;
            }
            ui.horizontal(|ui| {
                if !selection.selected.is_empty()
                    && button(ui, &format!("Review {} selected", selection.selected.len()), true).clicked() {
                    selection.reviewing = true;
                }
                if groups.is_empty() {
                    ui.label(heading("No duplicates verified", 19.));
                } else {
                    ui.label(muted("Potential savings"));
                    ui.label(heading(size(summary.savings), 21.).color(ACCENT));
                }
                ui.label(muted(format!("{} skipped", summary.skipped)))
                    .on_hover_text(
                        "Includes hard links and files that changed or could not be read.",
                    );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "Check again", false)
                        .on_hover_text("Recheck this snapshot. Use Rescan to include new or resized files.")
                        .clicked() {
                        action = Some(Action::FindDuplicates);
                    }
                });
            });
            if groups.is_empty() {
                return action;
            }

            ui.columns(2, |cols| {
                cols[0].label(muted(format!(
                    "Verified groups ({})  ·  Select to view copies",
                    groups.len()
                )));
                ScrollArea::vertical()
                    .id_salt(id)
                    .auto_shrink([false, false])
                    .show_rows(&mut cols[0], 36., groups.len(), |ui, range| {
                        for i in range {
                            let group = &groups[i];
                            let count = group.paths.len();
                            let extra = size(group.bytes.saturating_mul(count as u64 - 1));
                            let first = summary.path(&group.paths[0]);
                            let name = first.file_name().unwrap_or_default().to_string_lossy();
                            let row =
                                Button::new(format!("{count} files  ·  {extra} extra  ·  {name}"))
                                    .selected(i == selection.group)
                                    .truncate();
                            if ui
                                .add_sized([ui.available_width(), 36.], row)
                                .on_hover_text(name)
                                .clicked()
                                && selection.group != i
                            {
                                selection.group = i;
                                selection.selected.clear();
                            }
                        }
                    });
                let group = &groups[selection.group];
                cols[1].label(muted(format!(
                    "{} each  ·  Select copies to recycle",
                    size(group.bytes)
                )));
                ScrollArea::vertical()
                    .id_salt((id, selection.group))
                    .auto_shrink([false, false])
                    .show_rows(&mut cols[1], 36., group.paths.len(), |ui, range| {
                        for index in range {
                            let path = summary.path(&group.paths[index]);
                            let relative = path.strip_prefix(&data.report.path).unwrap_or(&path);
                            ui.horizontal(|ui| {
                                ui.set_height(36.);
                                let mut checked = selection.selected.contains(&index);
                                let enabled = checked || selection.selected.len() + 1 < group.paths.len();
                                if ui.add_enabled(enabled, Checkbox::without_text(&mut checked))
                                    .on_hover_text(format!("Select {}", relative.display()))
                                    .on_disabled_hover_text("Keep at least one copy.")
                                    .changed() {
                                    if checked {
                                        selection.selected.insert(index);
                                    } else {
                                        selection.selected.remove(&index);
                                    }
                                }
                                let row = Label::new(format!("\u{e8a7}   {}", relative.display()))
                                    .halign(Align::LEFT)
                                    .truncate()
                                    .sense(Sense::click());
                                if ui
                                    .add_sized([ui.available_width(), 36.], row)
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text(format!("Show in Explorer\n{}", path.display()))
                                    .clicked()
                                {
                                    action = Some(Action::Reveal(path.clone()));
                                }
                            });
                        }
                    });
            });
            action
        },
    )
    .inner
}

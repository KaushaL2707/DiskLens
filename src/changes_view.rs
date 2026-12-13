use crate::{
    Action, Results,
    view::{ACCENT, button, heading, muted, size},
};
use eframe::egui::*;
use std::time::SystemTime;

const WARM: Color32 = Color32::from_rgb(255, 167, 132);
const COOL: Color32 = Color32::from_rgb(80, 218, 192);

fn age(time: SystemTime) -> String {
    match time.elapsed().map(|d| d.as_secs()) {
        Err(_) => "clock changed".into(),
        Ok(0..60) => "just now".into(),
        Ok(s @ 60..3600) => format!("{} min ago", s / 60),
        Ok(s @ 3600..86400) => format!("{} h ago", s / 3600),
        Ok(s) => format!("{} d ago", s / 86400),
    }
}

fn delta(bytes: i128, font: f32) -> RichText {
    let (sign, color) = match bytes.cmp(&0) {
        std::cmp::Ordering::Greater => ("+", WARM),
        std::cmp::Ordering::Less => ("−", COOL),
        std::cmp::Ordering::Equal => ("", ACCENT),
    };
    heading(format!("{sign}{}", size(bytes.unsigned_abs() as u64)), font).color(color)
}

fn columns(ui: &mut Ui, before: RichText, after: RichText, change: RichText) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        for text in [change, after, before] {
            ui.add_sized([112., 24.], Label::new(text).truncate());
        }
    });
}

pub fn show(ui: &mut Ui, data: &Results) -> Option<Action> {
    let height = (ui.available_height() - 42.).max(50.);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), height),
        Layout::top_down(Align::Min),
        |ui| {
            let report = &data.report;
            let comparison = match &data.changes {
                Ok(c) => c,
                Err(message) => {
                    ui.colored_label(WARM, "Comparison unavailable");
                    ui.label(muted(message));
                    return None;
                }
            };
            if !comparison.saved {
                ui.colored_label(
                    WARM,
                    "Snapshot not saved. The next scan will use the last saved snapshot.",
                );
            } else if comparison.cleanup_failed {
                ui.colored_label(WARM, "Some old snapshots could not be removed. DiskLens will retry after the next scan.");
            }
            let Some(previous) = comparison.previous else {
                return ui
                    .vertical_centered(|ui| {
                        ui.add_space((ui.available_height() * 0.5 - 58.).max(0.));
                        ui.label(heading(
                            if comparison.reset && comparison.saved {
                                "Previous snapshot damaged. New baseline saved."
                            } else if comparison.saved {
                                "First snapshot saved"
                            } else {
                                "No previous snapshot"
                            },
                            20.,
                        ));
                        ui.label(muted(
                            "Scan the same location again to see which folders grew or shrank.",
                        ));
                        ui.add_space(5.);
                        button(ui, "\u{e72c}  Rescan", true)
                            .clicked()
                            .then(|| Action::Scan(data.root.clone()))
                    })
                    .inner;
            };
            let rows = comparison.rows(report);
            let new = comparison.is_new(report);
            let net = if new {
                report.bytes as i128
            } else {
                rows.iter()
                    .map(|r| i128::from(r.after.unwrap_or(0)) - i128::from(r.before.unwrap_or(0)))
                    .sum()
            };
            ui.horizontal(|ui| {
                ui.label(muted("Net change"));
                ui.label(delta(net, 21.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(muted(format!("Previous scan  ·  {}", age(previous))));
                });
            });
            if comparison.coverage_changed {
                ui.colored_label(
                    WARM,
                    "Scan coverage changed. Some differences may reflect skipped items.",
                );
            }
            if rows.is_empty() {
                ui.add_space(12.);
                ui.label(muted(if new {
                    "New folder since the last scan."
                } else {
                    "No folder size changes since the last scan."
                }));
                return None;
            }
            ui.horizontal(|ui| {
                ui.label(muted("Location"));
                columns(ui, muted("Before"), muted("Now"), muted("Change"));
            });
            ui.separator();
            let mut action = None;
            ScrollArea::vertical()
                .id_salt(("changes", &report.path))
                .auto_shrink([false, false])
                .show_rows(ui, 34., rows.len(), |ui, range| {
                    for row in &rows[range] {
                        let before = row.before.map(size).unwrap_or_else(|| "New".into());
                        let after = row.after.map(size).unwrap_or_else(|| "Missing".into());
                        let difference = i128::from(row.after.unwrap_or(0))
                            - i128::from(row.before.unwrap_or(0));
                        let change = if row.before == row.after && row.index.is_some() {
                            heading("Inside", 15.).color(ACCENT)
                        } else {
                            delta(difference, 15.)
                        };
                        ui.horizontal(|ui| {
                            ui.set_height(34.);
                            let name = row.name.to_string_lossy();
                            let width = (ui.available_width() - 380.).max(48.);
                            ui.allocate_ui(vec2(width, 34.), |ui| {
                                if let Some(i) = row.index {
                                    let link = Label::new(
                                        heading(format!("\u{e8d5}  {name}"), 15.).color(ACCENT),
                                    )
                                    .truncate()
                                    .sense(Sense::click());
                                    if ui
                                        .add(link)
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text(name)
                                        .clicked()
                                    {
                                        action = Some(Action::Browse(i));
                                    }
                                } else {
                                    ui.add(Label::new(name.as_ref()).truncate())
                                        .on_hover_text(name);
                                }
                            });
                            columns(ui, muted(before), RichText::new(after), change);
                        });
                    }
                });
            action
        },
    )
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_sizes_do_not_wrap() {
        assert_eq!(delta(-1024, 15.).text(), "−1.0 KiB");
        assert_eq!(delta(i128::from(u64::MAX), 15.).text(), "+16.0 EiB");
        assert_eq!(delta(0, 15.).text(), "0 B");
    }
}

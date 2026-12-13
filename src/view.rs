use super::{Action, Results, Tab, drives::Drive, treemap};
use eframe::egui::*;
use std::{f32::consts::TAU, path::PathBuf};

pub const BASE: Color32 = Color32::from_rgb(15, 18, 26);
pub const ACCENT: Color32 = Color32::from_rgb(166, 153, 255);
const MINT: Color32 = Color32::from_rgb(80, 218, 192);
const TEXT: Color32 = Color32::from_rgb(242, 244, 253);
const SOFT: Color32 = Color32::from_rgb(162, 172, 195);
const PANEL: Color32 = Color32::from_rgb(25, 30, 43);
const LINE: Color32 = Color32::from_rgb(48, 55, 74);

pub fn setup(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let dir = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_default()).join("Fonts");
    for (file, family) in [
        ("segoeui.ttf", FontFamily::Proportional),
        ("seguisb.ttf", FontFamily::Name("bold".into())),
        ("segmdl2.ttf", FontFamily::Proportional),
    ] {
        if let Ok(data) = std::fs::read(dir.join(file)) {
            fonts
                .font_data
                .insert(file.into(), FontData::from_owned(data).into());
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, file.into());
        }
    }
    let regular = fonts.families[&FontFamily::Proportional].clone();
    fonts
        .families
        .entry(FontFamily::Name("bold".into()))
        .or_default()
        .extend(regular);
    ctx.set_fonts(fonts);
    ctx.set_visuals(Visuals::dark());
    ctx.style_mut(|s| {
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(15.0));
        s.text_styles
            .insert(TextStyle::Button, FontId::proportional(15.0));
        s.spacing.item_spacing = vec2(10., 6.);
        s.spacing.button_padding = vec2(14., 7.);
        s.visuals.override_text_color = Some(TEXT);
        s.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1., LINE);
        s.visuals.widgets.inactive.weak_bg_fill = LINE;
        s.visuals.widgets.inactive.bg_fill = LINE;
        s.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(57, 65, 88);
        s.visuals.widgets.hovered.bg_fill = Color32::from_rgb(63, 71, 93);
        s.visuals.widgets.hovered.bg_stroke = Stroke::new(1., ACCENT);
        s.visuals.widgets.hovered.expansion = 0.;
        s.visuals.widgets.active.expansion = 0.;
        s.visuals.selection.bg_fill = Color32::from_rgb(65, 58, 109);
        s.visuals.hyperlink_color = ACCENT;
    });
}

pub fn icon() -> IconData {
    let mut rgba = Vec::new();
    for y in -32..32i32 {
        for x in -32..32i32 {
            let d = x * x + y * y;
            let color = if (350..915).contains(&d) {
                if x >= 0 && y < 0 { MINT } else { ACCENT }
            } else if d < 80 {
                TEXT
            } else {
                Color32::TRANSPARENT
            };
            rgba.extend(color.to_array());
        }
    }
    IconData {
        rgba,
        width: 64,
        height: 64,
    }
}

pub fn heading(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text)
        .family(FontFamily::Name("bold".into()))
        .size(size)
        .color(TEXT)
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).size(14.).color(SOFT)
}

pub fn button(ui: &mut Ui, text: &str, primary: bool) -> Response {
    let mut b = Button::new(heading(text, 15.).color(if primary { BASE } else { TEXT }))
        .corner_radius(8)
        .min_size(vec2(0., 38.));
    if primary {
        b = b.fill(ACCENT);
    }
    ui.add(b).on_hover_cursor(CursorIcon::PointingHand)
}

fn arc(p: &Painter, center: Pos2, radius: f32, fraction: f32, stroke: Stroke) {
    let points = (0..=100)
        .map(|i| center + Vec2::angled(TAU * (fraction * i as f32 / 100.0 - 0.25)) * radius)
        .collect();
    p.add(Shape::line(points, stroke));
}

pub fn brand(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(32.), Sense::hover());
    let p = ui.painter();
    arc(p, rect.center(), 12., 1., Stroke::new(6., ACCENT));
    arc(p, rect.center(), 12., 0.25, Stroke::new(6., MINT));
    p.circle_filled(rect.center(), 4., TEXT);
    ui.label(heading("DiskLens", 23.));
}

pub fn size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    for unit in ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        value /= 1024.;
        if value < 1024. {
            return format!("{value:.1} {unit}");
        }
    }
    unreachable!()
}

pub fn home(ui: &mut Ui, drives: &[Drive]) -> Option<Action> {
    let mut action = None;
    let compact = ui.available_height() < 430.;
    ui.horizontal(|ui| {
        ui.label(heading("Storage overview", 28.));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if button(ui, "\u{e72c}  Refresh", false).clicked() {
                action = Some(Action::Home);
            }
        });
    });
    ui.label(muted(
        "Choose a drive or folder to scan. Run as administrator for faster NTFS drive scans.",
    ));
    ui.add_space(if compact { 8. } else { 16. });
    if drives.is_empty() {
        ui.label("No local drives found. Use Choose folder to select a location.");
    }
    ScrollArea::vertical().show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 18.;
        for pair in drives.chunks(2) {
            ui.columns(2, |columns| {
                for (i, drive) in pair.iter().enumerate() {
                    let color = [ACCENT, MINT][i];
                    let used = drive.total.saturating_sub(drive.free);
                    let fraction = used as f32 / drive.total as f32;
                    Frame::new()
                        .fill(PANEL)
                        .stroke(Stroke::new(1., LINE))
                        .corner_radius(16)
                        .inner_margin(if compact { 16 } else { 22 })
                        .show(&mut columns[i], |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("\u{eda2}").size(24.).color(color));
                                ui.label(heading(
                                    format!(
                                        "Local disk ({})",
                                        drive.root.display().to_string().trim_end_matches('\\')
                                    ),
                                    19.,
                                ));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(muted(format!("{} total", size(drive.total))));
                                });
                            });
                            ui.add_space(if compact { 6. } else { 14. });
                            ui.vertical_centered(|ui| {
                                let radius = if compact { 56. } else { 71. };
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::splat(radius * 2. + 20.),
                                    Sense::hover(),
                                );
                                let p = ui.painter();
                                let c = rect.center();
                                arc(p, c, radius, 1., Stroke::new(13., LINE));
                                arc(p, c, radius, fraction, Stroke::new(13., color));
                                p.text(
                                    c - vec2(0., 10.),
                                    Align2::CENTER_CENTER,
                                    format!("{:.0}%", fraction * 100.),
                                    FontId::new(32., FontFamily::Name("bold".into())),
                                    TEXT,
                                );
                                p.text(
                                    c + vec2(0., 19.),
                                    Align2::CENTER_CENTER,
                                    "used",
                                    FontId::proportional(15.),
                                    SOFT,
                                );
                            });
                            ui.add_space(if compact { 4. } else { 12. });
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("{} used", size(used))).color(color),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(format!("{} free", size(drive.free)));
                                });
                            });
                            ui.add_space(10.);
                            ui.visuals_mut().widgets.inactive.weak_bg_fill =
                                color.gamma_multiply(0.13);
                            ui.visuals_mut().widgets.hovered.weak_bg_fill =
                                color.gamma_multiply(0.24);
                            ui.visuals_mut().widgets.hovered.bg_stroke = Stroke::new(1., color);
                            let scan =
                                Button::new(heading("Scan drive  \u{e72a}", 16.).color(color))
                                    .corner_radius(8);
                            if ui
                                .add_sized([ui.available_width(), 42.], scan)
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                action = Some(Action::Scan(drive.root.clone()));
                            }
                        });
                }
            });
            ui.add_space(12.);
        }
    });
    action
}

pub fn results(ui: &mut Ui, data: &mut Results) -> Option<Action> {
    let mut action = None;
    let report = &data.report;
    let compact = ui.available_height() < 430.;
    ui.horizontal(|ui| {
        if button(ui, "\u{e80f}  Drives", false).clicked() {
            action = Some(Action::Home);
        }
        if let Some(parent) = report.path.parent()
            && button(ui, "\u{e74a}  Up", false)
                .on_hover_text(if report.can_go_up() {
                    "Show parent folder"
                } else {
                    "Scan the parent folder outside this snapshot"
                })
                .clicked()
        {
            action = Some(if report.can_go_up() {
                Action::Up
            } else {
                Action::Scan(parent.into())
            });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if button(ui, "\u{e72c}  Rescan", false)
                .on_hover_text(format!("Refresh the snapshot of {}", data.root.display()))
                .clicked()
            {
                action = Some(Action::Scan(data.root.clone()));
            }
            ui.add(Label::new(heading(report.path.display().to_string(), 17.)).truncate())
                .on_hover_text(report.path.display().to_string());
        });
    });
    ui.add_space(if compact { 4. } else { 10. });
    Frame::new()
        .fill(PANEL)
        .inner_margin(if compact { 10 } else { 16 })
        .corner_radius(12)
        .show(ui, |ui| {
            ui.columns(5, |cols| {
                for (col, (label, value)) in cols.iter_mut().zip([
                    ("Logical size", size(report.bytes)),
                    ("Files", report.files.to_string()),
                    ("Folders", report.folders.to_string()),
                    (
                        if report.mft { "Drive skips" } else { "Skipped" },
                        report.skipped.to_string(),
                    ),
                    (
                        if report.can_go_up() {
                            "Snapshot"
                        } else if report.mft {
                            "NTFS MFT"
                        } else {
                            "Parallel scan"
                        },
                        if report.can_go_up() {
                            "Cached".into()
                        } else if data.elapsed.as_millis() < 10 {
                            "< 0.01 s".into()
                        } else {
                            format!("{:.2} s", data.elapsed.as_secs_f32())
                        },
                    ),
                ]) {
                    col.label(muted(label));
                    col.label(heading(value, if compact { 18. } else { 20. }).color(
                        if matches!(label, "Skipped" | "Drive skips") && report.skipped > 0 {
                            Color32::from_rgb(255, 194, 111)
                        } else {
                            TEXT
                        },
                    ));
                }
            });
        });
    ui.add_space(if compact { 3. } else { 8. });
    ui.horizontal(|ui| {
        ui.selectable_value(&mut data.tab, Tab::Treemap, "Treemap");
        ui.selectable_value(&mut data.tab, Tab::Contents, "Folder contents");
        ui.selectable_value(&mut data.tab, Tab::Largest, "Largest files");
        ui.selectable_value(&mut data.tab, Tab::Changes, "Changes");
        ui.selectable_value(&mut data.tab, Tab::Duplicates, "Duplicates");
        if ui.available_width() < 210. {
            return;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(
                Label::new(muted(match data.tab {
                    Tab::Largest => "Top 100 across all subfolders",
                    Tab::Contents => "Select a folder to browse",
                    Tab::Treemap => "Select a folder to zoom in",
                    Tab::Changes => "Since the last scan",
                    Tab::Duplicates => "This folder and subfolders",
                }))
                .truncate(),
            );
        });
    });
    ui.add_space(4.);
    ui.separator();
    if data.tab == Tab::Duplicates {
        action = crate::duplicate_view::show(ui, data).or(action);
    } else if data.tab == Tab::Changes {
        action = crate::changes_view::show(ui, data).or(action);
    } else if data.tab == Tab::Treemap {
        action = treemap::show(ui, &report.entries, report.bytes).or(action);
    } else {
        let items = if data.tab == Tab::Largest {
            &report.largest
        } else {
            &report.entries
        };
        if items.is_empty() {
            ui.label(muted("No readable items in this view."));
        }
        let height = (ui.available_height() - 42.).max(50.);
        ScrollArea::vertical()
            .id_salt((&report.path, data.tab))
            .max_height(height)
            .auto_shrink([false, false])
            .show_rows(ui, 40., items.len(), |ui, range| {
                for i in range {
                    let item = &items[i];
                    let fraction = item.bytes as f32 / report.bytes.max(1) as f32;
                    let color = if item.is_dir { ACCENT } else { MINT };
                    let mut name = item.path.file_name().unwrap_or_default().to_string_lossy();
                    if data.tab == Tab::Largest
                        && let Some(parent) = item.path.parent()
                        && let Ok(relative) = parent.strip_prefix(&report.path)
                        && !relative.as_os_str().is_empty()
                    {
                        name = format!("{name}   ·   {}", relative.display()).into();
                    }
                    let glyph = if item.is_dir { "\u{e8d5}" } else { "\u{e8a5}" };
                    ui.horizontal(|ui| {
                        ui.set_height(40.);
                        let row_rect = ui.available_rect_before_wrap();
                        if ui.rect_contains_pointer(row_rect) {
                            ui.painter().rect_filled(row_rect, 7, PANEL);
                        }
                        ui.add_space(5.);
                        ui.label(RichText::new(glyph).color(color).size(18.));
                        let label = Label::new(name)
                            .halign(Align::LEFT)
                            .selectable(false)
                            .truncate()
                            .sense(Sense::click());
                        let row = ui
                            .allocate_ui_with_layout(
                                vec2(ui.available_width() * 0.46, 36.),
                                Layout::centered_and_justified(Direction::LeftToRight)
                                    .with_main_align(Align::LEFT),
                                |ui| ui.add(label),
                            )
                            .inner
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text(item.path.display().to_string());
                        if row.clicked() {
                            action = Some(if item.is_dir {
                                Action::Browse(i)
                            } else {
                                Action::Reveal(item.path.clone())
                            });
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().button_padding = vec2(6., 5.);
                            ui.spacing_mut().item_spacing.x = 6.;
                            if item.is_dir {
                                ui.allocate_space(vec2(34., 32.));
                            } else if ui
                                .add_sized(
                                    [34., 32.],
                                    Button::new(
                                        RichText::new("\u{e74d}")
                                            .color(Color32::from_rgb(255, 164, 167)),
                                    )
                                    .corner_radius(6),
                                )
                                .on_hover_text("Review file for removal")
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                action = Some(Action::ReviewFile(item.path.clone(), item.bytes));
                            }
                            if ui
                                .add_sized([34., 32.], Button::new("\u{e8a7}").corner_radius(6))
                                .on_hover_text("Show in File Explorer")
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                action = Some(Action::Reveal(item.path.clone()));
                            }
                            ui.add_sized([95., 32.], Label::new(heading(size(item.bytes), 15.)))
                                .on_hover_text(format!("{} bytes", item.bytes));
                            ui.add_sized(
                                [60., 32.],
                                Label::new(muted(format!("{:.1}%", fraction * 100.))),
                            );
                            let (bar, _) = ui.allocate_exact_size(
                                vec2(ui.available_width().max(1.), 9.),
                                Sense::hover(),
                            );
                            ui.painter().rect_filled(bar, 5, LINE);
                            if fraction > 0. {
                                ui.painter().rect_filled(
                                    Rect::from_min_size(bar.min, vec2(bar.width() * fraction, 9.)),
                                    5,
                                    color,
                                );
                            }
                        });
                    });
                }
            });
    }
    ui.separator();
    ui.label(muted(if data.tab == Tab::Duplicates {
        "Estimates use logical sizes. Hard links, empty files and unavailable files are excluded."
    } else if data.tab == Tab::Changes {
        "Logical sizes by folder. Files in each folder are grouped. Moves appear as missing and new."
    } else if data.report.mft {
        "Hard links count per path. Skips include reparse points and unresolved NTFS records."
    } else {
        "Hard links count per path. Skips include inaccessible entries and reparse points."
    }));
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn units() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1024), "1.0 KiB");
        assert_eq!(size(3 << 29), "1.5 GiB");
        assert_eq!(size(u64::MAX), "16.0 EiB");
    }
}

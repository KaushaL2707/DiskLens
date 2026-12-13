use crate::{
    Action,
    cleanup::State,
    view::{ACCENT, button, heading, muted, size},
};
use eframe::egui::*;

pub fn show(ui: &mut Ui, state: &mut State) -> Option<Action> {
    let mut action = None;
    let cleaning = matches!(state, State::Cleaning(_));
    let review = matches!(
        state,
        State::Ready {
            reviewing: true,
            ..
        }
    );
    ui.horizontal(|ui| {
        if !review {
            ui.add_enabled_ui(!cleaning, |ui| {
                if button(ui, "\u{e72b}  Back", false).clicked() {
                    action = Some(Action::CloseCaches);
                }
            });
        }
        ui.label(heading(
            if review {
                "Review cleanup"
            } else {
                "Dev caches"
            },
            26.,
        ));
        if !review && matches!(state, State::Ready { .. } | State::Failed(_)) {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "\u{e72c}  Refresh", false).clicked() {
                    action = Some(Action::DevCaches);
                }
            });
        }
    });
    let State::Ready {
        items,
        reviewing,
        message,
    } = state
    else {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            if let State::Failed(error) = state {
                ui.colored_label(Color32::LIGHT_RED, error.as_str());
            } else {
                ui.add(Spinner::new().size(32.).color(ACCENT));
                ui.label(heading(
                    if cleaning {
                        "Moving caches to the Recycle Bin…"
                    } else {
                        "Checking developer caches…"
                    },
                    19.,
                ));
            }
        });
        return action;
    };
    if review {
        ui.label("Close running builds and development tools. Future builds may download or rebuild these files.");
        ui.colored_label(
            Color32::from_rgb(255, 194, 111),
            "Cancel any permanent deletion prompt. Space is freed when you empty the Recycle Bin.",
        );
    } else {
        ui.label(muted("Select cache folders to review. Your tools may need to download or rebuild these files."));
        if let Some(text) = message {
            ui.add(Label::new(text.as_str()).truncate())
                .on_hover_text(text.as_str());
        }
    }
    ui.separator();
    if items.is_empty() {
        ui.label(muted("No supported caches found in your user folders."));
        return action;
    }
    let mut count = 0;
    let mut bytes = 0u64;
    ScrollArea::vertical()
        .id_salt(("dev_caches", review))
        .max_height((ui.available_height() - 70.).max(64.))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for item in items {
                let allowed = item.blocked.is_none();
                if review && (!item.selected || !allowed) {
                    continue;
                }
                ui.horizontal(|ui| {
                    let name = heading(item.name, 17.);
                    if review {
                        ui.label(name);
                    } else {
                        ui.add_enabled(allowed, Checkbox::new(&mut item.selected, name));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(allowed, Button::new("\u{e8a7}"))
                            .on_hover_text("Show in File Explorer")
                            .clicked()
                        {
                            action = Some(Action::Reveal(item.path.clone()));
                        }
                        if let Some(reason) = &item.blocked {
                            ui.add(Label::new(muted(reason)).truncate())
                                .on_hover_text(reason);
                        } else {
                            ui.label(heading(size(item.bytes), 17.).color(ACCENT));
                            ui.label(muted(format!("{} files", item.files)));
                        }
                    });
                });
                let path = item.path.display().to_string();
                if review {
                    ui.label(muted(path));
                } else {
                    ui.add(Label::new(muted(&path)).truncate())
                        .on_hover_text(path);
                }
                ui.separator();
                if allowed && item.selected {
                    count += 1;
                    bytes = bytes.saturating_add(item.bytes);
                }
            }
        });
    ui.separator();
    ui.horizontal(|ui| {
        if review {
            if button(ui, "Cancel", false).clicked() {
                *reviewing = false;
            }
        } else {
            ui.add_enabled_ui(count > 0, |ui| {
                if button(ui, "Review cleanup", true).clicked() {
                    *reviewing = true;
                }
            });
        }
        ui.label(muted(format!("{count} selected")));
        ui.label(heading(size(bytes), 19.).color(ACCENT));
        if review && count > 0 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Move to Recycle Bin", true).clicked() {
                    action = Some(Action::RecycleCaches);
                }
            });
        }
    });
    action
}

use crate::{
    Action,
    cache::Entry,
    view::{ACCENT, BASE, muted, size},
};
use eframe::egui::{
    text::{LayoutJob, TextWrapping},
    *,
};

const COLORS: [Color32; 7] = [
    ACCENT,
    Color32::from_rgb(84, 208, 186),
    Color32::from_rgb(119, 174, 248),
    Color32::from_rgb(250, 182, 132),
    Color32::from_rgb(236, 143, 180),
    Color32::from_rgb(115, 208, 233),
    Color32::from_rgb(203, 162, 246),
];

// Keep similarly sized groups together and split across the longer dimension.
fn layout(rect: Rect, weights: &[u64], total: u64, tiles: &mut Vec<Rect>) {
    if weights.len() == 1 {
        tiles.push(rect);
        return;
    }
    let mut left = weights[0];
    let mut split = 1;
    while split + 1 < weights.len() && left < total - left {
        let next = left + weights[split];
        if next.abs_diff(total - next) >= left.abs_diff(total - left) {
            break;
        }
        split += 1;
        left = next;
    }
    let fraction = left as f32 / total as f32;
    let (a, b) = if rect.width() >= rect.height() {
        rect.split_left_right_at_fraction(fraction)
    } else {
        rect.split_top_bottom_at_fraction(fraction)
    };
    layout(a, &weights[..split], left, tiles);
    layout(b, &weights[split..], total - left, tiles);
}

pub fn show(ui: &mut Ui, items: &[Entry], total: u64) -> Option<Action> {
    let height = (ui.available_height() - 42.).max(50.);
    let area = height * ui.available_width();
    let min_bytes = (1050. * total as f64 / area.max(1.) as f64).ceil() as u64;
    if total == 0 || items[0].bytes < min_bytes {
        return ui
            .allocate_ui_with_layout(
                vec2(ui.available_width(), height),
                Layout::top_down(Align::Center),
                |ui| {
                    ui.add_space((height * 0.5 - 38.).max(0.));
                    ui.label(muted(if total == 0 {
                        "This folder has no data to map."
                    } else {
                        "Each item is too small to show individually at this window size."
                    }));
                    ui.button("Show folder contents")
                        .clicked()
                        .then_some(Action::Contents)
                },
            )
            .inner;
    }
    let (bounds, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let visible = items.partition_point(|item| item.bytes > 0);
    let mut weights = Vec::new();
    let mut rest = total;
    for item in items.iter().take(95) {
        if item.bytes < min_bytes {
            break;
        }
        weights.push(item.bytes);
        rest -= item.bytes;
    }
    let individual = if visible == weights.len() + 1 {
        visible
    } else {
        weights.len()
    };
    if rest > 0 {
        weights.push(rest);
    }
    let mut tiles = Vec::with_capacity(weights.len());
    layout(bounds, &weights, total, &mut tiles);
    let mut action = None;
    for (i, (rect, bytes)) in tiles.into_iter().zip(weights).enumerate() {
        let rect = rect.shrink(1.5);
        if !rect.is_positive() {
            continue;
        }
        let grouped = i == individual;
        let (title, hint, glyph, color) = if grouped {
            (
                format!("Other ({})", visible - individual),
                "Show all items in Folder contents".into(),
                "\u{e8fd}",
                Color32::from_rgb(157, 169, 193),
            )
        } else {
            let item = &items[i];
            (
                item.path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                item.path.display().to_string(),
                if item.is_dir { "\u{e8d5}" } else { "\u{e8a5}" },
                COLORS[i % COLORS.len()],
            )
        };
        let percent = format!("{:.1}%", 100. * bytes as f64 / total as f64);
        let amount = size(bytes);
        let response = ui
            .interact(rect, ui.id().with(("tile", i)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(format!("{hint}\n{amount}   ·   {percent}"));
        response.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, true, format!("{title}, {amount}"))
        });
        if response.clicked() {
            action = Some(if grouped {
                Action::Contents
            } else if items[i].is_dir {
                Action::Browse(i)
            } else {
                Action::Reveal(items[i].path.clone())
            });
        }
        let p = ui.painter().with_clip_rect(rect);
        p.rect_filled(rect, 6, color);
        if response.hovered() || response.has_focus() {
            p.rect_stroke(rect, 6, (2., Color32::WHITE), StrokeKind::Inside);
        }
        if rect.width() < 35. || rect.height() < 21. {
            continue;
        }
        let large = rect.width() >= 145. && rect.height() >= 110.;
        let pad = if large { 14. } else { 6. };
        let inner = rect.shrink(pad);
        if large {
            p.text(
                inner.left_top(),
                Align2::LEFT_TOP,
                glyph,
                FontId::proportional(19.),
                BASE,
            );
            p.text(
                inner.right_top(),
                Align2::RIGHT_TOP,
                percent,
                FontId::proportional(15.),
                BASE,
            );
        }
        let mut bottom = inner.bottom();
        if rect.height() >= 54. && rect.width() >= 85. {
            bottom = p
                .text(
                    inner.left_bottom(),
                    Align2::LEFT_BOTTOM,
                    amount,
                    FontId::proportional(if large { 17. } else { 13. }),
                    BASE,
                )
                .top();
        }
        let font = FontId::new(
            if large { 21. } else { 14. },
            FontFamily::Name("bold".into()),
        );
        let mut job = LayoutJob::simple_singleline(title, font, BASE);
        job.wrap = TextWrapping::truncate_at_width(inner.width());
        let label = p.layout_job(job);
        let y = if bottom == inner.bottom() {
            rect.center().y - label.size().y * 0.5
        } else {
            bottom - label.size().y
        };
        p.galley(pos2(inner.left(), y), label, BASE);
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_follow_sizes_without_overlap() {
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(822., 284.));
        let mut tiles = Vec::new();
        let sizes = [57, 21, 7, 5, 5, 3, 2];
        layout(bounds, &sizes, 100, &mut tiles);
        assert_eq!(tiles.len(), sizes.len());
        for (i, tile) in tiles.iter().enumerate() {
            assert!((tile.area() / bounds.area() - sizes[i] as f32 / 100.).abs() < 1e-5);
            assert!(
                tiles[..i]
                    .iter()
                    .all(|prev| !prev.intersect(*tile).is_positive())
            );
        }
    }
}

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Ui, pos2, vec2};

use crate::git::{FileDiff, LineKind};

/// Draws a diff. Only the visible lines are laid out, so huge diffs stay fast.
pub fn show(ui: &mut Ui, title: Option<&str>, diff: Option<&FileDiff>) {
    if let Some(title) = title {
        ui.horizontal(|ui| {
            ui.strong(title);
        });
        ui.separator();
    }
    let Some(diff) = diff else {
        centered_hint(ui, "Sélectionnez un fichier pour voir ses modifications");
        return;
    };
    if diff.binary {
        centered_hint(ui, "Fichier binaire");
        return;
    }
    if diff.lines.is_empty() {
        centered_hint(ui, "Aucune modification de contenu");
        return;
    }

    let font = FontId::monospace(12.5);
    let dark = ui.visuals().dark_mode;
    let text_color = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    let (char_w, row_h) = {
        let g = ui
            .painter()
            .layout_no_wrap("0".into(), font.clone(), text_color);
        (g.size().x, g.size().y + 2.0)
    };
    let max_no = diff
        .lines
        .iter()
        .filter_map(|l| l.old_no.max(l.new_no))
        .max()
        .unwrap_or(0);
    let digits = max_no.to_string().len().max(3) as f32;
    let num_w = digits * char_w + 8.0;
    let gutter = 2.0 * num_w + 2.0 * char_w + 4.0;
    let max_chars = diff
        .lines
        .iter()
        .map(|l| l.text.chars().count())
        .max()
        .unwrap_or(0);
    let content_w = gutter + max_chars as f32 * char_w + 16.0;

    let (add_bg, del_bg, hunk_bg) = if dark {
        (
            Color32::from_rgba_unmultiplied(46, 160, 67, 45),
            Color32::from_rgba_unmultiplied(248, 81, 73, 45),
            Color32::from_rgba_unmultiplied(56, 139, 253, 35),
        )
    } else {
        (
            Color32::from_rgb(0xe6, 0xff, 0xec),
            Color32::from_rgb(0xff, 0xeb, 0xe9),
            Color32::from_rgb(0xdd, 0xf4, 0xff),
        )
    };
    let gutter_bg = ui.visuals().faint_bg_color;

    let mut lines = diff.lines.len();
    if diff.truncated {
        lines += 1;
    }
    egui::ScrollArea::both()
        .id_salt("diff")
        .auto_shrink([false, false])
        .show_rows(ui, row_h, lines, |ui, range| {
            let width = content_w.max(ui.available_width());
            for i in range {
                let (rect, _) = ui.allocate_exact_size(vec2(width, row_h), Sense::hover());
                let painter = ui.painter();
                let Some(line) = diff.lines.get(i) else {
                    painter.text(
                        rect.left_center() + vec2(gutter, 0.0),
                        Align2::LEFT_CENTER,
                        "… diff tronqué (trop volumineux)",
                        font.clone(),
                        weak,
                    );
                    continue;
                };
                let bg = match line.kind {
                    LineKind::Added => Some(add_bg),
                    LineKind::Removed => Some(del_bg),
                    LineKind::Hunk => Some(hunk_bg),
                    _ => None,
                };
                if let Some(bg) = bg {
                    painter.rect_filled(rect, 0.0, bg);
                }
                let gutter_rect = Rect::from_min_size(rect.min, vec2(2.0 * num_w, row_h));
                painter.rect_filled(gutter_rect, 0.0, gutter_bg);

                let y = rect.center().y;
                let num = |n: Option<u32>, right: f32| {
                    if let Some(n) = n {
                        painter.text(
                            pos2(rect.left() + right - 4.0, y),
                            Align2::RIGHT_CENTER,
                            n.to_string(),
                            font.clone(),
                            weak,
                        );
                    }
                };
                num(line.old_no, num_w);
                num(line.new_no, 2.0 * num_w);

                let (prefix, color) = match line.kind {
                    LineKind::Added => ("+", text_color),
                    LineKind::Removed => ("-", text_color),
                    LineKind::Hunk | LineKind::Info => ("", weak),
                    LineKind::Context => (" ", text_color),
                };
                let x = rect.left() + 2.0 * num_w + 4.0;
                painter.text(pos2(x, y), Align2::LEFT_CENTER, prefix, font.clone(), weak);
                painter.text(
                    pos2(x + 2.0 * char_w, y),
                    Align2::LEFT_CENTER,
                    &line.text,
                    font.clone(),
                    color,
                );
            }
        });
}

fn centered_hint(ui: &mut Ui, text: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() / 2.0 - 10.0);
        ui.weak(text);
    });
}

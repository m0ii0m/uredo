use std::collections::BTreeSet;

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Label, Layout, Rect, RichText, Sense, Ui, UiBuilder,
    pos2, vec2,
};
use rust_i18n::t;

use crate::app::Action;
use crate::git::{FileDiff, LineKind, Op, PatchKind, PatchTarget, patch};
use crate::ui::Dialog;

/// The added and removed lines the user clicked, as indexes in
/// `FileDiff::lines`.
#[derive(Default)]
pub struct LineSelection {
    lines: BTreeSet<usize>,
    /// Where a range selected with Shift starts.
    anchor: Option<usize>,
}

impl LineSelection {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// A click selects a line, or unselects the only selected one. With `add`
    /// the others stay selected, with `range` it goes on from the last click.
    fn click(&mut self, diff: &FileDiff, line: usize, range: bool, add: bool) {
        if let (true, Some(anchor)) = (range, self.anchor) {
            if !add {
                self.lines.clear();
            }
            self.lines.extend(
                (anchor.min(line)..=anchor.max(line)).filter(|&l| patch::is_selectable(diff, l)),
            );
            return;
        }
        let selected = self.lines.contains(&line) && (add || self.lines.len() == 1);
        if !add {
            self.lines.clear();
        }
        if selected {
            self.lines.remove(&line);
        } else if patch::is_selectable(diff, line) {
            self.lines.insert(line);
        }
        self.anchor = Some(line);
    }
}

/// What makes the hunks and lines of a working-copy file stageable.
pub struct Staging<'a> {
    pub staged: bool,
    /// False while an operation runs: the diff is about to change.
    pub enabled: bool,
    pub selection: &'a mut LineSelection,
    pub actions: &'a mut Vec<Action>,
}

impl Staging<'_> {
    /// Buttons applying some lines of the diff, laid out from right to left.
    fn buttons(&mut self, ui: &mut Ui, diff: &FileDiff, part: Part) {
        let count = self.selection.lines.len();
        let (apply, discard) = match (part, self.staged) {
            (Part::Hunk(_), false) => (t!("diff.stage_hunk"), t!("diff.discard_hunk")),
            (Part::Hunk(_), true) => (t!("diff.unstage_hunk"), t!("diff.discard_hunk")),
            (Part::Selection, false) => (
                t!("diff.stage_lines", count = count),
                t!("diff.discard_lines", count = count),
            ),
            (Part::Selection, true) => (
                t!("diff.unstage_lines", count = count),
                t!("diff.discard_lines", count = count),
            ),
        };
        let hint = matches!(part, Part::Hunk(_)).then(|| t!("diff.select_hint"));
        let clicked = |ui: &mut Ui, text: &str, hint: Option<&str>| {
            let button = egui::Button::new(RichText::new(text).size(11.5)).small();
            let mut r = ui.add_enabled(self.enabled, button);
            if let Some(hint) = hint {
                r = r.on_hover_text(hint);
            }
            r.clicked()
        };
        let op = |target: PatchTarget| {
            let patch = match part {
                Part::Hunk(h) => {
                    patch::build(diff, &patch::hunk_changes(diff, h), target.reverse())
                }
                Part::Selection => patch::build(diff, &self.selection.lines, target.reverse()),
            };
            patch.map(|patch| Op::ApplyPatch { patch, target })
        };
        let mut action = None;
        if clicked(ui, &apply, hint.as_deref()) {
            action = op(if self.staged {
                PatchTarget::Unstage
            } else {
                PatchTarget::Stage
            })
            .map(Action::Git);
        }
        // Only the working copy is discarded. A new file is deleted instead:
        // there is nothing to go back to.
        let is_new = diff
            .patch
            .as_ref()
            .is_some_and(|p| matches!(p.kind, PatchKind::Added(_)));
        if !self.staged && !is_new && clicked(ui, &discard, None) {
            let text = match part {
                Part::Hunk(_) => t!("confirm.discard_hunk_text"),
                Part::Selection => t!("confirm.discard_lines_text", count = count),
            };
            action = op(PatchTarget::Discard)
                .map(|op| Action::Dialog(Dialog::confirm(&t!("confirm.discard_title"), &text, op)));
        }
        self.actions.extend(action);
    }
}

#[derive(Clone, Copy)]
enum Part {
    Hunk(usize),
    Selection,
}

/// Draws a diff. Only the visible lines are laid out, so huge diffs stay fast.
/// With `staging`, its hunks and lines can be staged, unstaged or discarded.
pub fn show(
    ui: &mut Ui,
    title: Option<&str>,
    diff: Option<&FileDiff>,
    mut staging: Option<Staging<'_>>,
) {
    if diff.is_none_or(|d| d.patch.is_none()) {
        staging = None;
    }
    if let Some(title) = title {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let (Some(staging), Some(diff)) = (&mut staging, diff)
                    && !staging.selection.lines.is_empty()
                {
                    staging.buttons(ui, diff, Part::Selection);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Label::new(RichText::new(title).strong()).truncate());
                });
            });
        });
        ui.separator();
    }
    let Some(diff) = diff else {
        centered_hint(ui, &t!("diff.select_file"));
        return;
    };
    if diff.binary {
        centered_hint(ui, &t!("diff.binary"));
        return;
    }
    if diff.lines.is_empty() {
        centered_hint(ui, &t!("diff.no_changes"));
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
    let selected_bg = ui.visuals().selection.bg_fill;
    let selected_color = ui.visuals().selection.stroke.color;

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
                let sense = if staging.is_some() {
                    Sense::click()
                } else {
                    Sense::hover()
                };
                let (rect, response) = ui.allocate_exact_size(vec2(width, row_h), sense);
                let mut selected = false;
                if let Some(staging) = &mut staging {
                    if response.clicked() {
                        let m = ui.input(|i| i.modifiers);
                        staging.selection.click(diff, i, m.shift, m.command);
                    }
                    selected = staging.selection.lines.contains(&i);
                }
                let painter = ui.painter();
                let Some(line) = diff.lines.get(i) else {
                    painter.text(
                        rect.left_center() + vec2(gutter, 0.0),
                        Align2::LEFT_CENTER,
                        t!("diff.truncated"),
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
                let (gutter_bg, num_color) = if selected {
                    (selected_bg, selected_color)
                } else {
                    (gutter_bg, weak)
                };
                painter.rect_filled(gutter_rect, 0.0, gutter_bg);

                let y = rect.center().y;
                let num = |n: Option<u32>, right: f32| {
                    if let Some(n) = n {
                        painter.text(
                            pos2(rect.left() + right - 4.0, y),
                            Align2::RIGHT_CENTER,
                            n.to_string(),
                            font.clone(),
                            num_color,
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

                if let Some(staging) = &mut staging
                    && line.kind == LineKind::Hunk
                    && let Some(hunk) = diff.hunks.iter().position(|h| h.lines.start == i + 1)
                    && !patch::hunk_changes(diff, hunk).is_empty()
                {
                    // On the right of the visible part, however wide the lines are.
                    let clip = ui.clip_rect();
                    let area = Rect::from_x_y_ranges(
                        clip.left()..=clip.right().min(rect.right()) - 14.0,
                        rect.y_range(),
                    );
                    let mut child = ui.new_child(
                        UiBuilder::new()
                            .id_salt(("hunk", hunk))
                            .max_rect(area)
                            .layout(Layout::right_to_left(Align::Center)),
                    );
                    staging.buttons(&mut child, diff, Part::Hunk(hunk));
                }
            }
        });
}

fn centered_hint(ui: &mut Ui, text: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() / 2.0 - 10.0);
        ui.weak(text);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{DiffLine, Hunk, PatchInfo};

    #[test]
    fn clicks_select_changed_lines() {
        use LineKind::{Added, Context, Hunk as Header, Removed};
        let kinds = [Header, Removed, Added, Context, Added, Added];
        let diff = FileDiff {
            lines: kinds
                .map(|kind| DiffLine {
                    kind,
                    old_no: None,
                    new_no: None,
                    text: String::new(),
                    raw: b"x\n".to_vec(),
                })
                .into(),
            hunks: vec![Hunk {
                old_start: 1,
                new_start: 1,
                lines: 1..6,
            }],
            patch: Some(PatchInfo {
                path: "a".into(),
                kind: PatchKind::Modified,
            }),
            ..Default::default()
        };
        let mut s = LineSelection::default();
        let mut click = |line, range, add| {
            s.click(&diff, line, range, add);
            s.lines.iter().copied().collect::<Vec<_>>()
        };
        assert_eq!(click(2, false, false), [2]);
        assert_eq!(click(5, true, false), [2, 4, 5]);
        // The range still starts from the first click.
        assert_eq!(click(1, true, false), [1, 2]);
        assert_eq!(click(4, false, true), [1, 2, 4]);
        assert_eq!(click(1, false, true), [2, 4]);
        assert_eq!(click(4, false, false), [4]);
        assert!(click(4, false, false).is_empty());
        assert_eq!(click(5, false, false), [5]);
        assert!(click(3, false, false).is_empty(), "context");
    }
}

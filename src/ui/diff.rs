use std::collections::BTreeSet;
use std::ops::Range;

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Label, Layout, Rect, RichText, Sense, Ui, UiBuilder,
    pos2,
    text::{LayoutJob, TextWrapping},
    vec2,
};
use rust_i18n::t;

use crate::app::Action;
use crate::git::{FileDiff, LineKind, Op, PatchKind, PatchTarget, patch};
use crate::ui::Dialog;

/// Extra height of the header of a hunk.
const HUNK_PADDING: f32 = 6.0;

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

/// Width the panels next to a diff leave to it.
pub const MIN_WIDTH: f32 = 200.0;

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

    egui::ScrollArea::vertical()
        .id_salt("diff")
        .auto_shrink([false, false])
        .show_viewport(ui, |ui, viewport| {
            let width = ui.available_width();
            // Leaves some room for the scroll bar.
            let text_w = width - gutter - 16.0;
            let is_hunk = |i: usize| diff.lines.get(i).is_some_and(|l| l.kind == LineKind::Hunk);
            let wrap = |ui: &Ui, text: &str| {
                ui.fonts_mut(|f| wrap_text(text, text_w, char_w, |c| f.glyph_width(&font, c)))
            };
            // Top of each line, then the end of the last one.
            let spacing = ui.spacing().item_spacing.y;
            let lines = diff.lines.len() + usize::from(diff.truncated);
            let mut tops = Vec::with_capacity(lines + 1);
            let mut top = 0.0;
            for i in 0..lines {
                tops.push(top);
                let height = match diff.lines.get(i) {
                    // Always a single row, with some room for the buttons.
                    _ if is_hunk(i) => row_h + HUNK_PADDING,
                    // Most lines are short: do not measure them.
                    Some(l) if !l.text.is_ascii() || l.text.len() as f32 * char_w > text_w => {
                        wrap(ui, &l.text).len() as f32 * row_h
                    }
                    _ => row_h,
                };
                top += height + spacing;
            }
            tops.push(top);
            ui.set_height(top);
            let origin = ui.max_rect().min;

            let first = tops.partition_point(|t| *t <= viewport.top()).max(1) - 1;
            for i in first..lines {
                if tops[i] > viewport.bottom() {
                    break;
                }
                let rect = Rect::from_min_size(
                    origin + vec2(0.0, tops[i]),
                    vec2(width, tops[i + 1] - tops[i] - spacing),
                );
                let sense = if staging.is_some() {
                    Sense::click()
                } else {
                    Sense::hover()
                };
                let response = ui.interact(rect, ui.scope_id().with(("line", i)), sense);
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
                let gutter_rect = Rect::from_min_size(rect.min, vec2(2.0 * num_w, rect.height()));
                let (gutter_bg, num_color) = if selected {
                    (selected_bg, selected_color)
                } else {
                    (gutter_bg, weak)
                };
                painter.rect_filled(gutter_rect, 0.0, gutter_bg);

                if line.kind == LineKind::Hunk {
                    let mut right = rect.right() - 14.0;
                    if let Some(staging) = &mut staging
                        && let Some(hunk) = diff.hunks.iter().position(|h| h.lines.start == i + 1)
                        && !patch::hunk_changes(diff, hunk).is_empty()
                    {
                        let mut child = ui.new_child(
                            UiBuilder::new()
                                .id_salt(("hunk", hunk))
                                .max_rect(rect.with_max_x(right))
                                .layout(Layout::right_to_left(Align::Center)),
                        );
                        staging.buttons(&mut child, diff, Part::Hunk(hunk));
                        right = child.min_rect().left() - 8.0;
                    }
                    // The end of the text is cut before the buttons.
                    let left = rect.left() + gutter;
                    let mut job =
                        LayoutJob::simple_singleline(line.text.clone(), font.clone(), weak);
                    job.wrap = TextWrapping::truncate_at_width((right - left).max(0.0));
                    let galley = ui.painter().layout_job(job);
                    let pos = pos2(left, rect.center().y - galley.size().y / 2.0);
                    let elided = galley.elided;
                    ui.painter().galley(pos, galley, weak);
                    if elided {
                        response.on_hover_text(&line.text);
                    }
                    continue;
                }

                let y = rect.top() + row_h / 2.0;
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
                for (row, range) in wrap(ui, &line.text).into_iter().enumerate() {
                    let top = tops[i] + row as f32 * row_h;
                    // A single line may be much taller than the window.
                    if top + row_h < viewport.top() || top > viewport.bottom() {
                        continue;
                    }
                    painter.text(
                        pos2(x + 2.0 * char_w, y + row as f32 * row_h),
                        Align2::LEFT_CENTER,
                        &line.text[range],
                        font.clone(),
                        color,
                    );
                }
            }
        });
}

/// Splits a line into rows at most `max_w` wide, preferably between words.
/// ASCII characters are all `char_w` wide; `glyph_w` measures the others.
fn wrap_text(
    text: &str,
    max_w: f32,
    char_w: f32,
    mut glyph_w: impl FnMut(char) -> f32,
) -> Vec<Range<usize>> {
    // However narrow the window is, there is room for a few characters.
    let cols = ((max_w / char_w) as usize).max(8);
    let max_w = cols as f32 * char_w;
    let ascii = text.is_ascii();
    let mut rows = Vec::new();
    let mut start = 0;
    loop {
        let rest = &text[start..];
        let fit = if ascii {
            cols.min(rest.len())
        } else {
            let mut w = 0.0;
            rest.char_indices()
                .find(|(_, c)| {
                    w += match c.is_ascii() {
                        true => char_w,
                        // Not in the font: something is drawn in its place.
                        false => Some(glyph_w(*c)).filter(|w| *w > 0.0).unwrap_or(char_w),
                    };
                    // Rounding errors add up.
                    w > max_w + 0.01
                })
                .map_or(rest.len(), |(i, _)| i)
        };
        if fit == rest.len() {
            rows.push(start..text.len());
            return rows;
        }
        let cut = if rest[fit..].starts_with(' ') {
            fit + 1
        } else {
            // Not too far back: a long word is rather split than moved.
            rest[..fit]
                .char_indices()
                .rev()
                .take_while(|(i, _)| *i >= fit / 2)
                .find(|(_, c)| matches!(c, ' ' | ',' | ';' | '/'))
                .map_or(fit, |(i, _)| i + 1)
        };
        rows.push(start..start + cut);
        start += cut;
    }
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
    fn long_lines_are_wrapped() {
        // 10 columns; other characters take two.
        let rows = |text: &str| {
            wrap_text(text, 10.5, 1.0, |_| 2.0)
                .into_iter()
                .map(|r| text[r].to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(""), [""]);
        assert_eq!(rows("0123456789"), ["0123456789"]);
        assert_eq!(rows("0123456789a"), ["0123456789", "a"]);
        assert_eq!(rows("hello big world"), ["hello big ", "world"]);
        // The space after a full row does not start the next one.
        assert_eq!(rows("0123456789 abc"), ["0123456789 ", "abc"]);
        // The space is too far back.
        assert_eq!(rows("a 0123456789"), ["a 01234567", "89"]);
        assert_eq!(rows("日本語日本語"), ["日本語日本", "語"]);
        assert_eq!(rows("éé, ééé"), ["éé, ", "ééé"]);
        // Characters missing from the font have no width.
        assert_eq!(wrap_text(&"語".repeat(15), 10.0, 1.0, |_| 0.0).len(), 2);
        // Never stuck, however narrow.
        assert_eq!(wrap_text("0123456789", 0.0, 1.0, |_| 1.0), [0..8, 8..10]);
        assert_eq!(wrap_text("日本", 0.0, 1.0, |_| 1.0).len(), 1);
    }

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

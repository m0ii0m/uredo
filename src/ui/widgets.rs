//! Small shared drawing helpers.

use eframe::egui::{self, Color32, CornerRadius, RichText, Ui, UiBuilder};

use crate::git::{FileState, RefKind, RefLabel};

/// Lane colors of the commit graph.
pub const LANE_COLORS: [Color32; 8] = [
    Color32::from_rgb(0x4e, 0x9a, 0xf1),
    Color32::from_rgb(0xe5, 0x6b, 0x6f),
    Color32::from_rgb(0x5c, 0xb8, 0x5c),
    Color32::from_rgb(0xe0, 0xa1, 0x3c),
    Color32::from_rgb(0xa8, 0x7c, 0xdc),
    Color32::from_rgb(0x3c, 0xc0, 0xc0),
    Color32::from_rgb(0xd9, 0x78, 0xb4),
    Color32::from_rgb(0x9a, 0xa4, 0x3a),
];

pub fn lane_color(lane: usize) -> Color32 {
    LANE_COLORS[lane % LANE_COLORS.len()]
}

/// Lays out the contents of a resizable panel without letting them change its size.
///
/// egui makes a panel at least as big as its contents, but clips them to the size asked by the
/// pointer: dragging the edge below the size of the contents would leave an empty area.
pub fn panel_contents<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let rect = ui.max_rect();
    let result = add_contents(&mut ui.new_child(UiBuilder::new().max_rect(rect)));
    ui.advance_cursor_after_rect(rect);
    result
}

pub fn ref_badge(ui: &mut Ui, r: &RefLabel) -> egui::Response {
    let (fill, icon) = match r.kind {
        RefKind::Head => (Color32::from_rgb(0xc0, 0x39, 0x2b), ""),
        RefKind::LocalBranch => (Color32::from_rgb(0x2e, 0x8b, 0x57), "⎇ "),
        RefKind::RemoteBranch => (Color32::from_rgb(0x34, 0x6d, 0xb0), "☁ "),
        RefKind::Tag => (Color32::from_rgb(0xb0, 0x7a, 0x1c), "🏷 "),
    };
    let mut text = RichText::new(format!("{icon}{}", r.name))
        .color(Color32::WHITE)
        .small();
    if r.is_current {
        text = text.strong();
    }
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(3))
        .inner_margin(egui::Margin::symmetric(4, 0))
        .show(ui, |ui| {
            ui.add(egui::Label::new(text).selectable(false));
        })
        .response
}

pub fn state_color(state: FileState) -> Color32 {
    match state {
        FileState::Added | FileState::Untracked => Color32::from_rgb(0x5c, 0xb8, 0x5c),
        FileState::Modified | FileState::Typechange => Color32::from_rgb(0xe0, 0xa1, 0x3c),
        FileState::Deleted => Color32::from_rgb(0xe5, 0x6b, 0x6f),
        FileState::Renamed => Color32::from_rgb(0x4e, 0x9a, 0xf1),
        FileState::Conflicted => Color32::from_rgb(0xff, 0x45, 0x45),
    }
}

pub fn state_badge(ui: &mut Ui, state: FileState) {
    ui.label(
        RichText::new(state.letter())
            .monospace()
            .strong()
            .color(state_color(state)),
    );
}

pub fn format_time(secs: i64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_opt(secs, 0) {
        chrono::LocalResult::Single(t) => t.format(&rust_i18n::t!("time.format")).to_string(),
        _ => String::new(),
    }
}

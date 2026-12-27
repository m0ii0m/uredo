//! The repository tabs and their folders, reorganized by drag and drop.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Button, DragAndDrop, Rect, Response, RichText, Sense, Shape, Ui};
use rust_i18n::t;

use super::Dialog;
use super::dialogs::{Autofocus, Choice, buttons};
use crate::app::{Action, RepoTab};
use crate::picker::Pick;
use crate::tabs::{Entry, Folder, Item, Place, TabBar, TabsOp};

pub fn show(ui: &mut Ui, bar: &TabBar, tabs: &[RepoTab], active: usize, actions: &mut Vec<Action>) {
    let mut view = View {
        bar,
        tabs,
        active,
        actions,
        drop: None,
    };
    ui.horizontal_wrapped(|ui| {
        for item in bar.items() {
            match item {
                Item::Tab(path) => {
                    view.tab(ui, path);
                }
                Item::Folder(folder) => view.folder(ui, folder),
            }
        }
        view.end(ui);
        view.drag(ui);
    });
}

struct View<'a> {
    bar: &'a TabBar,
    tabs: &'a [RepoTab],
    active: usize,
    actions: &'a mut Vec<Action>,
    /// Where the dragged entry would go, and the mark showing it.
    drop: Option<(Place, Shape)>,
}

impl View<'_> {
    /// Returns the area of the tab, if its repository is open.
    fn tab(&mut self, ui: &mut Ui, path: &Path) -> Option<Rect> {
        let i = self.tabs.iter().position(|t| t.repo.workdir() == path)?;
        let selected = i == self.active;
        let name = self.tabs[i].repo.name();
        let mut text = RichText::new(&name);
        if selected {
            text = text.strong();
        }
        let r = ui
            .add(Button::selectable(selected, text).sense(Sense::click_and_drag()))
            .on_hover_text(path.display().to_string());
        if r.clicked() {
            self.actions.push(Action::SwitchTab(i));
        }
        if r.middle_clicked() {
            self.actions.push(Action::CloseTab(i));
        }
        r.context_menu(|ui| self.tab_menu(ui, i, path));
        let mut rect = r.rect;
        if selected {
            let close = ui.small_button("✖").on_hover_text(t!("menu.close"));
            if close.clicked() {
                self.actions.push(Action::CloseTab(i));
            }
            // It may be on the next row.
            if close.rect.left() > rect.left() {
                rect = rect.union(close.rect);
            }
        }
        self.drag_and_drop(ui, &r, rect, Entry::Tab(path.to_owned()), false);
        Some(rect)
    }

    fn tab_menu(&mut self, ui: &mut Ui, i: usize, path: &Path) {
        let current = self.bar.folder_of(path).map(|f| f.name.as_str());
        let entry = Entry::Tab(path.to_owned());
        let bar = self.bar;
        let others = || bar.folders().filter(|f| Some(f.name.as_str()) != current);
        if others().next().is_some() {
            ui.menu_button(t!("tabs.move_to_folder"), |ui| {
                for f in others() {
                    if ui.button(format!("📁 {}", f.name)).clicked() {
                        let place = Place::Into(f.name.clone());
                        self.push(TabsOp::Move(entry.clone(), place));
                    }
                }
            });
        }
        if ui.button(t!("tabs.move_to_new_folder")).clicked() {
            let target = FolderTarget::New(path.to_owned());
            self.actions.push(folder_dialog(self.bar, target));
        }
        if let Some(name) = current
            && ui.button(t!("tabs.leave_folder")).clicked()
        {
            let place = Place::After(Entry::Folder(name.to_owned()));
            self.push(TabsOp::Move(entry, place));
        }
        ui.separator();
        if ui.button(t!("menu.close_tab")).clicked() {
            self.actions.push(Action::CloseTab(i));
        }
    }

    fn folder(&mut self, ui: &mut Ui, folder: &Folder) {
        let background = ui.painter().add(Shape::Noop);
        let label = if folder.open {
            format!("📂 {}", folder.name)
        } else {
            format!("📁 {} ({})", folder.name, folder.tabs.len())
        };
        let r = ui.add(Button::selectable(false, label).sense(Sense::click_and_drag()));
        if r.clicked() {
            self.push(TabsOp::ToggleFolder(folder.name.clone()));
        }
        r.context_menu(|ui| self.folder_menu(ui, folder));
        let entry = Entry::Folder(folder.name.clone());
        self.drag_and_drop(ui, &r, r.rect, entry, folder.open);

        // One area per row.
        let mut areas = vec![r.rect];
        for path in &folder.tabs {
            // A closed folder still shows the current tab.
            let is_active = || {
                self.tabs
                    .get(self.active)
                    .is_some_and(|t| t.repo.workdir() == path)
            };
            if (folder.open || is_active())
                && let Some(rect) = self.tab(ui, path)
            {
                match areas.last_mut() {
                    Some(area) if rect.left() > area.left() => *area = area.union(rect),
                    _ => areas.push(rect),
                }
            }
        }
        let fill = ui
            .visuals()
            .widgets
            .noninteractive
            .bg_stroke
            .color
            .gamma_multiply(0.6);
        let areas = areas
            .into_iter()
            .map(|a| Shape::rect_filled(a.expand2(egui::vec2(2.0, 1.0)), 4.0, fill))
            .collect();
        ui.painter().set(background, Shape::Vec(areas));
    }

    fn folder_menu(&mut self, ui: &mut Ui, folder: &Folder) {
        let name = || folder.name.clone();
        if ui.button(t!("tabs.rename_folder")).clicked() {
            let target = FolderTarget::Rename(name());
            self.actions.push(folder_dialog(self.bar, target));
        }
        if ui.button(t!("tabs.ungroup")).clicked() {
            self.push(TabsOp::Ungroup(name()));
        }
        ui.separator();
        if ui.button(t!("tabs.close_folder")).clicked() {
            self.actions.push(Action::CloseTabFolder(name()));
        }
    }

    /// The button opening a repository. Dropping there, or anywhere further
    /// right, moves to the end.
    fn end(&mut self, ui: &mut Ui) {
        let r = ui.button("➕").on_hover_text(t!("menu.open_repo"));
        if r.clicked() {
            self.actions.push(Action::Pick(Pick::OpenRepo));
        }
        let mut area = r.rect;
        area.set_right(ui.max_rect().right().max(area.right()));
        if self.drop.is_none()
            && DragAndDrop::has_payload_of_type::<Entry>(ui.ctx())
            && ui.rect_contains_pointer(area)
        {
            self.drop = Some((Place::End, line(ui, r.rect, Side::Left)));
        }
    }

    /// Makes an entry both draggable by `r` and a place to drop another one
    /// in `area`.
    fn drag_and_drop(&mut self, ui: &Ui, r: &Response, area: Rect, entry: Entry, open: bool) {
        if r.drag_started_by(egui::PointerButton::Primary) {
            DragAndDrop::set_payload(ui.ctx(), entry.clone());
        }
        let Some(dragged) = DragAndDrop::payload::<Entry>(ui.ctx()) else {
            return;
        };
        // No gap between the tabs, where dropping would do nothing.
        if !ui.rect_contains_pointer(area.expand2(ui.spacing().item_spacing / 2.0)) {
            return;
        }
        let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
            return;
        };
        let at = (pos.x - area.left()) / area.width();
        if let Some(place) = place(self.bar, &dragged, entry, open, at) {
            let mark = match &place {
                Place::Before(_) => line(ui, area, Side::Left),
                Place::After(_) | Place::End => line(ui, area, Side::Right),
                Place::Into(_) => Shape::rect_stroke(
                    area,
                    4.0,
                    ui.visuals().selection.stroke,
                    egui::StrokeKind::Outside,
                ),
            };
            self.drop = Some((place, mark));
        }
    }

    /// Shows what is being dragged, and moves it once it is released.
    fn drag(&mut self, ui: &Ui) {
        let Some(dragged) = DragAndDrop::payload::<Entry>(ui.ctx()) else {
            return;
        };
        if ui.input(|i| i.pointer.any_released()) {
            DragAndDrop::clear_payload(ui.ctx());
            if let Some((place, _)) = self.drop.take() {
                self.push(TabsOp::Move((*dragged).clone(), place));
            }
            return;
        }
        if let Some((_, mark)) = self.drop.take() {
            ui.painter().add(mark);
        }
        let label = match &*dragged {
            Entry::Tab(path) => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            Entry::Folder(name) => format!("📁 {name}"),
        };
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            egui::Area::new(egui::Id::unique("dragged-tab"))
                .order(egui::Order::Tooltip)
                .interactable(false)
                .fixed_pos(pos + egui::vec2(12.0, 12.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style())
                        .show(ui, |ui| ui.add(egui::Label::new(label).extend()));
                });
        }
    }

    fn push(&mut self, op: TabsOp) {
        self.actions.push(Action::Tabs(op));
    }
}

enum Side {
    Left,
    Right,
}

/// The mark showing that the dragged entry goes beside this area.
fn line(ui: &Ui, rect: Rect, side: Side) -> Shape {
    let gap = ui.spacing().item_spacing.x / 2.0;
    let x = match side {
        Side::Left => rect.left() - gap,
        Side::Right => rect.right() + gap,
    };
    let stroke = egui::Stroke::new(2.0, ui.visuals().selection.stroke.color);
    Shape::line_segment(
        [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
        stroke,
    )
}

/// Where `dragged` goes when it is dropped on `target`. `at` is the position
/// of the pointer in the target: 0 on its left edge, 1 on its right edge.
/// `open`: the target is a folder whose tabs are displayed.
fn place(bar: &TabBar, dragged: &Entry, target: Entry, open: bool, at: f32) -> Option<Place> {
    if *dragged == target {
        return None;
    }
    match (dragged, target) {
        (Entry::Tab(_), Entry::Folder(name)) => Some(if at < 0.25 {
            Place::Before(Entry::Folder(name))
        } else if at > 0.75 && !open {
            Place::After(Entry::Folder(name))
        } else {
            Place::Into(name)
        }),
        // The right of an open folder is after its last tab.
        (Entry::Folder(_), target @ Entry::Folder(_)) if open => Some(Place::Before(target)),
        // Folders are never nested: only go beside another one.
        (Entry::Folder(name), Entry::Tab(tab)) if bar.folder_of(&tab).is_some() => {
            let folder = bar.folder_of(&tab)?;
            let is_last = folder.tabs.last() == Some(&tab);
            (folder.name != *name && is_last && at >= 0.5)
                .then(|| Place::After(Entry::Folder(folder.name.clone())))
        }
        (_, target) => Some(if at < 0.5 {
            Place::Before(target)
        } else {
            Place::After(target)
        }),
    }
}

/// Asks for the name of a folder of tabs.
pub struct FolderDialog {
    name: String,
    /// Names of the other folders.
    taken: Vec<String>,
    target: FolderTarget,
}

enum FolderTarget {
    /// Create a folder with this tab.
    New(PathBuf),
    Rename(String),
}

fn folder_dialog(bar: &TabBar, target: FolderTarget) -> Action {
    let name = match &target {
        FolderTarget::New(_) => String::new(),
        FolderTarget::Rename(name) => name.clone(),
    };
    let names = bar.folders().map(|f| f.name.clone());
    Action::Dialog(Dialog::TabFolder(FolderDialog {
        taken: names.filter(|n| *n != name).collect(),
        name,
        target,
    }))
}

pub(super) fn show_folder_dialog(
    ui: &mut Ui,
    d: &mut FolderDialog,
    actions: &mut Vec<Action>,
) -> Choice {
    let ok_label = match d.target {
        FolderTarget::New(_) => {
            ui.heading(t!("tabs.new_folder_title"));
            t!("common.create")
        }
        FolderTarget::Rename(_) => {
            ui.heading(t!("tabs.rename_folder_title"));
            t!("common.save")
        }
    };
    ui.add_space(6.0);
    ui.add(
        egui::TextEdit::singleline(&mut d.name)
            .hint_text(t!("tabs.folder_name"))
            .desired_width(f32::INFINITY),
    )
    .autofocus();
    let name = d.name.trim();
    let taken = d.taken.iter().any(|n| n == name);
    if taken {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            t!("tabs.folder_exists", name = name),
        );
    }
    let choice = buttons(ui, &ok_label, !name.is_empty() && !taken, true);
    if choice == Choice::Ok {
        let name = name.to_owned();
        actions.push(Action::Tabs(match &d.target {
            FolderTarget::New(tab) => TabsOp::NewFolder {
                name,
                tab: tab.clone(),
            },
            FolderTarget::Rename(from) => TabsOp::RenameFolder {
                from: from.clone(),
                to: name,
            },
        }));
    }
    choice
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_side_of_the_target_decides_where_to_drop() {
        let tab = |name: &str| Entry::Tab(name.into());
        let folder = |name: &str| Entry::Folder(name.into());
        let mut bar = TabBar::default();
        bar.sync(&["a", "b", "c", "d"].map(PathBuf::from));
        bar.apply(TabsOp::NewFolder {
            name: "W".into(),
            tab: "b".into(),
        });
        bar.apply(TabsOp::Move(tab("c"), Place::Into("W".into())));
        bar.apply(TabsOp::NewFolder {
            name: "X".into(),
            tab: "d".into(),
        });
        // a [W: b c] [X: d]
        let drop =
            |dragged: Entry, target: Entry, open, at| place(&bar, &dragged, target, open, at);

        assert_eq!(drop(tab("a"), tab("a"), false, 0.9), None);
        assert_eq!(
            drop(tab("a"), tab("b"), false, 0.1),
            Some(Place::Before(tab("b")))
        );
        assert_eq!(
            drop(tab("a"), tab("b"), false, 0.9),
            Some(Place::After(tab("b")))
        );

        let w = || folder("W");
        assert_eq!(drop(tab("a"), w(), true, 0.1), Some(Place::Before(w())));
        assert_eq!(
            drop(tab("a"), w(), true, 0.9),
            Some(Place::Into("W".into()))
        );
        assert_eq!(drop(tab("a"), w(), false, 0.9), Some(Place::After(w())));

        let x = || folder("X");
        assert_eq!(drop(x(), w(), true, 0.9), Some(Place::Before(w())));
        assert_eq!(drop(x(), w(), false, 0.9), Some(Place::After(w())));
        assert_eq!(drop(x(), tab("b"), false, 0.9), None);
        assert_eq!(drop(x(), tab("c"), false, 0.9), Some(Place::After(w())));
        assert_eq!(drop(w(), tab("c"), false, 0.9), None);
    }
}

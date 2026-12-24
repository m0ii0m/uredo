//! Branch names grouped into folders: `feature/login` is `login` in `feature`.

use std::collections::BTreeMap;

use eframe::egui::{self, Ui};

pub struct Tree<T> {
    /// Last part of the name, and the item.
    items: Vec<(String, T)>,
    folders: BTreeMap<String, Tree<T>>,
}

/// What the callback of [`Tree::show`] has to draw.
pub enum Node<'a, T> {
    Item(&'a str, &'a T),
    /// Context menu of a folder, given its path (`feature`, `a/b`).
    FolderMenu(&'a str),
}

impl<T> Tree<T> {
    pub fn new<'a>(items: impl IntoIterator<Item = (&'a str, T)>) -> Self {
        let mut root = Self::empty();
        for (name, item) in items {
            let mut parts: Vec<&str> = name.split('/').collect();
            let last = parts.pop().unwrap_or(name);
            let folder = parts.into_iter().fold(&mut root, |tree, part| {
                tree.folders
                    .entry(part.to_owned())
                    .or_insert_with(Self::empty)
            });
            folder.items.push((last.to_owned(), item));
        }
        root
    }

    fn empty() -> Self {
        Self {
            items: Vec::new(),
            folders: BTreeMap::new(),
        }
    }

    /// Draws the items, then the folders. `menus`: folders have a context menu.
    pub fn show(&self, ui: &mut Ui, menus: bool, draw: &mut dyn FnMut(&mut Ui, Node<'_, T>)) {
        self.show_in(ui, "", menus, draw);
    }

    fn show_in(
        &self,
        ui: &mut Ui,
        path: &str,
        menus: bool,
        draw: &mut dyn FnMut(&mut Ui, Node<'_, T>),
    ) {
        for (label, item) in &self.items {
            draw(ui, Node::Item(label, item));
        }
        for (name, folder) in &self.folders {
            let path = if path.is_empty() {
                name.clone()
            } else {
                format!("{path}/{name}")
            };
            let header = egui::CollapsingHeader::new(format!("📁 {name}"))
                .id_salt(("folder", &path))
                .default_open(true)
                .show(ui, |ui| folder.show_in(ui, &path, menus, draw))
                .header_response;
            if menus {
                header.context_menu(|ui| draw(ui, Node::FolderMenu(&path)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Tree;

    #[test]
    fn names_are_grouped_by_folder() {
        let names = ["main", "feature/a", "feature/ui/b", "fix/c", "feature/d"];
        let tree = Tree::new(names.map(|n| (n, n)));
        let items = |t: &Tree<&'static str>| -> Vec<(String, &'static str)> { t.items.clone() };
        assert_eq!(items(&tree), [("main".to_owned(), "main")]);
        assert_eq!(
            tree.folders.keys().collect::<Vec<_>>(),
            [&"feature".to_owned(), &"fix".to_owned()]
        );
        let feature = &tree.folders["feature"];
        assert_eq!(
            items(feature),
            [("a".to_owned(), "feature/a"), ("d".to_owned(), "feature/d")]
        );
        assert_eq!(
            items(&feature.folders["ui"]),
            [("b".to_owned(), "feature/ui/b")]
        );
    }
}

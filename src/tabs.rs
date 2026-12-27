//! Order of the repository tabs, and the folders grouping them.
//!
//! Tabs are known by the working directory of their repository, folders by
//! their name, which is unique.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabBar {
    items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Item {
    Tab(PathBuf),
    Folder(Folder),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub name: String,
    /// Its tabs are displayed.
    pub open: bool,
    pub tabs: Vec<PathBuf>,
}

/// Something that can be moved in the bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Tab(PathBuf),
    Folder(String),
}

/// Where to move an [`Entry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// Next to a tab means in the same folder as this tab.
    Before(Entry),
    After(Entry),
    /// At the end of a folder.
    Into(String),
    /// At the end of the bar, outside of any folder.
    End,
}

/// A change of the bar that opens or closes no tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabsOp {
    Move(Entry, Place),
    /// Create a folder holding this tab.
    NewFolder {
        name: String,
        tab: PathBuf,
    },
    RenameFolder {
        from: String,
        to: String,
    },
    /// Show or hide the tabs of a folder.
    ToggleFolder(String),
    /// Remove a folder but not its tabs.
    Ungroup(String),
}

impl TabBar {
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn folders(&self) -> impl Iterator<Item = &Folder> {
        self.items.iter().filter_map(|item| match item {
            Item::Folder(f) => Some(f),
            Item::Tab(_) => None,
        })
    }

    pub fn folder(&self, name: &str) -> Option<&Folder> {
        self.folders().find(|f| f.name == name)
    }

    /// The folder this tab is in.
    pub fn folder_of(&self, tab: &Path) -> Option<&Folder> {
        self.folders().find(|f| f.tabs.iter().any(|t| t == tab))
    }

    /// All the tabs, from left to right.
    fn tabs(&self) -> impl Iterator<Item = &PathBuf> {
        self.items.iter().flat_map(|item| match item {
            Item::Tab(t) => std::slice::from_ref(t),
            Item::Folder(f) => f.tabs.as_slice(),
        })
    }

    /// Makes the bar hold exactly the tabs of `open`: forgets the others, and
    /// adds the missing ones at the end.
    pub fn sync(&mut self, open: &[PathBuf]) {
        self.items.retain_mut(|item| match item {
            Item::Tab(t) => open.contains(t),
            Item::Folder(f) => {
                f.tabs.retain(|t| open.contains(t));
                true
            }
        });
        for tab in open {
            self.add(tab.clone());
        }
    }

    /// Adds a tab at the end, unless it is already there.
    pub fn add(&mut self, tab: PathBuf) {
        if !self.tabs().any(|t| *t == tab) {
            self.items.push(Item::Tab(tab));
        }
    }

    pub fn remove(&mut self, tab: &Path) {
        self.items.retain_mut(|item| match item {
            Item::Tab(t) => t != tab,
            Item::Folder(f) => {
                f.tabs.retain(|t| t != tab);
                true
            }
        });
    }

    /// The tab to show once this one is closed: the previous or next one,
    /// preferably in the same folder.
    pub fn neighbor(&self, tab: &Path) -> Option<PathBuf> {
        let beside = |tabs: Vec<&PathBuf>| {
            let i = tabs.iter().position(|t| *t == tab)?;
            let i = if i > 0 { i - 1 } else { i + 1 };
            tabs.get(i).map(|t| (*t).clone())
        };
        self.folder_of(tab)
            .and_then(|f| beside(f.tabs.iter().collect()))
            .or_else(|| beside(self.tabs().collect()))
    }

    pub fn apply(&mut self, op: TabsOp) {
        match op {
            TabsOp::Move(Entry::Tab(tab), place) => self.move_tab(tab, place),
            TabsOp::Move(Entry::Folder(name), place) => self.move_folder(&name, &place),
            TabsOp::NewFolder { name, tab } => {
                // In place of the tab, or after the folder it comes from.
                let Some(i) = self.index(&Entry::Tab(tab.clone())) else {
                    return;
                };
                if self.folder(&name).is_some() {
                    return;
                }
                let i = i + usize::from(self.folder_of(&tab).is_some());
                self.remove(&tab);
                let tabs = vec![tab];
                let open = true;
                self.items
                    .insert(i, Item::Folder(Folder { name, open, tabs }));
            }
            TabsOp::RenameFolder { from, to } => {
                if self.folder(&to).is_none()
                    && let Some(f) = self.folder_mut(&from)
                {
                    f.name = to;
                }
            }
            TabsOp::ToggleFolder(name) => {
                if let Some(f) = self.folder_mut(&name) {
                    f.open = !f.open;
                }
            }
            TabsOp::Ungroup(name) => {
                if let Some(i) = self.index(&Entry::Folder(name))
                    && let Item::Folder(f) = self.items.remove(i)
                {
                    self.items.splice(i..i, f.tabs.into_iter().map(Item::Tab));
                }
            }
        }
    }

    fn folder_mut(&mut self, name: &str) -> Option<&mut Folder> {
        self.items.iter_mut().find_map(|item| match item {
            Item::Folder(f) if f.name == name => Some(f),
            _ => None,
        })
    }

    /// Index in `items` of a folder, or of a tab or the folder it is in.
    fn index(&self, entry: &Entry) -> Option<usize> {
        self.items.iter().position(|item| match (item, entry) {
            (Item::Tab(t), Entry::Tab(tab)) => t == tab,
            (Item::Folder(f), Entry::Tab(tab)) => f.tabs.contains(tab),
            (Item::Folder(f), Entry::Folder(name)) => f.name == *name,
            (Item::Tab(_), Entry::Folder(_)) => false,
        })
    }

    fn move_tab(&mut self, tab: PathBuf, place: Place) {
        let (anchor, after) = match place {
            Place::Before(anchor) => (anchor, 0),
            Place::After(anchor) => (anchor, 1),
            Place::Into(name) => {
                if self.folder(&name).is_some() {
                    self.remove(&tab);
                    if let Some(f) = self.folder_mut(&name) {
                        f.tabs.push(tab);
                    }
                }
                return;
            }
            Place::End => {
                self.remove(&tab);
                self.items.push(Item::Tab(tab));
                return;
            }
        };
        if anchor == Entry::Tab(tab.clone()) || self.index(&anchor).is_none() {
            return;
        }
        self.remove(&tab);
        let Some(i) = self.index(&anchor) else {
            return;
        };
        if let Entry::Tab(anchor) = &anchor
            && let Item::Folder(f) = &mut self.items[i]
            && let Some(j) = f.tabs.iter().position(|t| t == anchor)
        {
            f.tabs.insert(j + after, tab);
        } else {
            self.items.insert(i + after, Item::Tab(tab));
        }
    }

    /// Folders are never nested: next to a tab of another folder means next
    /// to this folder.
    fn move_folder(&mut self, name: &str, place: &Place) {
        let Some(from) = self.index(&Entry::Folder(name.to_owned())) else {
            return;
        };
        let to = match place {
            Place::Before(anchor) => self.index(anchor),
            Place::After(anchor) => self.index(anchor).map(|i| i + 1),
            Place::Into(_) => None,
            Place::End => Some(self.items.len()),
        };
        if let Some(to) = to {
            let item = self.items.remove(from);
            // The items after the folder have just moved left.
            self.items.insert(to - usize::from(to > from), item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a bar from `a [Work: b c] d`; `(Work: b c)` is a closed folder.
    fn bar(text: &str) -> TabBar {
        let mut bar = TabBar::default();
        let mut folder: Option<Folder> = None;
        for word in text.split_whitespace() {
            if let Some(name) = word.strip_prefix(['[', '(']) {
                folder = Some(Folder {
                    name: name.trim_end_matches([':', ']', ')']).to_owned(),
                    open: word.starts_with('['),
                    tabs: Vec::new(),
                });
            } else {
                let tab = PathBuf::from(word.trim_end_matches([']', ')']));
                match &mut folder {
                    Some(f) => f.tabs.push(tab),
                    None => bar.items.push(Item::Tab(tab)),
                }
            }
            if word.ends_with([']', ')']) {
                bar.items.extend(folder.take().map(Item::Folder));
            }
        }
        bar
    }

    fn tab(name: &str) -> Entry {
        Entry::Tab(name.into())
    }

    fn folder(name: &str) -> Entry {
        Entry::Folder(name.into())
    }

    #[track_caller]
    fn check(before: &str, op: TabsOp, after: &str) {
        let mut b = bar(before);
        b.apply(op);
        assert_eq!(b, bar(after));
    }

    #[test]
    fn tabs_move_in_both_directions() {
        use Place::*;
        let mv = |t, place| TabsOp::Move(tab(t), place);
        check("a b c", mv("a", After(tab("b"))), "b a c");
        check("a b c", mv("a", Before(tab("c"))), "b a c");
        check("a b c", mv("c", Before(tab("a"))), "c a b");
        check("a b c", mv("a", End), "b c a");
        check("a b c", mv("b", Before(tab("b"))), "a b c");
        check("a b c", mv("b", After(tab("gone"))), "a b c");
    }

    #[test]
    fn tabs_move_in_and_out_of_folders() {
        use Place::*;
        let mv = |t, place| TabsOp::Move(tab(t), place);
        check("a [W: b c]", mv("a", After(tab("b"))), "[W: b a c]");
        check("a [W: b c]", mv("a", Into("W".into())), "[W: b c a]");
        check("a [W: b c]", mv("b", Into("W".into())), "a [W: c b]");
        check("a [W: b c]", mv("b", Before(folder("W"))), "a b [W: c]");
        check("a [W: b c]", mv("b", After(folder("W"))), "a [W: c] b");
        check("a [W: b c]", mv("c", Before(tab("a"))), "c a [W: b]");
        check("a [W: b]", mv("b", End), "a [W:] b");
        check("a", mv("a", Into("gone".into())), "a");
    }

    #[test]
    fn folders_move_with_their_tabs_and_are_never_nested() {
        use Place::*;
        let mv = |f, place| TabsOp::Move(folder(f), place);
        check("[W: a b] c d", mv("W", After(tab("c"))), "c [W: a b] d");
        check("c d [W: a b]", mv("W", Before(tab("c"))), "[W: a b] c d");
        check("(W: a) c d", mv("W", End), "c d (W: a)");
        check(
            "[W: a] c [X: d e]",
            mv("W", After(tab("d"))),
            "c [X: d e] [W: a]",
        );
        check("[W: a b] c", mv("W", After(tab("a"))), "[W: a b] c");
        check("[W: a] [X: b]", mv("W", Into("X".into())), "[W: a] [X: b]");
    }

    #[test]
    fn folders_are_created_renamed_and_ungrouped() {
        let new = |name: &str, tab: &str| TabsOp::NewFolder {
            name: name.into(),
            tab: tab.into(),
        };
        check("a b c", new("W", "b"), "a [W: b] c");
        check("[W: a b] c", new("X", "a"), "[W: b] [X: a] c");
        check("[W: a] b", new("W", "b"), "[W: a] b");

        let rename = |from: &str, to: &str| TabsOp::RenameFolder {
            from: from.into(),
            to: to.into(),
        };
        check("(W: a) b", rename("W", "X"), "(X: a) b");
        check("[W: a] [X: b]", rename("W", "X"), "[W: a] [X: b]");

        check("a [W: b c] d", TabsOp::Ungroup("W".into()), "a b c d");
        check("[W: a]", TabsOp::ToggleFolder("W".into()), "(W: a)");
    }

    #[test]
    fn sync_keeps_the_layout_of_the_open_tabs() {
        let mut b = bar("a [W: b c] d");
        b.sync(&["b", "d", "e"].map(PathBuf::from));
        assert_eq!(b, bar("[W: b] d e"));
    }

    #[test]
    fn closing_a_tab_stays_in_its_folder_if_possible() {
        let b = bar("a [W: b c] [X: d]");
        let neighbor = |t: &str| b.neighbor(Path::new(t)).unwrap();
        assert_eq!(neighbor("a"), Path::new("b"));
        assert_eq!(neighbor("b"), Path::new("c"));
        assert_eq!(neighbor("c"), Path::new("b"));
        assert_eq!(neighbor("d"), Path::new("c"));
        assert_eq!(bar("a").neighbor(Path::new("a")), None);
    }
}

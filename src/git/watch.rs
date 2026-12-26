//! Watches a repository to refresh it when files change.
//!
//! This is best effort: some file systems report nothing, and the system may
//! limit the number of watched directories. Refreshing when the window gets
//! the focus back covers what is missed here.

use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use git2::Repository;
use notify_debouncer_mini::notify::{ErrorKind, RecommendedWatcher, RecursiveMode};
use notify_debouncer_mini::{DebounceEventResult, DebouncedEventBatch, Debouncer, new_debouncer};

/// Groups the bursts of changes made by a build, a checkout…
const DELAY: Duration = Duration::from_millis(300);

/// macOS and Windows watch a whole tree at once. Elsewhere each directory
/// takes a watch, so ignored ones (`target/`, `node_modules/`) are left out.
const WHOLE_TREE: bool = cfg!(any(target_os = "macos", windows));

/// Files of the git directory shown by the UI, besides `refs/`. The others
/// (objects, logs, lock files) change all the time for nothing.
const GIT_FILES: [&str; 6] = [
    "HEAD",
    "index",
    "packed-refs",
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
];

enum Msg {
    Files(DebounceEventResult),
    Stop,
}

/// Tells when a repository changed. Dropping it stops the watch.
pub struct RepoWatcher {
    changes: Receiver<()>,
    messages: Sender<Msg>,
}

impl RepoWatcher {
    /// `wake` is called after each change. Never blocks: finding the
    /// directories to watch may take a while.
    pub fn new(workdir: PathBuf, wake: impl Fn() + Send + 'static) -> Self {
        let (msg_tx, msg_rx) = channel();
        let (changes_tx, changes_rx) = channel();
        let messages = msg_tx.clone();
        let run = move || {
            let Some(mut watch) = Watch::new(&workdir, msg_tx) else {
                return;
            };
            watch.watch_all();
            while let Ok(Msg::Files(event)) = msg_rx.recv() {
                if watch.handle(event) {
                    if changes_tx.send(()).is_err() {
                        break;
                    }
                    wake();
                }
            }
        };
        // Without this thread, only the automatic refresh is lost.
        let _ = thread::Builder::new()
            .name("repo-watcher".into())
            .spawn(run);
        Self {
            changes: changes_rx,
            messages,
        }
    }

    /// Whether something changed since the last call.
    pub fn changed(&self) -> bool {
        self.changes.try_iter().count() > 0
    }
}

impl Drop for RepoWatcher {
    fn drop(&mut self) {
        let _ = self.messages.send(Msg::Stop);
    }
}

struct Watch {
    repo: Repository,
    workdir: PathBuf,
    /// Git directory of the working copy, then the one shared by all
    /// worktrees. The same one twice in a plain repository.
    git_dirs: [PathBuf; 2],
    debouncer: Debouncer<RecommendedWatcher>,
}

impl Watch {
    fn new(workdir: &Path, messages: Sender<Msg>) -> Option<Self> {
        let repo = Repository::open(workdir).ok()?;
        let debouncer = new_debouncer(DELAY, move |event| {
            let _ = messages.send(Msg::Files(event));
        })
        .ok()?;
        Some(Self {
            workdir: workdir.to_path_buf(),
            git_dirs: [repo.path().to_path_buf(), repo.commondir().to_path_buf()],
            repo,
            debouncer,
        })
    }

    fn watch_all(&mut self) {
        let git_dirs = self.git_dirs.clone();
        let workdir = self.workdir.clone();
        if WHOLE_TREE {
            self.watch(&workdir, RecursiveMode::Recursive);
            for dir in git_dirs.iter().filter(|d| !d.starts_with(&workdir)) {
                self.watch(dir, RecursiveMode::Recursive);
            }
        } else {
            // First, in case the system limit is reached.
            for dir in &git_dirs {
                self.watch(dir, RecursiveMode::NonRecursive);
            }
            self.watch_tree(git_dirs[1].join("refs"));
            self.watch_tree(workdir);
        }
    }

    /// Watches a directory and those below it, one by one, without the ones
    /// that do not matter. Watching one again is harmless.
    fn watch_tree(&mut self, root: PathBuf) {
        // Breadth first: with too many directories, the deepest are left out.
        let mut queue = VecDeque::from([root]);
        while let Some(dir) = queue.pop_front() {
            if !self.watch(&dir, RecursiveMode::NonRecursive) {
                return;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                // Symbolic links are not followed, like in git.
                if entry.file_type().is_ok_and(|t| t.is_dir()) && self.matters(&entry.path()) {
                    queue.push_back(entry.path());
                }
            }
        }
    }

    /// Returns `false` when the system refuses any further watch. A directory
    /// that is unreadable or already gone is just skipped.
    fn watch(&mut self, dir: &Path, mode: RecursiveMode) -> bool {
        match self.debouncer.watcher().watch(dir, mode) {
            Ok(()) => true,
            Err(e) => !matches!(e.kind, ErrorKind::MaxFilesWatch),
        }
    }

    /// Follows the directories that appeared, and tells whether the change
    /// may be visible in the UI.
    fn handle(&mut self, event: DebounceEventResult) -> bool {
        let events = match event {
            Ok(DebouncedEventBatch::Events(events)) => events,
            // Some changes were lost, maybe new directories.
            Ok(DebouncedEventBatch::Rescan) => {
                self.watch_all();
                return true;
            }
            _ => return false,
        };
        let mut changed = false;
        let mut ignore_changed = false;
        for path in events.into_iter().map(|e| e.path) {
            if !self.matters(&path) {
                continue;
            }
            changed = true;
            if WHOLE_TREE {
                break;
            }
            ignore_changed |= path.file_name().is_some_and(|n| n == ".gitignore");
            if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                self.watch_tree(path);
            }
        }
        // Directories may not be ignored any more.
        if ignore_changed {
            self.watch_tree(self.workdir.clone());
        }
        changed
    }

    fn matters(&self, path: &Path) -> bool {
        // The git directory is usually inside the working copy.
        for dir in &self.git_dirs {
            if let Ok(path) = path.strip_prefix(dir) {
                return git_path_matters(path);
            }
        }
        let Ok(path) = path.strip_prefix(&self.workdir) else {
            return false;
        };
        // Git directory of a nested repository.
        let nested = path.components().any(|c| c.as_os_str() == ".git");
        !nested && !self.repo.is_path_ignored(path).unwrap_or(false)
    }
}

/// `path` is relative to the git directory.
fn git_path_matters(path: &Path) -> bool {
    let mut parts = path.components();
    let Some(Component::Normal(first)) = parts.next() else {
        return false;
    };
    if first == "refs" {
        return path.extension().is_none_or(|e| e != "lock");
    }
    parts.next().is_none() && GIT_FILES.iter().any(|f| first == *f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture {
        dir: PathBuf,
        watch: Watch,
        messages: Receiver<Msg>,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("uredo-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let repo = Repository::init(&dir).unwrap();
            let dir = repo.workdir().unwrap().to_path_buf();
            fs::write(dir.join(".gitignore"), "/target/\n*.log\n").unwrap();
            fs::create_dir_all(dir.join("target/debug")).unwrap();
            fs::create_dir_all(dir.join("src/ui")).unwrap();
            let (tx, messages) = channel();
            let mut watch = Watch::new(&dir, tx).unwrap();
            watch.watch_all();
            let mut fixture = Self {
                dir,
                watch,
                messages,
            };
            // macOS may still report the files created above.
            fixture.changed();
            fixture
        }

        fn write(&self, path: &str) {
            fs::write(self.dir.join(path), "x").unwrap();
        }

        /// Handles everything reported until nothing happens any more.
        fn changed(&mut self) -> bool {
            let mut changed = false;
            while let Ok(Msg::Files(event)) = self.messages.recv_timeout(DELAY * 4) {
                changed |= self.watch.handle(event);
            }
            changed
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn reports_working_copy_changes_but_not_ignored_files() {
        let mut f = Fixture::new("watch-files");
        f.write("src/ui/a.rs");
        assert!(f.changed());
        f.write("target/debug/out");
        f.write("src/build.log");
        assert!(!f.changed());
    }

    #[test]
    fn follows_new_directories_however_deep() {
        let mut f = Fixture::new("watch-new");
        fs::create_dir_all(f.dir.join("docs/en")).unwrap();
        assert!(f.changed());
        f.write("docs/en/index.md");
        assert!(f.changed());
    }

    #[test]
    fn follows_directories_that_stop_being_ignored() {
        let mut f = Fixture::new("watch-unignored");
        fs::write(f.dir.join(".gitignore"), "*.log\n").unwrap();
        assert!(f.changed());
        f.write("target/debug/out");
        assert!(f.changed());
    }

    #[test]
    fn reports_ref_changes_but_not_the_rest_of_the_git_directory() {
        let mut f = Fixture::new("watch-git");
        f.write(".git/objects/tmp_obj");
        f.write(".git/index.lock");
        f.write(".git/FETCH_HEAD");
        assert!(!f.changed());
        fs::create_dir_all(f.dir.join(".git/refs/heads/feature")).unwrap();
        assert!(f.changed());
        f.write(".git/refs/heads/feature/x");
        assert!(f.changed());
        f.write(".git/HEAD");
        assert!(f.changed());
    }

    #[test]
    fn reading_the_repository_is_not_a_change() {
        let mut f = Fixture::new("watch-read");
        f.write("src/a.rs");
        assert!(f.changed());
        let mut repo = crate::git::Repo::open(&f.dir).unwrap();
        repo.snapshot().unwrap();
        repo.workdir_diff("src/a.rs", false).unwrap();
        // Otherwise each refresh would start another one.
        assert!(!f.changed());
    }

    #[test]
    fn git_files_shown_by_the_ui_matter() {
        let matters = |p| git_path_matters(Path::new(p));
        assert!(matters("HEAD"));
        assert!(matters("index"));
        assert!(matters("packed-refs"));
        assert!(matters("MERGE_HEAD"));
        assert!(matters("refs/heads/main"));
        assert!(matters("refs/stash"));
        assert!(!matters("refs/heads/main.lock"));
        assert!(!matters("index.lock"));
        assert!(!matters("objects/ab/cdef"));
        assert!(!matters("logs/HEAD"));
        assert!(!matters("worktrees/other/HEAD"));
        assert!(!matters(""));
    }
}

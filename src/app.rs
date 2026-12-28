use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, Layout, RichText, ViewportCommand};
use git2::Oid;
use rust_i18n::t;
use serde::{Deserialize, Serialize};

use crate::git::{
    FileDiff, FileEntry, Op, OpResult, RemoteTags, Repo, RepoWatcher, Snapshot, Worker,
};
use crate::graph::GraphRow;
use crate::i18n::Language;
use crate::loader::{self, Loaded, Loader};
use crate::picker::{Pick, Picker};
use crate::ssh;
use crate::tabs::{TabBar, TabsOp};
use crate::ui::{self, Dialog, diff::LineSelection};

const STORAGE_KEY: &str = "uredo";
const MAX_RECENT: usize = 15;

/// State saved between sessions.
#[derive(Default, Serialize, Deserialize)]
struct Persisted {
    recent: Vec<PathBuf>,
    tabs: Vec<PathBuf>,
    active: usize,
    /// Order and folders of `tabs`.
    #[serde(default)]
    tab_bar: TabBar,
    #[serde(default)]
    language: Language,
    /// Private SSH key chosen in the settings. Its passphrase lives in the
    /// system keyring, never here.
    #[serde(default)]
    ssh_key: Option<PathBuf>,
    /// Last choice of "Push the tag" in the New tag dialog.
    #[serde(default)]
    push_new_tags: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Status,
    History,
}

/// Something the user asked for while the UI was being drawn. Collected
/// during the frame and applied at the end, to keep borrowing simple.
pub enum Action {
    Git(Op),
    Dialog(Dialog),
    /// Open the New tag dialog for the given commit id.
    NewTag(String),
    Refresh,
    SelectView(View),
    SelectCommit(Oid),
    SelectCommitFile(usize),
    SelectWorkdirFile {
        staged: bool,
        path: String,
    },
    OpenRepo(PathBuf),
    /// Open a native file picker; the path is handled in `UredoApp::picked`.
    Pick(Pick),
    SwitchTab(usize),
    CloseTab(usize),
    /// Close a folder of tabs and all its tabs.
    CloseTabFolder(String),
    /// Reorganize the tabs.
    Tabs(TabsOp),
    SetLanguage(Language),
    OpenSettings,
    SaveSettings {
        ssh_key: Option<PathBuf>,
        /// New passphrase of `ssh_key`, for the keyring.
        passphrase: Option<String>,
    },
    ForgetPassphrase(String),
}

/// An open repository and everything displayed about it.
pub struct RepoTab {
    pub repo: Repo,
    pub snap: Snapshot,
    pub graph: Vec<GraphRow>,
    pub view: View,
    pub selected_commit: Option<Oid>,
    pub commit_files: Vec<(FileEntry, FileDiff)>,
    pub selected_commit_file: Option<usize>,
    /// Selected working-copy file: (staged?, path).
    pub selected_wd: Option<(bool, String)>,
    pub wd_diff: Option<FileDiff>,
    /// Lines selected in `wd_diff`.
    pub wd_lines: LineSelection,
    pub commit_msg: String,
    pub amend: bool,
    pub push_after: bool,
    /// Scroll the history so that the selected commit is visible.
    pub scroll_to_commit: bool,
    /// Tags of the default remote, read after each fetch or push. `None`
    /// when unknown.
    remote_tags: Option<RemoteTags>,
    /// List the tags of the remote again once the refresh is over.
    list_tags: bool,
    /// `snap` is still empty until the first load is over.
    loaded: bool,
    loader: Loader,
    watcher: RepoWatcher,
    /// Something changed since the last refresh was requested.
    changed: bool,
    /// Why the last refresh failed.
    refresh_error: Option<String>,
}

impl RepoTab {
    /// Starts loading the repository in the background.
    fn new(repo: Repo, ctx: &egui::Context) -> anyhow::Result<Self> {
        let waker = || {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        let mut loader = Loader::new(Repo::open(repo.workdir())?, waker());
        loader.request();
        Ok(Self {
            watcher: RepoWatcher::new(repo.workdir().to_path_buf(), waker()),
            repo,
            snap: Snapshot::default(),
            graph: Vec::new(),
            view: View::History,
            selected_commit: None,
            commit_files: Vec::new(),
            selected_commit_file: None,
            selected_wd: None,
            wd_diff: None,
            wd_lines: LineSelection::default(),
            commit_msg: String::new(),
            amend: false,
            push_after: false,
            scroll_to_commit: false,
            remote_tags: None,
            list_tags: false,
            loaded: false,
            loader,
            changed: false,
            refresh_error: None,
        })
    }

    /// Loads everything again in the background. The current state stays
    /// displayed until `update` replaces it.
    fn refresh(&mut self) {
        self.changed = false;
        self.loader.request();
    }

    fn update(&mut self, loaded: Loaded) {
        let previous = std::mem::replace(&mut self.snap, loaded.snap);
        self.graph = loaded.graph;
        self.refresh_error = None;
        // Only once per message: the user may have erased it since.
        if self.snap.pending_message != previous.pending_message {
            self.prefill_message();
        }
        if !self.loaded {
            self.loaded = true;
            if !self.snap.status.is_clean() {
                self.view = View::Status;
            }
            self.select_default();
            return;
        }
        if let Some(id) = self.selected_commit
            && !self.snap.commits.iter().any(|c| c.id == id)
        {
            self.selected_commit = None;
            self.commit_files.clear();
            self.selected_commit_file = None;
        }
        // Keep the selected working-copy file if it is still listed.
        if let Some((staged, path)) = self.selected_wd.clone() {
            let list = if staged {
                &self.snap.status.staged
            } else {
                &self.snap.status.unstaged
            };
            if list.iter().any(|f| f.path == path) {
                self.select_wd(staged, path);
            } else {
                self.selected_wd = None;
                self.wd_diff = None;
            }
        }
    }

    fn prefill_message(&mut self) {
        if self.commit_msg.trim().is_empty()
            && let Some(m) = &self.snap.pending_message
        {
            self.commit_msg = m.clone();
        }
    }

    /// Preselects something useful so the diff area is not empty on opening.
    fn select_default(&mut self) {
        match self.view {
            View::History => {
                if let Some(id) = self.snap.commits.first().map(|c| c.id) {
                    let _ = self.select_commit(id);
                }
            }
            View::Status => {
                let st = &self.snap.status;
                let first = st
                    .unstaged
                    .first()
                    .map(|f| (false, f.path.clone()))
                    .or_else(|| st.staged.first().map(|f| (true, f.path.clone())));
                if let Some((staged, path)) = first {
                    self.select_wd(staged, path);
                }
            }
        }
    }

    pub fn select_commit(&mut self, id: Oid) -> anyhow::Result<()> {
        self.view = View::History;
        if self.selected_commit == Some(id) {
            return Ok(());
        }
        self.selected_commit = Some(id);
        self.commit_files = self.repo.commit_changes(id)?;
        self.selected_commit_file = (!self.commit_files.is_empty()).then_some(0);
        Ok(())
    }

    pub fn select_wd(&mut self, staged: bool, path: String) {
        let diff = self.repo.workdir_diff(&path, staged).ok();
        let selected = Some((staged, path));
        // A refresh that changes nothing here keeps the selected lines.
        if diff != self.wd_diff || selected != self.selected_wd {
            self.wd_lines.clear();
        }
        self.wd_diff = diff;
        self.selected_wd = selected;
    }

    pub fn head_message(&self) -> Option<&str> {
        let head = self.snap.head_oid?;
        self.snap
            .commits
            .iter()
            .find(|c| c.id == head)
            .map(|c| c.message.as_str())
    }

    /// The default remote, if it is known not to have this tag.
    pub fn tag_missing_on(&self, tag: &str) -> Option<&str> {
        self.remote_tags
            .as_ref()
            .filter(|t| !t.names.contains(tag))
            .map(|t| t.remote.as_str())
    }

    pub fn current_branch(&self) -> Option<&crate::git::BranchInfo> {
        self.snap.local_branches.iter().find(|b| b.is_head)
    }
}

pub struct UredoApp {
    /// In no particular order: see `tab_bar`.
    tabs: Vec<RepoTab>,
    tab_bar: TabBar,
    active: usize,
    recent: Vec<PathBuf>,
    language: Language,
    ssh_key: Option<PathBuf>,
    push_new_tags: bool,
    worker: Worker,
    picker: Picker,
    ctx: egui::Context,
    dialog: Option<Dialog>,
    /// Last message shown in the status bar: (success, text).
    message: Option<(bool, String)>,
    busy_label: String,
    was_focused: bool,
    title: String,
}

impl UredoApp {
    pub fn new(cc: &eframe::CreationContext<'_>, cli_path: Option<PathBuf>) -> Self {
        let persisted: Persisted = cc
            .storage
            .and_then(|s| eframe::get_value(s, STORAGE_KEY))
            .unwrap_or_default();
        persisted.language.apply();
        let mut worker = Worker::new(cc.egui_ctx.clone());
        worker.set_ssh_key(persisted.ssh_key.clone());
        let mut app = Self {
            tabs: Vec::new(),
            tab_bar: persisted.tab_bar,
            active: 0,
            recent: persisted.recent,
            language: persisted.language,
            ssh_key: persisted.ssh_key,
            push_new_tags: persisted.push_new_tags,
            worker,
            picker: Picker::default(),
            ctx: cc.egui_ctx.clone(),
            dialog: None,
            message: None,
            busy_label: String::new(),
            was_focused: true,
            title: String::new(),
        };
        for path in &persisted.tabs {
            if let Ok(tab) = Repo::open(path).and_then(|repo| RepoTab::new(repo, &app.ctx)) {
                app.tabs.push(tab);
            }
        }
        app.tab_bar.sync(&app.workdirs());
        app.active = persisted.active.min(app.tabs.len().saturating_sub(1));
        if let Some(path) = cli_path {
            app.open_repo(&path);
        }
        app
    }

    fn workdirs(&self) -> Vec<PathBuf> {
        self.tabs
            .iter()
            .map(|t| t.repo.workdir().to_path_buf())
            .collect()
    }

    fn tab(&mut self) -> Option<&mut RepoTab> {
        self.tabs.get_mut(self.active)
    }

    fn open_repo(&mut self, path: &Path) {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if let Err(e) = self.try_open_repo(&path) {
            self.error(&t!("error.open_repo"), format!("{e:#}"));
        }
    }

    fn try_open_repo(&mut self, path: &Path) -> anyhow::Result<()> {
        let repo = Repo::open(path)?;
        let workdir = repo.workdir().to_path_buf();
        if let Some(i) = self.tab_index(&workdir) {
            self.active = i;
        } else {
            self.tabs.push(RepoTab::new(repo, &self.ctx)?);
            self.active = self.tabs.len() - 1;
            self.tab_bar.add(workdir.clone());
        }
        self.recent.retain(|p| *p != workdir);
        self.recent.insert(0, workdir);
        self.recent.truncate(MAX_RECENT);
        Ok(())
    }

    /// Displays the snapshots that are ready, and refreshes the current tab
    /// if its repository changed. The other tabs wait until they are shown.
    fn poll_tabs(&mut self) {
        for tab in &mut self.tabs {
            tab.changed |= tab.watcher.changed();
        }
        // The rows must not move under an open menu: it would then apply to
        // another file or branch.
        if egui::Popup::is_any_open(&self.ctx) {
            if self.tabs.iter().any(|t| t.changed || t.loader.is_loading()) {
                self.ctx.request_repaint_after(loader::SLOW);
            }
            return;
        }
        let mut list_tags = Vec::new();
        let mut failed = Vec::new();
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            match tab.loader.poll() {
                Some(Ok(loaded)) => {
                    tab.update(loaded);
                    if std::mem::take(&mut tab.list_tags) {
                        list_tags.push(tab.repo.workdir().to_path_buf());
                    }
                }
                Some(Err(e)) if tab.loaded => {
                    let error = format!("{e:#}");
                    tab.refresh_error = Some(t!("error.refresh_with", error = error).into_owned());
                }
                Some(Err(e)) => failed.push((i, format!("{e:#}"))),
                None => {}
            }
        }
        for workdir in list_tags {
            self.list_remote_tags(&workdir);
        }
        // There is nothing to show in a tab that could not be loaded once.
        for (i, error) in failed.into_iter().rev() {
            self.close_tab(i);
            self.error(&t!("error.open_repo"), error);
        }
        // An operation ends with a refresh anyway, and a refresh is never
        // interrupted: constant changes would otherwise prevent any update.
        let busy = self.worker.is_busy();
        if let Some(tab) = self.tab()
            && tab.changed
            && !busy
            && !tab.loader.is_loading()
        {
            tab.refresh();
        }
    }

    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        let workdir = self.tabs[i].repo.workdir().to_path_buf();
        let next = if i == self.active {
            self.tab_bar.neighbor(&workdir)
        } else {
            let active = self.tabs.get(self.active);
            active.map(|t| t.repo.workdir().to_path_buf())
        };
        self.tabs.remove(i);
        self.tab_bar.remove(&workdir);
        self.active = next.and_then(|w| self.tab_index(&w)).unwrap_or(0);
    }

    fn tab_index(&self, workdir: &Path) -> Option<usize> {
        self.tabs.iter().position(|t| t.repo.workdir() == workdir)
    }

    fn error(&mut self, title: &str, text: String) {
        self.message = Some((false, title.to_owned()));
        self.dialog = Some(Dialog::Error {
            title: title.to_owned(),
            text,
        });
    }

    fn submit(&mut self, op: Op) {
        // Without a remote, the dialog has no such checkbox to remember.
        if let Op::CreateTag { push, .. } = &op
            && self.tab().is_some_and(|t| !t.snap.remotes.is_empty())
        {
            self.push_new_tags = push.is_some();
        }
        let workdir = match &op {
            Op::Clone { dest, .. } => dest.parent().map(Path::to_path_buf),
            Op::Init(path) => Some(path.clone()),
            _ => self
                .tabs
                .get(self.active)
                .map(|t| t.repo.workdir().to_path_buf()),
        };
        if let Some(workdir) = workdir {
            self.busy_label = op.label();
            self.worker.submit(workdir, op);
        }
    }

    /// Reads the tags of the default remote again, to tell which local ones
    /// are not pushed yet.
    fn list_remote_tags(&mut self, workdir: &Path) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.repo.workdir() == workdir) else {
            return;
        };
        let remote = ui::push::default_remote(&tab.snap.remotes, None);
        match remote.filter(|_| !tab.snap.tags.is_empty()) {
            Some(remote) => {
                let op = Op::ListRemoteTags { remote };
                self.busy_label = op.label();
                self.worker.submit(workdir.to_path_buf(), op);
            }
            None => tab.remote_tags = None,
        }
    }

    fn handle_result(&mut self, res: OpResult) {
        if let Some(remote) = res.tags_of {
            // Nobody asked for it: a failure only means "unknown".
            if let Some(tab) = self
                .tabs
                .iter_mut()
                .find(|t| t.repo.workdir() == res.workdir)
            {
                tab.remote_tags = res.success.then(|| RemoteTags::parse(remote, &res.output));
            }
            return;
        }
        if res.was_test {
            let text = if res.success {
                t!("settings.connection_ok").into_owned()
            } else {
                res.output.clone()
            };
            if let Some(Dialog::Settings {
                testing,
                test_result,
                ..
            }) = &mut self.dialog
            {
                *testing = false;
                *test_result = Some((res.success, text));
                return;
            }
            if res.success {
                self.message = Some((true, text));
                return;
            }
        }
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|t| t.repo.workdir() == res.workdir)
        {
            if res.success && res.was_commit {
                tab.commit_msg.clear();
                tab.amend = false;
            }
            // Do not wait for the refresh: the buttons of the diff are enabled
            // again, and the part just applied must not be there anymore.
            if res.was_patch
                && let Some((staged, path)) = tab.selected_wd.clone()
            {
                tab.select_wd(staged, path);
            }
            tab.list_tags |= res.success && res.syncs_tags;
            tab.refresh();
        }
        if res.success {
            let last = res.output.lines().last().unwrap_or("").trim();
            let done = res.label.trim_end_matches('…');
            self.message = Some((
                true,
                if last.is_empty() {
                    t!("statusbar.op_done", op = done).into_owned()
                } else {
                    t!("statusbar.op_output", op = done, output = last).into_owned()
                },
            ));
            if let Some(url) = res.open_url {
                self.ctx.open_url(egui::OpenUrl::new_tab(url));
            }
            if let Some(path) = res.open_after {
                self.open_repo(&path);
            }
        } else {
            let label = res.label.trim_end_matches('…').to_owned();
            self.error(&t!("error.op_failed", op = label), res.output);
        }
    }

    fn picked(&mut self, pick: Pick, path: PathBuf) {
        match (pick, &mut self.dialog) {
            (Pick::OpenRepo, _) => self.open_repo(&path),
            (Pick::InitRepo, _) => self.submit(Op::Init(path)),
            (Pick::CloneParent, Some(Dialog::Clone { parent, .. })) => {
                *parent = path.display().to_string();
            }
            (Pick::SshKey, Some(Dialog::Settings { key, .. })) => {
                *key = path.display().to_string();
            }
            // The dialog that asked for the path was closed meanwhile.
            _ => {}
        }
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::Git(op) => self.submit(op),
            Action::Dialog(d) => self.dialog = Some(d),
            Action::NewTag(at) => {
                let push = self.push_new_tags;
                if let Some(t) = self.tab() {
                    self.dialog = Some(Dialog::create_tag(at, &t.snap.remotes, push));
                }
            }
            Action::Refresh => {
                if let Some(t) = self.tab() {
                    t.refresh();
                }
            }
            Action::SelectView(v) => {
                if let Some(t) = self.tab() {
                    t.view = v;
                }
            }
            Action::SelectCommit(id) => {
                if let Some(Err(e)) = self.tab().map(|t| t.select_commit(id)) {
                    self.error(&t!("error.read_commit"), format!("{e:#}"));
                }
            }
            Action::SelectCommitFile(i) => {
                if let Some(t) = self.tab() {
                    t.selected_commit_file = Some(i);
                }
            }
            Action::SelectWorkdirFile { staged, path } => {
                if let Some(t) = self.tab() {
                    t.select_wd(staged, path);
                }
            }
            Action::OpenRepo(path) => self.open_repo(&path),
            Action::Pick(pick) => self.picker.open(&self.ctx, pick),
            Action::SwitchTab(i) => self.active = i.min(self.tabs.len().saturating_sub(1)),
            Action::CloseTab(i) => self.close_tab(i),
            Action::CloseTabFolder(name) => {
                let folder = self.tab_bar.folder(&name);
                for workdir in folder.map(|f| f.tabs.clone()).unwrap_or_default() {
                    if let Some(i) = self.tab_index(&workdir) {
                        self.close_tab(i);
                    }
                }
                self.tab_bar.apply(TabsOp::Ungroup(name));
            }
            Action::Tabs(op) => self.tab_bar.apply(op),
            Action::SetLanguage(language) => {
                language.apply();
                self.language = language;
            }
            Action::OpenSettings => {
                self.dialog = Some(Dialog::settings(
                    self.ssh_key.as_deref(),
                    !self.tabs.is_empty(),
                ));
            }
            Action::SaveSettings {
                ssh_key,
                passphrase,
            } => {
                if let (Some(key), Some(passphrase)) = (&ssh_key, passphrase)
                    && let Err(e) = ssh::save_passphrase(&key.to_string_lossy(), &passphrase)
                {
                    self.error(&t!("error.keyring"), e.to_string());
                }
                self.worker.set_ssh_key(ssh_key.clone());
                self.ssh_key = ssh_key;
            }
            Action::ForgetPassphrase(key) => {
                if let Err(e) = ssh::forget_passphrase(&key) {
                    self.error(&t!("error.keyring"), e.to_string());
                }
            }
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let title = match self.tabs.get(self.active) {
            Some(t) => format!("{} — uredo", t.repo.name()),
            None => "uredo".to_owned(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn menu_and_tabs(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::Panel::top("menu").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button(t!("menu.file"), |ui| {
                    if ui.button(t!("common.open_repo")).clicked() {
                        actions.push(Action::Pick(Pick::OpenRepo));
                    }
                    if ui.button(t!("common.clone_repo")).clicked() {
                        actions.push(Action::Dialog(Dialog::clone_repo()));
                    }
                    if ui.button(t!("common.create_repo")).clicked() {
                        actions.push(Action::Pick(Pick::InitRepo));
                    }
                    ui.menu_button(t!("menu.recent"), |ui| {
                        if self.recent.is_empty() {
                            ui.weak(t!("menu.no_recent"));
                        }
                        for p in &self.recent {
                            if ui.button(p.display().to_string()).clicked() {
                                actions.push(Action::OpenRepo(p.clone()));
                            }
                        }
                    });
                    ui.separator();
                    if ui.button(t!("menu.settings")).clicked() {
                        actions.push(Action::OpenSettings);
                    }
                    ui.separator();
                    if ui.button(t!("menu.quit")).clicked() {
                        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    }
                });
                if let Some(tab) = self.tabs.get(self.active).filter(|t| t.loaded) {
                    ui.menu_button(t!("menu.repository"), |ui| {
                        ui::flow::menu(ui, tab, actions);
                    });
                }
                ui.menu_button(t!("menu.view"), |ui| {
                    egui::widgets::global_theme_preference_buttons(ui);
                    ui.separator();
                    ui.menu_button(t!("menu.language"), |ui| {
                        for language in Language::ALL {
                            if ui
                                .radio(self.language == language, language.name())
                                .clicked()
                            {
                                actions.push(Action::SetLanguage(language));
                            }
                        }
                    });
                });
                ui.menu_button(t!("menu.help"), |ui| {
                    if ui.button(t!("menu.about")).clicked() {
                        actions.push(Action::Dialog(Dialog::About));
                    }
                });
                ui.separator();
                ui::tabs::show(ui, &self.tab_bar, &self.tabs, self.active, actions);
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                let tab = self.tabs.get(self.active).filter(|t| t.loaded);
                if let Some(tab) = tab {
                    match &tab.snap.head {
                        Some(b) => ui.label(format!("⎇ {b}")),
                        None => ui.label(format!("⎇ {}", t!("statusbar.detached_head"))),
                    };
                    if let Some(b) = tab.current_branch()
                        && let Some(up) = &b.upstream
                    {
                        ui.weak(format!("→ {up}  ↑{} ↓{}", b.ahead, b.behind));
                    }
                    if let Some(ongoing) = tab.snap.ongoing {
                        ui.separator();
                        ui.colored_label(ui.visuals().warn_fg_color, ongoing.label());
                        if ongoing.command().is_some() {
                            if ui.small_button(t!("statusbar.abort")).clicked() {
                                actions.push(Action::Git(Op::Abort(ongoing)));
                            }
                            if ongoing != crate::git::Ongoing::Merge
                                && ui.small_button(t!("statusbar.continue")).clicked()
                            {
                                actions.push(Action::Git(Op::Continue(ongoing)));
                            }
                        }
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.worker.is_busy() {
                        ui.add(egui::Spinner::new());
                        ui.label(&self.busy_label);
                    } else if tab.is_some_and(|t| t.loader.is_slow()) {
                        ui.add(egui::Spinner::new());
                        ui.label(t!("statusbar.refreshing"));
                    } else if let Some(error) = tab.and_then(|t| t.refresh_error.as_ref()) {
                        let text = RichText::new(error).color(ui.visuals().error_fg_color);
                        ui.add(egui::Label::new(text).truncate());
                    } else if let Some((ok, msg)) = &self.message {
                        let color = if *ok {
                            ui.visuals().weak_text_color()
                        } else {
                            ui.visuals().error_fg_color
                        };
                        ui.add(egui::Label::new(RichText::new(msg).color(color)).truncate());
                    }
                });
                if tab.is_some_and(|t| t.loader.is_loading()) {
                    // To show the indicator if it takes longer.
                    ui.ctx().request_repaint_after(loader::SLOW);
                }
            });
        });
    }
}

impl eframe::App for UredoApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        for res in self.worker.poll() {
            self.handle_result(res);
        }
        if let Some((pick, Some(path))) = self.picker.poll() {
            self.picked(pick, path);
        }

        // Also refresh when the window gets the focus back, like most Git
        // GUIs: not every change can be watched.
        let focused = ui.input(|i| i.focused);
        if focused
            && !self.was_focused
            && let Some(tab) = self.tab()
        {
            tab.changed = true;
        }
        self.was_focused = focused;
        self.poll_tabs();

        let mut actions = Vec::new();
        ui.input_mut(|i| {
            if i.consume_key(egui::Modifiers::NONE, egui::Key::F5) {
                actions.push(Action::Refresh);
            }
            if i.consume_key(egui::Modifiers::COMMAND, egui::Key::O) {
                actions.push(Action::Pick(Pick::OpenRepo));
            }
        });

        self.update_title(ui.ctx());
        self.menu_and_tabs(ui, &mut actions);
        self.status_bar(ui, &mut actions);

        let busy = self.worker.is_busy();
        let recent = self.recent.clone();
        match self.tabs.get_mut(self.active) {
            Some(tab) if !tab.loaded => {
                egui::CentralPanel::default_margins().show(ui, |ui| {
                    ui.centered_and_justified(|ui| ui.add(egui::Spinner::new().size(32.0)));
                });
            }
            Some(tab) => {
                egui::Panel::top("toolbar").show(ui, |ui| {
                    ui::toolbar::show(ui, tab, busy, &mut actions);
                });
                egui::Panel::left("sidebar")
                    .resizable(true)
                    .default_size(230.0)
                    .show(ui, |ui| {
                        ui::widgets::panel_contents(ui, |ui| {
                            ui::sidebar::show(ui, tab, &mut actions);
                        });
                    });
                egui::CentralPanel::default_margins().show(ui, |ui| match tab.view {
                    View::Status => ui::status::show(ui, tab, busy, &mut actions),
                    View::History => ui::history::show(ui, tab, &mut actions),
                });
            }
            None => {
                egui::CentralPanel::default_margins()
                    .show(ui, |ui| ui::welcome::show(ui, &recent, &mut actions));
            }
        }

        let repo = self.tabs.get(self.active).map(|t| &t.repo);
        if let Some(dialog) = &mut self.dialog
            && !ui::dialogs::show(ui.ctx(), dialog, repo, &mut actions)
        {
            self.dialog = None;
        }

        for a in actions {
            self.apply(a);
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let persisted = Persisted {
            recent: self.recent.clone(),
            tabs: self.workdirs(),
            active: self.active,
            tab_bar: self.tab_bar.clone(),
            language: self.language,
            ssh_key: self.ssh_key.clone(),
            push_new_tags: self.push_new_tags,
        };
        eframe::set_value(storage, STORAGE_KEY, &persisted);
    }
}

//! Native file pickers, opened without blocking the UI thread.
//!
//! A synchronous `rfd::FileDialog` stops the event loop until it is closed,
//! and the desktop then reports the window as not responding. The dialog is
//! instead spawned on the UI thread (required on macOS) and awaited on a
//! helper thread; the result is polled every frame.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui;
use rfd::FileHandle;
use rust_i18n::t;

use crate::ssh;

/// What the picked path is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Open an existing repository.
    OpenRepo,
    /// Folder in which to create a new repository.
    InitRepo,
    /// Parent folder of the Clone dialog.
    CloneParent,
    /// Private SSH key of the Settings dialog.
    SshKey,
}

#[derive(Default)]
pub struct Picker {
    pending: Option<(Pick, Receiver<Option<PathBuf>>)>,
}

impl Picker {
    /// Opens the native dialog for `pick`, unless one is already open.
    pub fn open(&mut self, ctx: &egui::Context, pick: Pick) {
        if self.pending.is_some() {
            return;
        }
        let dialog = rfd::AsyncFileDialog::new();
        let task: Pin<Box<dyn Future<Output = Option<FileHandle>> + Send>> = match pick {
            Pick::OpenRepo => Box::pin(dialog.set_title(t!("picker.open_repo")).pick_folder()),
            Pick::InitRepo => Box::pin(dialog.set_title(t!("picker.new_repo")).pick_folder()),
            Pick::CloneParent => Box::pin(dialog.pick_folder()),
            Pick::SshKey => Box::pin(dialog.set_directory(ssh::expand_home("~/.ssh")).pick_file()),
        };
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let path = pollster::block_on(task).map(|f| f.path().to_path_buf());
            let _ = tx.send(path);
            ctx.request_repaint();
        });
        self.pending = Some((pick, rx));
    }

    /// Returns the outcome of the open dialog once it is closed (`None` path
    /// when cancelled).
    pub fn poll(&mut self) -> Option<(Pick, Option<PathBuf>)> {
        let (pick, rx) = self.pending.as_ref()?;
        let result = match rx.try_recv() {
            Ok(path) => Some((*pick, path)),
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Some((*pick, None)),
        };
        self.pending = None;
        result
    }
}

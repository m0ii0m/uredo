//! Loads snapshots on a background thread, so that a large repository never
//! freezes the window.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::git::{Repo, Snapshot};
use crate::graph::{self, GraphRow};

/// Loads shorter than this are not worth an indicator: it would only flicker.
pub const SLOW: Duration = Duration::from_millis(300);

/// A snapshot and the commit graph computed from it.
pub struct Loaded {
    pub snap: Snapshot,
    pub graph: Vec<GraphRow>,
}

/// Background thread reading one repository. It stops when this is dropped.
pub struct Loader {
    requests: Sender<u64>,
    results: Receiver<(u64, Result<Loaded>)>,
    /// Number of the last request: results of the previous ones are obsolete.
    last: u64,
    /// When the oldest unanswered request was made.
    since: Option<Instant>,
}

impl Loader {
    /// `repo` must not be shared with the UI: the thread keeps it. `wake` is
    /// called each time a result is ready.
    pub fn new(mut repo: Repo, wake: impl Fn() + Send + 'static) -> Self {
        let (req_tx, req_rx) = channel::<u64>();
        let (res_tx, res_rx) = channel();
        thread::Builder::new()
            .name("repo-loader".into())
            .spawn(move || {
                while let Ok(id) = req_rx.recv() {
                    // Only the latest request matters.
                    let id = req_rx.try_iter().last().unwrap_or(id);
                    let loaded = repo.snapshot().map(|snap| Loaded {
                        graph: graph::layout(&snap.commits),
                        snap,
                    });
                    if res_tx.send((id, loaded)).is_err() {
                        break;
                    }
                    wake();
                }
            })
            .expect("failed to spawn repository loader thread");
        Self {
            requests: req_tx,
            results: res_rx,
            last: 0,
            since: None,
        }
    }

    /// Asks for a new snapshot. One being loaded becomes obsolete.
    pub fn request(&mut self) {
        self.last += 1;
        self.since.get_or_insert_with(Instant::now);
        let _ = self.requests.send(self.last);
    }

    pub fn is_loading(&self) -> bool {
        self.since.is_some()
    }

    /// Loading for long enough to tell the user.
    pub fn is_slow(&self) -> bool {
        self.since.is_some_and(|t| t.elapsed() >= SLOW)
    }

    /// The answer to the last request, once it is ready.
    pub fn poll(&mut self) -> Option<Result<Loaded>> {
        let (_, result) = self.results.try_iter().find(|(id, _)| *id == self.last)?;
        self.since = None;
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_request_is_answered() {
        let dir = std::env::temp_dir().join(format!("uredo-loader-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        git2::Repository::init(&dir).unwrap();

        let (wake_tx, wake_rx) = channel();
        let mut loader = Loader::new(Repo::open(&dir).unwrap(), move || {
            let _ = wake_tx.send(());
        });
        assert!(!loader.is_loading());
        assert!(loader.poll().is_none());

        loader.request();
        wake_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        // The first result is ready but was superseded meanwhile.
        std::fs::write(dir.join("new.txt"), "x").unwrap();
        loader.request();
        let loaded = loop {
            if let Some(result) = loader.poll() {
                break result.unwrap();
            }
            assert!(loader.is_loading());
            wake_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        };
        assert_eq!(loaded.snap.status.unstaged.len(), 1);
        assert!(!loader.is_loading());
        assert!(loader.poll().is_none());

        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! Slow work (file moves, git, network) runs on background threads so the
//! window never freezes. Each job sends back one message.

use eframe::egui;
use savesync_core::detect::{HeroicGame, SteamGame};
use savesync_core::github::RepoInfo;
use savesync_core::gitsync::{HistoryEntry, RepoStatus, SyncReport};
use savesync_core::health::Check;
use savesync_core::link::{ApplyReport, UnlinkReport};
use savesync_core::scan::{AllScan, ScanResult};
use savesync_core::secrets::TokenStore;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Detect,
    Health,
    Link,
    Sync,
    Connect,
    GitStatus,
    History,
    Restore,
    Scan,
    ScanAll,
}

pub enum Msg {
    Detected { steam: Vec<SteamGame>, heroic: Vec<HeroicGame> },
    Health(Vec<Check>),
    Linked { game: String, result: Result<ApplyReport, String> },
    Unlinked { game: String, result: Result<UnlinkReport, String> },
    Synced { auto: bool, result: Result<SyncReport, String> },
    Connected(Result<(RepoInfo, TokenStore), String>),
    GitStatus(Result<RepoStatus, String>),
    History { game: String, result: Result<Vec<HistoryEntry>, String> },
    Restored { game: String, result: Result<Option<PathBuf>, String> },
    /// `key` tells a result apart from one of an earlier scan.
    Scanned { key: u64, dir: PathBuf, result: ScanResult },
    ScannedAll(AllScan),
    LinkedMany(Vec<(String, Result<ApplyReport, String>)>),
}

impl Msg {
    fn kind(&self) -> Kind {
        match self {
            Msg::Detected { .. } => Kind::Detect,
            Msg::Health(_) => Kind::Health,
            Msg::Linked { .. } | Msg::Unlinked { .. } | Msg::LinkedMany(_) => Kind::Link,
            Msg::Scanned { .. } => Kind::Scan,
            Msg::ScannedAll(_) => Kind::ScanAll,
            Msg::Synced { .. } => Kind::Sync,
            Msg::Connected(_) => Kind::Connect,
            Msg::GitStatus(_) => Kind::GitStatus,
            Msg::History { .. } => Kind::History,
            Msg::Restored { .. } => Kind::Restore,
        }
    }
}

pub struct Jobs {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
    busy: HashSet<Kind>,
}

impl Jobs {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            ctx,
            busy: HashSet::new(),
        }
    }

    /// Starts `f` on a thread unless a job of the same kind is running.
    pub fn spawn(&mut self, kind: Kind, f: impl FnOnce() -> Msg + Send + 'static) -> bool {
        if !self.busy.insert(kind) {
            return false;
        }
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let msg = f();
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
        true
    }

    pub fn is_busy(&self, kind: Kind) -> bool {
        self.busy.contains(&kind)
    }

    /// Is any job that changes files running?
    pub fn writing(&self) -> bool {
        [Kind::Link, Kind::Sync, Kind::Restore].iter().any(|k| self.busy.contains(k))
    }

    pub fn poll(&mut self) -> Vec<Msg> {
        let mut out = Vec::new();
        while let Ok(m) = self.rx.try_recv() {
            self.busy.remove(&m.kind());
            out.push(m);
        }
        out
    }
}

pub fn err_string(e: anyhow::Error) -> String {
    format!("{e:#}")
}

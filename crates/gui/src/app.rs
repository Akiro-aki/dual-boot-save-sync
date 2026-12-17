//! The SaveSync window.

mod scan_ui;

use crate::jobs::{err_string, Jobs, Kind, Msg};
use crate::theme::{self, ACCENT, CARD_HI, ERR, MUTED, OK, STROKE, TEXT, WARN, WEAK};
use eframe::egui::{self, Align, Color32, Layout, RichText, ScrollArea, TextEdit};
use savesync_core::config::{GithubSettings, Launcher, LocalSettings, Os, SharedConfig, SideEntry};
use savesync_core::detect::{self, HeroicGame, SaveCandidate, SteamGame};
use savesync_core::fsutil::{self, DirStats};
use savesync_core::gitsync::{self, GameConflict, HistoryEntry, RepoStatus, Resolution, SyncReport};
use savesync_core::health::{self, Check, Level};
use savesync_core::link::{self, ConflictChoice, LinkPlan, LinkStatus, LocalState};
use savesync_core::{github, platform, secrets};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    None,
    Add,
    Health,
    Github,
    History,
    Scan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Steam,
    Heroic,
    Folder,
}

#[derive(Default)]
struct AddState {
    name: String,
    name_touched: bool,
    source: Option<Source>,
    steam_idx: Option<usize>,
    heroic_idx: Option<usize>,
    users: Vec<String>,
    user: String,
    subpath: String,
    subpath_touched: bool,
    folder: String,
    folder_touched: bool,
    candidates: Vec<SaveCandidate>,
    choice: Option<ConflictChoice>,
    plan: Option<Result<LinkPlan, String>>,
    dirty: bool,
    /// Set when re-linking a game that's already in the config.
    relink: Option<SideEntry>,
    /// The last "Scan for saves": where it looked and what it found.
    scan: Option<(PathBuf, savesync_core::scan::ScanResult)>,
    scan_key: u64,
    /// Set while a scan runs.
    scan_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Opened from "Find saves for all games", so return there afterwards.
    from_scan: bool,
}

struct Status {
    level: Level,
    text: String,
}

#[derive(Default)]
struct GithubUi {
    repo: String,
    token: String,
    error: Option<String>,
    status: Option<RepoStatus>,
    report: Option<SyncReport>,
    resolutions: BTreeMap<String, Resolution>,
    last_sync: Option<Instant>,
    last_attempt: Option<Instant>,
    /// Why the last sync failed, shown in the panel until one succeeds.
    sync_error: Option<String>,
    started: bool,
    confirm_disconnect: bool,
}

#[derive(Default)]
struct HistoryUi {
    game: String,
    commits: Option<Result<Vec<HistoryEntry>, String>>,
    backups: Vec<PathBuf>,
    confirm: Option<HistoryEntry>,
}

pub struct App {
    settings: LocalSettings,
    config: SharedConfig,
    config_error: Option<String>,
    stats: BTreeMap<String, DirStats>,
    jobs: Jobs,
    steam: Vec<SteamGame>,
    heroic: Vec<HeroicGame>,
    checks: Vec<Check>,
    panel: Panel,
    status: Option<Status>,
    wizard_path: String,
    wizard_error: Option<String>,
    add: AddState,
    gh: GithubUi,
    history: HistoryUi,
    unlink_confirm: Option<(String, bool)>,
    forget_confirm: Option<String>,
    show_about: bool,
    logo: egui::TextureHandle,
    scan_all: scan_ui::ScanAllUi,
    /// Numbers each scan, so a late result of an older one is ignored.
    scan_seq: u64,
}

enum Action {
    OpenPanel(Panel),
    StartAdd,
    Relink(String),
    Unlink(String),
    ConfirmUnlink,
    Forget(String),
    ConfirmForget,
    History(String),
    Restore(String, String),
    ApplyLink,
    Sync,
    Connect,
    Disconnect,
    SaveGithubSettings,
    ChooseRoot,
    SetRoot(PathBuf),
    Refresh,
    Open(PathBuf),
    InstallMenu,
    /// Scan for the game in Add game: its default place, or this folder.
    ScanAdd(Option<PathBuf>),
    CancelScan,
    ScanAll,
    CancelScanAll,
    LinkSelected,
    /// Open a scanned game in Add game, with this find filled in.
    Review(Box<savesync_core::scan::UnlinkedGame>, Option<Box<savesync_core::scan::ScanHit>>),
}

fn status_color(l: Level) -> Color32 {
    match l {
        Level::Ok => OK,
        Level::Info => ACCENT,
        Level::Warn => WARN,
        Level::Error => ERR,
    }
}

fn fmt_unix(secs: i64) -> String {
    fsutil::human_time(std::time::UNIX_EPOCH + Duration::from_secs(secs.max(0) as u64))
}

fn open_path(path: &Path) {
    let program = if cfg!(windows) { "explorer" } else { "xdg-open" };
    let _ = std::process::Command::new(program).arg(path).spawn();
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        let logo = {
            let icon = eframe::icon_data::from_png_bytes(crate::ICON_PNG).expect("bundled icon is a PNG");
            let img = egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
            cc.egui_ctx.load_texture("logo", img, egui::TextureOptions::LINEAR)
        };
        let mut settings = LocalSettings::load().unwrap_or_default();
        if settings.adopt_repo_branch() {
            let _ = settings.save();
        }
        let mut app = Self {
            wizard_path: settings
                .shared_root
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            settings,
            config: SharedConfig::default(),
            config_error: None,
            stats: BTreeMap::new(),
            jobs: Jobs::new(cc.egui_ctx.clone()),
            steam: Vec::new(),
            heroic: Vec::new(),
            checks: Vec::new(),
            panel: Panel::None,
            status: None,
            wizard_error: None,
            add: AddState::default(),
            gh: GithubUi::default(),
            history: HistoryUi::default(),
            unlink_confirm: None,
            forget_confirm: None,
            show_about: false,
            logo,
            scan_all: Default::default(),
            scan_seq: 0,
        };
        app.jobs.spawn(Kind::Detect, || Msg::Detected {
            steam: detect::steam_games(),
            heroic: detect::heroic_games(),
        });
        app.refresh();
        app
    }

    fn root(&self) -> Option<PathBuf> {
        self.settings.existing_shared_root()
    }

    fn set_status(&mut self, level: Level, text: impl Into<String>) {
        self.status = Some(Status {
            level,
            text: text.into(),
        });
    }

    /// Re-reads the config, runs health checks and the git status.
    fn refresh(&mut self) {
        let root = self.root();
        if let Some(root) = &root {
            match SharedConfig::load(root) {
                Ok(c) => {
                    self.stats = c
                        .games
                        .keys()
                        .filter_map(|g| fsutil::dir_stats(&root.join(g)).ok().map(|s| (g.clone(), s)))
                        .collect();
                    self.config = c;
                    self.config_error = None;
                }
                Err(e) => self.config_error = Some(err_string(e)),
            }
        }
        let r = root.clone();
        self.jobs.spawn(Kind::Health, move || Msg::Health(health::run_checks(r.as_deref())));
        self.refresh_git_status();
    }

    fn refresh_git_status(&mut self) {
        if let (Some(root), Some(gh)) = (self.root(), self.settings.github.clone()) {
            self.jobs.spawn(Kind::GitStatus, move || {
                Msg::GitStatus(gitsync::status(&root, &gh.branch).map_err(err_string))
            });
        }
    }

    fn handle_messages(&mut self) {
        for msg in self.jobs.poll() {
            match msg {
                Msg::Detected { steam, heroic } => {
                    self.steam = steam;
                    self.heroic = heroic;
                }
                Msg::Health(c) => self.checks = c,
                Msg::Linked { game, result } => match result {
                    Ok(r) => {
                        let mut text = format!(
                            "{game} is linked ({}).",
                            r.link_kind.map(|k| k.label()).unwrap_or("link")
                        );
                        if !r.backups.is_empty() {
                            text += &format!(" Backup saved in {}.", r.backups[0].display());
                        }
                        self.set_status(Level::Ok, text);
                        let back = self.add.from_scan;
                        self.panel = Panel::None;
                        self.add = AddState::default();
                        self.refresh();
                        if back {
                            self.start_scan_all();
                        }
                    }
                    Err(e) => {
                        self.set_status(Level::Error, format!("Linking {game} failed: {e}"));
                        self.add.dirty = true;
                    }
                },
                Msg::Unlinked { game, result } => {
                    match result {
                        Ok(r) => {
                            let mut text = if r.removed_link {
                                format!("Unlinked {game} on {}.", Os::current().label())
                            } else {
                                format!("{game} had no link here; marked as unlinked.")
                            };
                            if r.copied_back {
                                text += " A copy of the saves was left in place.";
                            }
                            self.set_status(Level::Ok, text);
                        }
                        Err(e) => self.set_status(Level::Error, format!("Unlinking {game} failed: {e}")),
                    }
                    self.refresh();
                }
                Msg::Synced { auto, result } => {
                    self.gh.last_sync = Some(Instant::now());
                    self.gh.sync_error = result.as_ref().err().cloned();
                    match result {
                        Ok(r) => {
                            let level = if r.needs_resolution() { Level::Warn } else { Level::Ok };
                            if r.needs_resolution() {
                                self.panel = Panel::Github;
                                for c in &r.conflicts {
                                    self.gh.resolutions.entry(c.game.clone()).or_insert(Resolution::KeepLocal);
                                }
                            } else {
                                self.gh.resolutions.clear();
                            }
                            if !auto || r.needs_resolution() || !r.pulled_games.is_empty() {
                                self.set_status(level, format!("GitHub: {}", r.summary()));
                            }
                            self.gh.report = Some(r);
                        }
                        Err(e) => self.set_status(Level::Error, format!("GitHub sync failed: {e}")),
                    }
                    self.refresh();
                }
                Msg::Connected(result) => match result {
                    Ok((info, store)) => {
                        let mut gh = GithubSettings::new(&info.full_name);
                        gh.branch = info.default_branch.clone();
                        if let Some(old) = &self.settings.github {
                            gh.sync_on_start = old.sync_on_start;
                            gh.interval_minutes = old.interval_minutes;
                        }
                        self.settings.github = Some(gh);
                        // A repository already in the shared folder wins.
                        self.settings.adopt_repo_branch();
                        self.gh.sync_error = None;
                        self.save_settings();
                        self.gh.token.clear();
                        self.gh.error = None;
                        self.set_status(
                            Level::Ok,
                            format!("Connected to {} (private). Token kept in {}.", info.full_name, store.describe()),
                        );
                        self.refresh_git_status();
                    }
                    Err(e) => self.gh.error = Some(e),
                },
                Msg::GitStatus(r) => self.gh.status = r.ok(),
                Msg::Scanned { key, dir, result } => self.on_scanned(key, dir, result),
                Msg::ScannedAll(r) => self.on_scanned_all(r),
                Msg::LinkedMany(results) => self.on_linked_many(results),
                Msg::History { game, result } => {
                    if self.history.game == game {
                        self.history.commits = Some(result);
                    }
                }
                Msg::Restored { game, result } => {
                    match result {
                        Ok(b) => self.set_status(
                            Level::Ok,
                            format!(
                                "Restored {game}.{} Sync to upload it.",
                                b.map(|b| format!(" The previous saves are in {}.", b.display())).unwrap_or_default()
                            ),
                        ),
                        Err(e) => self.set_status(Level::Error, format!("Restore failed: {e}")),
                    }
                    self.refresh();
                }
            }
        }
    }

    fn save_settings(&mut self) {
        if let Err(e) = self.settings.save() {
            self.set_status(Level::Error, format!("Couldn't save settings: {e:#}"));
        }
    }

    fn auto_sync(&mut self, ctx: &egui::Context) {
        let (Some(root), Some(gh)) = (self.root(), self.settings.github.clone()) else { return };
        let due = if !self.gh.started {
            self.gh.started = true;
            gh.sync_on_start
        } else if gh.interval_minutes > 0 {
            ctx.request_repaint_after(Duration::from_secs(30));
            self.gh
                .last_sync
                .map_or(true, |t| t.elapsed() >= Duration::from_secs(gh.interval_minutes as u64 * 60))
        } else {
            false
        };
        let waiting = self.gh.report.as_ref().is_some_and(|r| r.needs_resolution());
        let recently_tried = self.gh.last_attempt.is_some_and(|t| t.elapsed() < Duration::from_secs(60));
        if !due || waiting || recently_tried || self.jobs.writing() {
            return;
        }
        self.gh.last_attempt = Some(Instant::now());
        // Don't sync under a running game; try again in a minute.
        if health::processes_using(&root).is_empty() {
            self.start_sync(true);
        }
    }

    fn start_sync(&mut self, auto: bool) {
        let (Some(root), Some(gh)) = (self.root(), self.settings.github.clone()) else { return };
        if !auto {
            if self.jobs.is_busy(Kind::Link) || self.jobs.is_busy(Kind::Restore) {
                self.set_status(Level::Warn, "Wait for the current change to finish, then sync.");
                return;
            }
            let busy = health::processes_using(&root);
            if !busy.is_empty() {
                self.set_status(Level::Warn, format!("Close {} before syncing.", busy.join(", ")));
                return;
            }
        }
        let Some((token, _)) = secrets::load_token() else {
            self.set_status(Level::Error, "No GitHub token saved. Connect again in GitHub backup.");
            self.panel = Panel::Github;
            return;
        };
        let resolutions = self.gh.resolutions.clone();
        self.jobs.spawn(Kind::Sync, move || Msg::Synced {
            auto,
            result: gitsync::sync(&gitsync::SyncRequest {
                root,
                remote_url: gh.remote_url(),
                branch: gh.branch,
                token: Some(token),
                resolutions,
                github_repo: Some(gh.repo.clone()),
            })
            .map_err(err_string),
        });
    }

    fn do_action(&mut self, action: Action) {
        match action {
            Action::OpenPanel(p) => {
                self.panel = if self.panel == p { Panel::None } else { p };
                if p == Panel::Github {
                    self.refresh_git_status();
                }
            }
            Action::StartAdd => {
                self.add = AddState {
                    dirty: true,
                    source: Some(if cfg!(windows) { Source::Folder } else { Source::Steam }),
                    ..Default::default()
                };
                self.panel = Panel::Add;
            }
            Action::Relink(game) => {
                let side = self.config.games.get(&game).and_then(|g| g.side(Os::current())).cloned();
                let fresh = side.as_ref().map_or(true, |s| s.path.is_empty());
                self.add = AddState {
                    name: game.clone(),
                    name_touched: true,
                    source: Some(if fresh && cfg!(not(windows)) { Source::Steam } else { Source::Folder }),
                    folder: side.as_ref().map(|s| s.path.clone()).unwrap_or_default(),
                    folder_touched: side.is_some(),
                    relink: Some(side.unwrap_or_default()),
                    dirty: true,
                    ..Default::default()
                };
                if self.add.folder.is_empty() {
                    if let Some(p) = platform::default_windows_save_path(&game) {
                        self.add.folder = p.display().to_string();
                    }
                }
                self.panel = Panel::Add;
            }
            Action::Unlink(game) => self.unlink_confirm = Some((game, true)),
            Action::ConfirmUnlink => {
                if let (Some((game, copy_back)), Some(root)) = (self.unlink_confirm.take(), self.root()) {
                    self.jobs.spawn(Kind::Link, move || Msg::Unlinked {
                        result: link::unlink_game(&root, &game, Os::current(), copy_back).map_err(err_string),
                        game,
                    });
                }
            }
            Action::Forget(game) => self.forget_confirm = Some(game),
            Action::ConfirmForget => {
                if let (Some(game), Some(root)) = (self.forget_confirm.take(), self.root()) {
                    match link::forget_game(&root, &game) {
                        Ok(()) => self.set_status(Level::Ok, format!("Removed {game} from the list. Its saves are still in the shared folder.")),
                        Err(e) => self.set_status(Level::Error, format!("{e:#}")),
                    }
                    self.refresh();
                }
            }
            Action::History(game) => {
                let Some(root) = self.root() else { return };
                self.history = HistoryUi {
                    game: game.clone(),
                    backups: fsutil::list_backups(&root, &game),
                    ..Default::default()
                };
                self.panel = Panel::History;
                let g = game.clone();
                self.jobs.spawn(Kind::History, move || Msg::History {
                    result: gitsync::game_history(&root, &g, 50).map_err(err_string),
                    game: g,
                });
            }
            Action::Restore(game, commit) => {
                let Some(root) = self.root() else { return };
                self.history.confirm = None;
                self.jobs.spawn(Kind::Restore, move || Msg::Restored {
                    result: gitsync::restore_game(&root, &game, &commit).map_err(err_string),
                    game,
                });
            }
            Action::ApplyLink => self.apply_link(),
            Action::Sync => self.start_sync(false),
            Action::Connect => {
                let repo = match github::parse_repo(&self.gh.repo) {
                    Ok(r) => r,
                    Err(e) => {
                        self.gh.error = Some(format!("{e:#}"));
                        return;
                    }
                };
                let token = self.gh.token.trim().to_string();
                if token.is_empty() {
                    self.gh.error = Some("Paste a token first.".into());
                    return;
                }
                self.gh.error = None;
                self.jobs.spawn(Kind::Connect, move || {
                    Msg::Connected(
                        github::verify_backup_repo(&repo, &token)
                            .and_then(|info| Ok((info, secrets::save_token(&token)?)))
                            .map_err(err_string),
                    )
                });
            }
            Action::Disconnect => {
                let _ = secrets::delete_token();
                self.settings.github = None;
                self.save_settings();
                self.gh = GithubUi {
                    started: true,
                    ..Default::default()
                };
                self.set_status(Level::Ok, "GitHub backup turned off. The token was deleted; the history in the shared folder is kept.");
            }
            Action::SaveGithubSettings => self.save_settings(),
            Action::ChooseRoot => {
                if let Some(p) = rfd::FileDialog::new().set_title("Choose the shared saves folder").pick_folder() {
                    self.wizard_path = p.display().to_string();
                }
            }
            Action::SetRoot(p) => {
                if !p.is_dir() {
                    // Only the last folder is created: if the drive isn't
                    // mounted, its parent is missing and nothing is made.
                    if let Err(e) = std::fs::create_dir(&p) {
                        self.wizard_error = Some(format!("Couldn't create {}: {e}", p.display()));
                        return;
                    }
                }
                let p = std::path::absolute(&p).unwrap_or(p);
                self.settings.shared_root = Some(p);
                self.wizard_error = None;
                self.save_settings();
                self.refresh();
            }
            Action::Refresh => {
                self.refresh();
                self.jobs.spawn(Kind::Detect, || Msg::Detected {
                    steam: detect::steam_games(),
                    heroic: detect::heroic_games(),
                });
            }
            Action::Open(p) => open_path(&p),
            Action::ScanAdd(dir) => self.start_add_scan(dir),
            Action::CancelScan => {
                if let Some(c) = self.add.scan_cancel.take() {
                    c.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Action::ScanAll => self.start_scan_all(),
            Action::CancelScanAll => {
                if let Some(c) = self.scan_all.cancel.take() {
                    c.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Action::LinkSelected => self.link_selected(),
            Action::Review(game, hit) => self.review_game(*game, hit.map(|h| *h)),
            Action::InstallMenu => {
                if let Some(img) = platform::appimage_path() {
                    match platform::install_desktop_entry(&img, crate::ICON_PNG) {
                        Ok(p) => self.set_status(Level::Ok, format!("Added to the app menu ({}).", p.display())),
                        Err(e) => self.set_status(Level::Error, format!("Couldn't add to the menu: {e}")),
                    }
                }
            }
        }
    }

    // ----- adding / re-linking a game ---------------------------------

    fn add_local_path(&self) -> Option<PathBuf> {
        let a = &self.add;
        match a.source? {
            Source::Folder => (!a.folder.trim().is_empty()).then(|| PathBuf::from(a.folder.trim())),
            Source::Steam | Source::Heroic => {
                let prefix = self.add_prefix()?;
                let user = if a.user.is_empty() { "steamuser" } else { &a.user };
                Some(detect::prefix_user_dir(&prefix, user).join(a.subpath.trim()))
            }
        }
    }

    fn add_prefix(&self) -> Option<PathBuf> {
        match self.add.source? {
            Source::Steam => self.add.steam_idx.and_then(|i| self.steam.get(i)).map(|g| g.prefix.clone()),
            Source::Heroic => self.add.heroic_idx.and_then(|i| self.heroic.get(i)).map(|g| g.prefix.clone()),
            Source::Folder => None,
        }
    }

    /// Updates users, suggestions and the preview after an input changed.
    fn recompute_add(&mut self) {
        if !self.add.dirty {
            return;
        }
        self.add.dirty = false;
        let name = self.add.name.trim().to_string();

        // Suggestions for where the saves are.
        let user_dir = match self.add.source {
            Some(Source::Steam) | Some(Source::Heroic) => self.add_prefix().map(|p| {
                self.add.users = detect::prefix_users(&p);
                if self.add.user.is_empty() || !self.add.users.contains(&self.add.user) {
                    self.add.user = self.add.users.first().cloned().unwrap_or_else(|| "steamuser".into());
                }
                detect::prefix_user_dir(&p, &self.add.user)
            }),
            Some(Source::Folder) => platform::user_dir(),
            None => None,
        };
        self.add.candidates = user_dir.map(|d| detect::save_candidates(&d, &name)).unwrap_or_default();
        if !self.add.subpath_touched {
            self.add.subpath = self
                .add
                .candidates
                .iter()
                .find(|c| c.matches_name)
                .map(|c| c.relative.clone())
                .unwrap_or_else(|| format!("AppData/Roaming/{name}"));
        }
        if self.add.source == Some(Source::Folder) && !self.add.folder_touched {
            if let Some(c) = self.add.candidates.iter().find(|c| c.matches_name) {
                self.add.folder = c.path.display().to_string();
            } else if let Some(p) = platform::default_windows_save_path(&name) {
                self.add.folder = p.display().to_string();
            }
        }

        self.add.plan = match (self.root(), self.add_local_path()) {
            (Some(root), Some(local)) if !name.is_empty() => {
                Some(link::plan_link(&root, &name, &local, self.add.choice).map_err(err_string))
            }
            _ => None,
        };
    }

    fn apply_link(&mut self) {
        let Some(Ok(plan)) = self.add.plan.clone() else { return };
        let busy = health::processes_using(&plan.shared_path);
        if !busy.is_empty() {
            self.set_status(Level::Warn, format!("Close {} first; it has files open in the shared folder.", busy.join(", ")));
            return;
        }
        let mut side = self.add.relink.clone().unwrap_or_default();
        side.path = plan.local_path.display().to_string();
        match self.add.source {
            Some(Source::Steam) => {
                side.launcher = Some(Launcher::Steam);
                side.steam_appid = self.add.steam_idx.and_then(|i| self.steam.get(i)).map(|g| g.appid.clone());
            }
            Some(Source::Heroic) => {
                side.launcher = Some(Launcher::Heroic);
                side.heroic_app = self.add.heroic_idx.and_then(|i| self.heroic.get(i)).map(|g| g.app_name.clone());
            }
            _ if side.launcher.is_none() => {
                side.launcher = Some(if cfg!(windows) { Launcher::Native } else { Launcher::Custom });
            }
            _ => {}
        }
        let game = plan.game.clone();
        self.jobs.spawn(Kind::Link, move || {
            let result = link::apply_link(&plan)
                .and_then(|r| {
                    link::record_link(&plan.shared_root, &plan.game, Os::current(), side)?;
                    Ok(r)
                })
                .map_err(err_string);
            Msg::Linked { game, result }
        });
    }

    // ----- drawing ------------------------------------------------------

    fn ui_wizard(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.add_space(ui.available_height() * 0.12);
        ui.vertical_centered(|ui| {
            ui.set_max_width(580.0);
            ui.add(egui::Image::new(&self.logo).max_width(84.0));
            ui.add_space(6.0);
            ui.label(RichText::new("Welcome to SaveSync").size(26.0).strong().color(TEXT));
            ui.label(
                RichText::new("Play on Windows, reboot into Linux, and your progress is already there.")
                    .color(WEAK),
            );
            ui.add_space(18.0);
            theme::card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    theme::section_title(ui, "Step 1 · Shared saves folder");
                    ui.label(
                        "Pick a folder on a drive that both Windows and Linux can write to (NTFS or exFAT). \
                         Each game's saves will live there, and both systems will link to them.",
                    );
                    ui.horizontal(|ui| {
                        let w = ui.available_width() - 104.0;
                        ui.add(
                            TextEdit::singleline(&mut self.wizard_path)
                                .desired_width(w)
                                .hint_text(if cfg!(windows) { r"D:\GameSaves" } else { "/mnt/shared/GameSaves" }),
                        );
                        if ui.button("Browse…").clicked() {
                            actions.push(Action::ChooseRoot);
                        }
                    });
                    if let Some(e) = &self.wizard_error {
                        ui.colored_label(ERR, e);
                    }
                    if let Some(old) = self.settings.shared_root.as_ref().filter(|p| !p.is_dir()) {
                        ui.colored_label(
                            WARN,
                            format!("{} isn't there. Is the shared drive mounted?", old.display()),
                        );
                    }
                    let p = PathBuf::from(self.wizard_path.trim());
                    let label = if !self.wizard_path.trim().is_empty() && !p.exists() {
                        "Create folder and continue"
                    } else {
                        "Continue"
                    };
                    ui.add_space(4.0);
                    if ui
                        .add_enabled(!self.wizard_path.trim().is_empty(), theme::primary(label))
                        .clicked()
                    {
                        actions.push(Action::SetRoot(p));
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Tip: on Windows, turn off Fast Startup first, or Linux will only be able to read the drive.",
                        )
                        .small()
                        .color(WEAK),
                    );
                });
            });
        });
    }

    fn ui_top_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.add(egui::Image::new(&self.logo).max_width(26.0));
            ui.label(RichText::new("SaveSync").size(18.0).strong().color(TEXT));
            theme::chip(ui, Os::current().label(), ACCENT);
            if let Some(root) = self.root() {
                let r = ui
                    .add(egui::Label::new(RichText::new(root.display().to_string()).color(WEAK).small()).sense(egui::Sense::click()))
                    .on_hover_text("Open the shared folder");
                if r.clicked() {
                    actions.push(Action::Open(root));
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button("☰", |ui| {
                    if ui.button("Find saves for all games…").clicked() {
                        actions.push(Action::ScanAll);
                    }
                    if ui.button("Refresh").clicked() {
                        actions.push(Action::Refresh);
                    }
                    if let Some(root) = self.root() {
                        if ui.button("Open shared folder").clicked() {
                            actions.push(Action::Open(root));
                        }
                    }
                    if ui.button("Change shared folder…").clicked() {
                        self.settings.shared_root = None;
                    }
                    if platform::appimage_path().is_some() && ui.button("Add to app menu").clicked() {
                        actions.push(Action::InstallMenu);
                    }
                    if ui.button("About").clicked() {
                        self.show_about = true;
                    }
                });

                // GitHub
                if self.settings.github.is_some() {
                    if self.jobs.is_busy(Kind::Sync) {
                        ui.add_enabled(false, egui::Button::new("Syncing…"));
                        ui.spinner();
                    } else if ui.add(theme::primary("⟳ Sync")).on_hover_text("Back up to GitHub and get changes").clicked() {
                        actions.push(Action::Sync);
                    }
                    let pending = self.gh.status.as_ref().map(|s| s.local_changes + s.ahead).unwrap_or(0);
                    let label = if pending > 0 { format!("GitHub · {pending} pending") } else { "GitHub".into() };
                    if ui.selectable_label(self.panel == Panel::Github, label).clicked() {
                        actions.push(Action::OpenPanel(Panel::Github));
                    }
                } else if ui.selectable_label(self.panel == Panel::Github, "GitHub backup…").clicked() {
                    actions.push(Action::OpenPanel(Panel::Github));
                }

                // Health
                let worst = health::worst(&self.checks);
                let problems = self.checks.iter().filter(|c| c.level >= Level::Warn).count();
                let (text, color) = match worst {
                    _ if self.jobs.is_busy(Kind::Health) && self.checks.is_empty() => ("Checking…".to_string(), MUTED),
                    Level::Error => (format!("✖ {problems} problem{}", if problems == 1 { "" } else { "s" }), ERR),
                    Level::Warn => (format!("⚠ {problems} warning{}", if problems == 1 { "" } else { "s" }), WARN),
                    _ => ("✔ Healthy".to_string(), OK),
                };
                if ui
                    .selectable_label(self.panel == Panel::Health, RichText::new(text).color(color))
                    .clicked()
                {
                    actions.push(Action::OpenPanel(Panel::Health));
                }
            });
        });
    }

    fn ui_games(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let root = self.root().unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Games").size(20.0).strong().color(TEXT));
            ui.label(RichText::new(format!("{}", self.config.games.len())).color(WEAK));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(theme::primary("+ Add game")).clicked() {
                    actions.push(Action::StartAdd);
                }
            });
        });
        if let Some(e) = &self.config_error {
            ui.colored_label(ERR, format!("sync_config.json can't be read: {e}"));
        }
        if !self.config.ignored.is_empty() {
            let names: Vec<&str> = self.config.ignored.keys().map(String::as_str).collect();
            ui.colored_label(
                WARN,
                format!(
                    "sync_config.json lists games whose names can't be used as folder names, so they're hidden: {}",
                    names.join(", ")
                ),
            );
        }
        ui.add_space(4.0);

        if self.config.games.is_empty() {
            theme::card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
                    ui.label(RichText::new("No games yet").size(17.0).strong());
                    ui.label(RichText::new(
                        "Add a game here, then add it with the same name on the other OS. \
                         On Linux, start the game once through Steam or Heroic first so its prefix exists.",
                    ).color(WEAK));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        // Centre the two buttons together.
                        ui.add_space((ui.available_width() - 330.0).max(0.0) / 2.0);
                        if ui.add(theme::primary("+ Add your first game")).clicked() {
                            actions.push(Action::StartAdd);
                        }
                        if ui.button("🔍 Find saves automatically").clicked() {
                            actions.push(Action::ScanAll);
                        }
                    });
                    ui.add_space(20.0);
                });
            });
            return;
        }

        let here = Os::current();
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (name, entry) in &self.config.games {
                let status = link::link_status(&root, name, entry.side(here));
                theme::card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // Line 1: name, then the actions on the right.
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.menu_button("…", |ui| {
                                if ui.button("Open saves folder").clicked() {
                                    actions.push(Action::Open(root.join(name)));
                                }
                                if ui.button("History and backups").clicked() {
                                    actions.push(Action::History(name.clone()));
                                }
                                if entry.is_linked(here) && ui.button(format!("Unlink on {}", here.label())).clicked() {
                                    actions.push(Action::Unlink(name.clone()));
                                }
                                if ui.button("Remove from list").clicked() {
                                    actions.push(Action::Forget(name.clone()));
                                }
                            });
                            let btn = match status {
                                LinkStatus::Ok => "Re-link",
                                LinkStatus::NotSetUp | LinkStatus::Unlinked => "Link here",
                                _ => "Repair",
                            };
                            let b = if matches!(status, LinkStatus::Missing | LinkStatus::WrongTarget(_)) {
                                theme::primary(btn)
                            } else {
                                egui::Button::new(btn)
                            };
                            if ui.add_enabled(!self.jobs.writing(), b).clicked() {
                                actions.push(Action::Relink(name.clone()));
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(egui::Label::new(RichText::new(name).size(16.0).strong().color(TEXT)).truncate());
                            });
                        });
                    });
                    // Line 2: where it's linked, and how big the saves are.
                    ui.horizontal_wrapped(|ui| {
                        let (t, c) = match &status {
                            LinkStatus::Ok => ("linked", OK),
                            LinkStatus::NotSetUp => ("not set up", MUTED),
                            LinkStatus::Unlinked => ("unlinked", MUTED),
                            LinkStatus::Missing => ("link missing", ERR),
                            LinkStatus::WrongTarget(_) => ("wrong target", WARN),
                        };
                        let r = theme::chip(ui, &format!("{} {t}", here.label()), c);
                        if let Some(s) = entry.side(here) {
                            r.on_hover_text(&s.path);
                        }
                        let other = here.other();
                        let (t, c) = match entry.side(other) {
                            Some(s) if s.linked => ("linked", OK),
                            Some(_) => ("unlinked", MUTED),
                            None => ("not set up", MUTED),
                        };
                        let r = theme::chip(ui, &format!("{} {t}", other.label()), c);
                        if let Some(s) = entry.side(other) {
                            r.on_hover_text(&s.path);
                        }
                        let detail = match self.stats.get(name) {
                            Some(s) if s.files > 0 => format!(
                                "{} files · {} · updated {}",
                                s.files,
                                fsutil::human_bytes(s.bytes),
                                s.newest.map(fsutil::human_time).unwrap_or_else(|| "?".into())
                            ),
                            _ => "No saves yet".into(),
                        };
                        ui.label(RichText::new(detail).small().color(WEAK));
                    });
                });
                ui.add_space(2.0);
            }
        });
    }

    fn ui_add(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let relinking = self.add.relink.is_some();
        ui.horizontal(|ui| {
            ui.label(RichText::new(if relinking { "Link saves" } else { "Add a game" }).size(19.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !relinking && ui.small_button("Scan for all games…").clicked() {
                    actions.push(Action::ScanAll);
                }
            });
        });
        ui.add_space(4.0);
        let mut changed = false;

        theme::section_title(ui, "Game name");
        let r = ui.add_enabled(
            !relinking,
            TextEdit::singleline(&mut self.add.name)
                .hint_text("Same name on Windows and Linux, e.g. Balatro")
                .desired_width(f32::INFINITY),
        );
        if r.changed() {
            self.add.name_touched = true;
            changed = true;
        }
        let other_names: Vec<String> = self
            .config
            .games
            .keys()
            .filter(|g| !relinking && g.to_lowercase().contains(&self.add.name.to_lowercase()) && **g != self.add.name)
            .take(4)
            .cloned()
            .collect();
        if !self.add.name.is_empty() && !other_names.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Already in the list:").small().color(WEAK));
                for g in other_names {
                    if ui.small_button(&g).clicked() {
                        self.add.name = g;
                        changed = true;
                    }
                }
            });
        }

        ui.add_space(6.0);
        theme::section_title(ui, "Where are the saves?");
        ui.horizontal(|ui| {
            if cfg!(not(windows)) {
                changed |= ui.selectable_value(&mut self.add.source, Some(Source::Steam), "Steam").changed();
                changed |= ui.selectable_value(&mut self.add.source, Some(Source::Heroic), "Heroic").changed();
            }
            changed |= ui
                .selectable_value(&mut self.add.source, Some(Source::Folder), if cfg!(windows) { "Folder" } else { "Custom folder" })
                .changed();
        });

        match self.add.source {
            Some(Source::Steam) => {
                let selected = self.add.steam_idx.and_then(|i| self.steam.get(i)).map(|g| g.name.clone());
                egui::ComboBox::from_id_salt("steam")
                    .width(ui.available_width())
                    .selected_text(selected.unwrap_or_else(|| {
                        if self.steam.is_empty() { "No Steam games found".into() } else { "Choose a game…".into() }
                    }))
                    .show_ui(ui, |ui| {
                        for (i, g) in self.steam.iter().enumerate() {
                            let label = if g.prefix_exists {
                                format!("{}  ({})", g.name, g.appid)
                            } else {
                                format!("{}  ({}) · no prefix yet", g.name, g.appid)
                            };
                            if ui.selectable_label(self.add.steam_idx == Some(i), label).clicked() {
                                self.add.steam_idx = Some(i);
                                if !self.add.name_touched && !relinking {
                                    self.add.name = detect::clean_name(&g.name);
                                }
                                self.add.subpath_touched = false;
                                changed = true;
                            }
                        }
                    });
                self.ui_prefix_details(ui, &mut changed);
                self.ui_add_scan(ui, &mut changed, actions);
            }
            Some(Source::Heroic) => {
                let selected = self.add.heroic_idx.and_then(|i| self.heroic.get(i)).map(|g| g.title.clone());
                egui::ComboBox::from_id_salt("heroic")
                    .width(ui.available_width())
                    .selected_text(selected.unwrap_or_else(|| {
                        if self.heroic.is_empty() { "No Heroic games found".into() } else { "Choose a game…".into() }
                    }))
                    .show_ui(ui, |ui| {
                        for (i, g) in self.heroic.iter().enumerate() {
                            if ui.selectable_label(self.add.heroic_idx == Some(i), &g.title).clicked() {
                                self.add.heroic_idx = Some(i);
                                if !self.add.name_touched && !relinking {
                                    self.add.name = detect::clean_name(&g.title);
                                }
                                self.add.subpath_touched = false;
                                changed = true;
                            }
                        }
                    });
                self.ui_prefix_details(ui, &mut changed);
                self.ui_add_scan(ui, &mut changed, actions);
            }
            Some(Source::Folder) => {
                ui.horizontal(|ui| {
                    let w = ui.available_width() - 104.0;
                    if ui.add(TextEdit::singleline(&mut self.add.folder).desired_width(w).hint_text("The game's save folder")).changed() {
                        self.add.folder_touched = true;
                        changed = true;
                    }
                    if ui.button("Browse…").clicked() {
                        if let Some(p) = rfd::FileDialog::new().set_title("Choose the game's save folder").pick_folder() {
                            self.add.folder = p.display().to_string();
                            self.add.folder_touched = true;
                            changed = true;
                        }
                    }
                });
                let picks: Vec<SaveCandidate> = self.add.candidates.iter().filter(|c| c.matches_name).take(5).cloned().collect();
                if !picks.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Found:").small().color(WEAK));
                        for c in picks {
                            if ui.small_button(&c.relative).clicked() {
                                self.add.folder = c.path.display().to_string();
                                self.add.folder_touched = true;
                                changed = true;
                            }
                        }
                    });
                }
                if cfg!(windows) {
                    ui.label(RichText::new("Usually in %APPDATA%, %LOCALAPPDATA%, Documents\\My Games or Saved Games.").small().color(WEAK));
                }
                self.ui_add_scan(ui, &mut changed, actions);
            }
            None => {}
        }

        if changed {
            self.add.choice = None;
            self.add.dirty = true;
        }
        self.recompute_add();

        ui.add_space(8.0);
        self.ui_plan(ui, actions);
    }

    fn ui_prefix_details(&mut self, ui: &mut egui::Ui, changed: &mut bool) {
        let Some(prefix) = self.add_prefix() else { return };
        if detect::prefix_drive_c(&prefix).is_none() {
            ui.colored_label(WARN, "This game has no Wine/Proton prefix yet. Start it once, close it, then come back.");
        }
        if self.add.users.len() > 1 {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Wine user").color(WEAK));
                egui::ComboBox::from_id_salt("wineuser").selected_text(&self.add.user).show_ui(ui, |ui| {
                    for u in self.add.users.clone() {
                        if ui.selectable_value(&mut self.add.user, u.clone(), &u).changed() {
                            self.add.subpath_touched = false;
                            *changed = true;
                        }
                    }
                });
            });
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Save folder").color(WEAK));
            let r = ui.add(TextEdit::singleline(&mut self.add.subpath).desired_width(ui.available_width() - 40.0));
            if r.changed() {
                self.add.subpath_touched = true;
                *changed = true;
            }
            let cands = self.add.candidates.clone();
            ui.menu_button("▾", |ui| {
                ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    if cands.is_empty() {
                        ui.label("No folders found in this prefix yet.");
                    }
                    for c in cands {
                        let t = if c.matches_name { RichText::new(&c.relative).color(OK) } else { RichText::new(&c.relative) };
                        if ui.button(t).clicked() {
                            self.add.subpath = c.relative.clone();
                            self.add.subpath_touched = true;
                            *changed = true;
                            ui.close();
                        }
                    }
                });
            })
            .response
            .on_hover_text("Folders in this prefix that may hold saves");
        });
        ui.label(
            RichText::new("Relative to the prefix's user folder. Most games use AppData/Roaming or AppData/Local.")
                .small()
                .color(WEAK),
        );
    }

    fn ui_plan(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let Some(plan) = &self.add.plan else {
            ui.label(RichText::new("Fill in the name and the save folder to see what will happen.").color(WEAK));
            return;
        };
        let plan = match plan {
            Ok(p) => p.clone(),
            Err(e) => {
                ui.colored_label(ERR, e);
                return;
            }
        };
        theme::section_title(ui, "Preview");
        egui::Frame::new()
            .fill(CARD_HI)
            .stroke(egui::Stroke::new(1.0, STROKE))
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let describe = |s: Option<DirStats>| match s {
                    Some(s) => format!(
                        "{} files, {}, newest {}",
                        s.files,
                        fsutil::human_bytes(s.bytes),
                        s.newest.map(fsutil::human_time).unwrap_or_else(|| "?".into())
                    ),
                    None => "empty".into(),
                };
                let here = match &plan.local_state {
                    LocalState::Missing => "not there yet".to_string(),
                    LocalState::EmptyDir => "empty".to_string(),
                    LocalState::HasData(s) => describe(Some(*s)),
                    LocalState::LinkedToShared => "already linked".to_string(),
                    LocalState::LinkedElsewhere(_) => "a link to somewhere else".to_string(),
                    LocalState::NotADirectory => "a file".to_string(),
                };
                egui::Grid::new("plan").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                    ui.label(RichText::new("This computer").color(WEAK));
                    ui.label(here);
                    ui.end_row();
                    ui.label(RichText::new("Shared folder").color(WEAK));
                    ui.label(describe(plan.shared_stats));
                    ui.end_row();
                });
                ui.label(RichText::new(plan.local_path.display().to_string()).small().color(MUTED));
                for w in &plan.warnings {
                    ui.colored_label(WARN, format!("⚠ {w}"));
                }
            });

        if plan.conflict {
            ui.add_space(4.0);
            ui.colored_label(WARN, "Both copies have saves. Which one has your real progress?");
            let newer_local = plan.local_stats().and_then(|s| s.newest) > plan.shared_stats.and_then(|s| s.newest);
            let mut choice = self.add.choice;
            ui.radio_value(
                &mut choice,
                Some(ConflictChoice::KeepShared),
                format!("Keep the shared copy{}", if newer_local { "" } else { "  (newer)" }),
            );
            ui.radio_value(
                &mut choice,
                Some(ConflictChoice::KeepLocal),
                format!("Keep this computer's copy{}", if newer_local { "  (newer)" } else { "" }),
            );
            ui.label(RichText::new("The other copy is backed up to .backups in the shared folder first.").small().color(WEAK));
            if choice != self.add.choice {
                self.add.choice = choice;
                self.add.dirty = true;
            }
        }

        if !plan.steps.is_empty() {
            ui.add_space(4.0);
            theme::section_title(ui, "Steps");
            for s in &plan.steps {
                ui.label(RichText::new(format!("•  {s}")).small());
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let busy = self.jobs.is_busy(Kind::Link);
            if ui
                .add_enabled(plan.ready() && !busy, theme::primary(if busy { "Working…" } else { "Link saves" }))
                .clicked()
            {
                actions.push(Action::ApplyLink);
            }
            if busy {
                ui.spinner();
            }
            if ui.button("Cancel").clicked() {
                actions.push(Action::OpenPanel(Panel::Add));
            }
        });
    }

    fn ui_health(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Health").size(19.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.jobs.is_busy(Kind::Health) {
                    ui.spinner();
                } else if ui.button("Check again").clicked() {
                    actions.push(Action::Refresh);
                }
            });
        });
        ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
            let mut checks = self.checks.clone();
            checks.sort_by(|a, b| b.level.cmp(&a.level));
            for c in checks {
                let (icon, color) = match c.level {
                    Level::Ok => ("✔", OK),
                    Level::Info => ("ℹ", ACCENT),
                    Level::Warn => ("⚠", WARN),
                    Level::Error => ("✖", ERR),
                };
                theme::card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon).color(color).size(16.0));
                        ui.label(RichText::new(&c.title).strong());
                    });
                    ui.label(RichText::new(&c.detail).color(WEAK));
                    if let Some(h) = &c.hint {
                        ui.label(RichText::new(format!("Fix: {h}")).small());
                    }
                });
            }
        });
    }

    fn ui_github(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.label(RichText::new("GitHub backup").size(19.0).strong());
        ui.label(
            RichText::new(
                "Keeps a history of your saves in a private GitHub repository, so they survive a dead drive and \
                 can move to another PC.",
            )
            .color(WEAK),
        );
        ui.add_space(6.0);

        let Some(mut gh) = self.settings.github.clone() else {
            theme::section_title(ui, "1 · Make an empty private repository");
            ui.hyperlink_to("Create a repository on GitHub ↗", github::NEW_REPO_URL);
            ui.add_space(4.0);
            theme::section_title(ui, "2 · Make a token for it");
            ui.hyperlink_to("Create a fine-grained token ↗", github::TOKEN_HELP_URL);
            ui.label(
                RichText::new("Give it access to only that repository, with Contents: Read and write.").small().color(WEAK),
            );
            ui.add_space(4.0);
            theme::section_title(ui, "3 · Connect");
            ui.add(TextEdit::singleline(&mut self.gh.repo).hint_text("owner/repository").desired_width(f32::INFINITY));
            ui.add(
                TextEdit::singleline(&mut self.gh.token)
                    .password(true)
                    .hint_text("github_pat_…")
                    .desired_width(f32::INFINITY),
            );
            if let Some(e) = &self.gh.error {
                ui.colored_label(ERR, e);
            }
            ui.horizontal(|ui| {
                let busy = self.jobs.is_busy(Kind::Connect);
                if ui.add_enabled(!busy, theme::primary("Connect")).clicked() {
                    actions.push(Action::Connect);
                }
                if busy {
                    ui.spinner();
                    ui.label("Checking the repository…");
                }
            });
            ui.label(
                RichText::new("The token is stored in your system keychain, never in the shared folder.")
                    .small()
                    .color(WEAK),
            );
            return;
        };

        theme::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&gh.repo).strong());
                theme::chip(ui, "private", OK);
            });
            match &self.gh.status {
                Some(st) if st.is_repo => {
                    if let Some((msg, t)) = &st.last_commit {
                        ui.label(RichText::new(format!("Last version: {msg} · {}", fmt_unix(*t))).small().color(WEAK));
                    }
                    let pending = if st.local_changes == 0 && st.ahead == 0 {
                        "Nothing waiting to upload.".to_string()
                    } else {
                        format!("{} changed files, {} versions not uploaded yet.", st.local_changes, st.ahead)
                    };
                    ui.label(RichText::new(pending).small().color(WEAK));
                }
                _ => {
                    ui.label(RichText::new("Not synced yet. Press Sync to upload your saves.").small().color(WEAK));
                }
            }
            if let Some(e) = &self.gh.sync_error {
                ui.colored_label(ERR, format!("Last sync failed: {e}"));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let busy = self.jobs.is_busy(Kind::Sync);
                let waiting = self.gh.report.as_ref().is_some_and(|r| r.needs_resolution());
                if ui
                    .add_enabled(!busy && !waiting, theme::primary(if busy { "Syncing…" } else { "⟳ Sync now" }))
                    .clicked()
                {
                    actions.push(Action::Sync);
                }
                if busy {
                    ui.spinner();
                }
            });
        });

        if let Some(report) = self.gh.report.clone() {
            if report.needs_resolution() {
                ui.add_space(6.0);
                self.ui_conflicts(ui, &report.conflicts, actions);
            } else {
                for w in &report.warnings {
                    ui.colored_label(WARN, w);
                }
            }
        }

        ui.add_space(8.0);
        theme::section_title(ui, "Automatic sync");
        let mut dirty = false;
        dirty |= ui.checkbox(&mut gh.sync_on_start, "Sync when SaveSync opens").changed();
        ui.horizontal(|ui| {
            let mut on = gh.interval_minutes > 0;
            if ui.checkbox(&mut on, "Sync every").changed() {
                gh.interval_minutes = if on { 30 } else { 0 };
                dirty = true;
            }
            dirty |= ui
                .add_enabled(on, egui::DragValue::new(&mut gh.interval_minutes).range(5..=1440).suffix(" min"))
                .changed();
            ui.label(RichText::new("while open").color(WEAK));
        });
        ui.label(RichText::new("Automatic syncs skip themselves while a game has files open.").small().color(WEAK));
        if dirty {
            self.settings.github = Some(gh);
            actions.push(Action::SaveGithubSettings);
        }

        ui.add_space(8.0);
        if let Some((_, store)) = secrets::load_token() {
            ui.label(RichText::new(format!("Token stored in {}.", store.describe())).small().color(WEAK));
        } else {
            ui.colored_label(ERR, "The token is missing. Disconnect and connect again.");
        }
        if self.gh.confirm_disconnect {
            ui.horizontal(|ui| {
                ui.label("Turn off GitHub backup?");
                if ui.add(theme::danger("Disconnect")).clicked() {
                    actions.push(Action::Disconnect);
                }
                if ui.button("Keep").clicked() {
                    self.gh.confirm_disconnect = false;
                }
            });
        } else if ui.button("Disconnect…").clicked() {
            self.gh.confirm_disconnect = true;
        }
    }

    fn ui_conflicts(&mut self, ui: &mut egui::Ui, conflicts: &[GameConflict], actions: &mut Vec<Action>) {
        egui::Frame::new()
            .fill(WARN.gamma_multiply(0.08))
            .stroke(egui::Stroke::new(1.0, WARN.gamma_multiply(0.5)))
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("⚠ Changed here and on GitHub").strong().color(WARN));
                ui.label(
                    RichText::new("Pick which copy to keep for each game. The other one is saved to .backups first.")
                        .small()
                        .color(WEAK),
                );
                for c in conflicts {
                    ui.add_space(4.0);
                    ui.label(RichText::new(&c.game).strong());
                    let res = self.gh.resolutions.entry(c.game.clone()).or_insert(Resolution::KeepLocal);
                    let local_t = c.local_time.map(fmt_unix).unwrap_or_else(|| "?".into());
                    let newer_local = c.local_time.unwrap_or(0) >= c.remote_time;
                    ui.radio_value(
                        res,
                        Resolution::KeepLocal,
                        format!("This computer · {local_t}{}", if newer_local { " (newer)" } else { "" }),
                    );
                    ui.radio_value(
                        res,
                        Resolution::KeepRemote,
                        format!(
                            "GitHub · {}{} · {}",
                            fmt_unix(c.remote_time),
                            if newer_local { "" } else { " (newer)" },
                            c.remote_summary
                        ),
                    );
                }
                ui.add_space(6.0);
                if ui
                    .add_enabled(!self.jobs.is_busy(Kind::Sync), theme::primary("Apply and sync"))
                    .clicked()
                {
                    if let Some(r) = &mut self.gh.report {
                        r.conflicts.clear();
                    }
                    actions.push(Action::Sync);
                }
            });
    }

    fn ui_history(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let game = self.history.game.clone();
        ui.label(RichText::new(format!("{game} · history")).size(19.0).strong());
        ui.add_space(4.0);
        theme::section_title(ui, "Versions on GitHub");
        match &self.history.commits {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => {
                ui.colored_label(ERR, e);
            }
            Some(Ok(list)) if list.is_empty() => {
                ui.label(RichText::new("No synced versions yet.").color(WEAK));
            }
            Some(Ok(list)) => {
                let list = list.clone();
                ScrollArea::vertical().id_salt("hist").max_height(320.0).show(ui, |ui| {
                    for e in list {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(fmt_unix(e.time)).monospace().color(WEAK));
                            ui.label(RichText::new(&e.message).small());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add_enabled(!self.jobs.writing(), egui::Button::new("Restore").small()).clicked() {
                                    self.history.confirm = Some(e.clone());
                                }
                            });
                        });
                    }
                });
            }
        }
        if let Some(e) = self.history.confirm.clone() {
            theme::card(ui, |ui| {
                ui.label(format!("Put {game}'s saves back to {}?", fmt_unix(e.time)));
                ui.label(RichText::new("The current saves are backed up first.").small().color(WEAK));
                ui.horizontal(|ui| {
                    if ui.add(theme::primary("Restore")).clicked() {
                        actions.push(Action::Restore(game.clone(), e.id.clone()));
                    }
                    if ui.button("Cancel").clicked() {
                        self.history.confirm = None;
                    }
                });
            });
        }
        ui.add_space(8.0);
        theme::section_title(ui, "Local backups");
        if self.history.backups.is_empty() {
            ui.label(RichText::new("None. SaveSync makes one before it replaces or deletes saves.").color(WEAK));
        }
        for b in self.history.backups.clone() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(b.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()).monospace());
                if ui.small_button("Open").clicked() {
                    actions.push(Action::Open(b.clone()));
                }
            });
        }
    }

    fn ui_dialogs(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if let Some((game, copy_back)) = &mut self.unlink_confirm {
            let game = game.clone();
            let mut cancel = false;
            egui::Modal::new(egui::Id::unique("unlink")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(RichText::new(format!("Unlink {game} on {}?", Os::current().label())).size(17.0).strong());
                ui.label("The link is removed. The saves in the shared folder are not touched.");
                ui.checkbox(copy_back, "Leave a copy of the saves in the game's folder");
                ui.horizontal(|ui| {
                    if ui.add(theme::danger("Unlink")).clicked() {
                        actions.push(Action::ConfirmUnlink);
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
            if cancel {
                self.unlink_confirm = None;
            }
        }
        if let Some(game) = self.forget_confirm.clone() {
            let mut cancel = false;
            egui::Modal::new(egui::Id::unique("forget")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(RichText::new(format!("Remove {game} from the list?")).size(17.0).strong());
                ui.label("Links stay as they are, and the saves stay in the shared folder.");
                ui.horizontal(|ui| {
                    if ui.add(theme::danger("Remove")).clicked() {
                        actions.push(Action::ConfirmForget);
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
            if cancel {
                self.forget_confirm = None;
            }
        }
        if self.show_about {
            let r = egui::Modal::new(egui::Id::unique("about")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.vertical_centered(|ui| {
                    ui.add(egui::Image::new(&self.logo).max_width(64.0));
                    ui.label(RichText::new(format!("SaveSync {}", env!("CARGO_PKG_VERSION"))).size(17.0).strong());
                    ui.label(RichText::new("Game saves shared between Windows and Linux.").color(WEAK));
                    ui.hyperlink_to("Source code", "https://github.com/Akiro-aki/dual-boot-save-sync");
                    ui.add_space(4.0);
                    if ui.button("Close").clicked() {
                        self.show_about = false;
                    }
                });
            });
            if r.should_close() {
                self.show_about = false;
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_messages();
        let mut actions = Vec::new();

        if self.root().is_none() {
            egui::CentralPanel::default().show(ui, |ui| self.ui_wizard(ui, &mut actions));
            for a in actions {
                self.do_action(a);
            }
            return;
        }
        self.auto_sync(&ctx);

        egui::Panel::top("top")
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::symmetric(14, 10)))
            .show(ui, |ui| self.ui_top_bar(ui, &mut actions));

        let status = self.status.as_ref().map(|s| (status_color(s.level), s.text.clone()));
        egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::symmetric(14, 6)))
            .show(ui, |ui| {
                ui.horizontal(|ui| match &status {
                    Some((c, t)) => {
                        ui.label(RichText::new("●").color(*c));
                        ui.label(RichText::new(t).small());
                    }
                    None => {
                        ui.label(RichText::new("Close a game before switching OS, so it isn't writing its saves while you reboot.").small().color(MUTED));
                    }
                });
            });

        if self.panel != Panel::None {
            egui::Panel::right("side")
                .resizable(true)
                .default_size(400.0)
                .size_range(340.0..=620.0)
                .frame(
                    egui::Frame::new()
                        .fill(theme::PANEL)
                        .stroke(egui::Stroke::new(1.0, STROKE))
                        .inner_margin(egui::Margin::same(16)),
                )
                .show(ui, |ui| {
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if ui.button("×").on_hover_text("Close").clicked() {
                            self.panel = Panel::None;
                        }
                    });
                    ScrollArea::vertical().id_salt("side").auto_shrink([false, false]).show(ui, |ui| match self.panel {
                        Panel::Add => self.ui_add(ui, &mut actions),
                        Panel::Health => self.ui_health(ui, &mut actions),
                        Panel::Github => self.ui_github(ui, &mut actions),
                        Panel::History => self.ui_history(ui, &mut actions),
                        Panel::Scan => self.ui_scan_all(ui, &mut actions),
                        Panel::None => {}
                    });
                });
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::same(18)))
            .show(ui, |ui| self.ui_games(ui, &mut actions));

        self.ui_dialogs(&ctx, &mut actions);
        for a in actions {
            self.do_action(a);
        }
    }
}


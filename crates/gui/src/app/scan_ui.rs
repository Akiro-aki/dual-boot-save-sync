//! Scanning for saves: the "Scan for saves" button in Add game, and the
//! "Find saves for all games" panel.

use super::*;
use savesync_core::scan::{self, AllScan, GameSource, ScanHit, ScanLimits, ScanResult, UnlinkedGame};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A game the whole-PC scan found saves for.
pub(super) struct Row {
    pub game: usize,
    /// Which of the game's finds to link.
    pub pick: usize,
    pub checked: bool,
    pub plan: Option<Result<LinkPlan, String>>,
}

/// A save-like folder no known game claims; the user names it.
pub(super) struct ExtraRow {
    pub hit: usize,
    pub name: String,
    pub checked: bool,
    pub plan: Option<Result<LinkPlan, String>>,
}

#[derive(Default)]
pub(super) struct ScanAllUi {
    pub result: Option<AllScan>,
    pub cancel: Option<Arc<AtomicBool>>,
    pub rows: Vec<Row>,
    pub extra: Vec<ExtraRow>,
}

/// "named like the game · 12 files · 826 KB · updated 2026-10-17 14:08"
fn hit_detail(h: &ScanHit) -> String {
    let mut parts = h.reasons.clone();
    parts.push(format!("{} file{}", h.stats.files, if h.stats.files == 1 { "" } else { "s" }));
    parts.push(fsutil::human_bytes(h.stats.bytes));
    if let Some(t) = h.stats.newest {
        parts.push(format!("updated {}", fsutil::human_time(t)));
    }
    parts.join(" · ")
}

/// One line on what linking would do.
fn plan_summary(plan: &LinkPlan) -> (String, Color32) {
    if let Some(w) = plan.warnings.first() {
        return (w.clone(), WARN);
    }
    if plan.conflict {
        return ("Saves on both sides: review it to choose which to keep.".into(), WARN);
    }
    let text = match (&plan.local_state, plan.shared_stats) {
        (LocalState::LinkedToShared, _) => "Already linked.",
        (LocalState::HasData(_), None) => "Moves these saves into the shared folder.",
        (LocalState::Missing | LocalState::EmptyDir, Some(_)) => "Uses the saves already in the shared folder.",
        (LocalState::HasData(_), Some(_)) => "Same saves on both sides.",
        _ if plan.steps.is_empty() => "Nothing to do.",
        _ => "Links the folder.",
    };
    (text.into(), WEAK)
}

fn side_for(source: &GameSource, existing: Option<SideEntry>) -> SideEntry {
    let mut side = existing.unwrap_or_default();
    match source {
        GameSource::Steam { appid } => {
            side.launcher = Some(Launcher::Steam);
            side.steam_appid = Some(appid.clone());
        }
        GameSource::Heroic { app_name } => {
            side.launcher = Some(Launcher::Heroic);
            side.heroic_app = Some(app_name.clone());
        }
        GameSource::Folder => {
            side.launcher = Some(if cfg!(windows) { Launcher::Native } else { Launcher::Custom });
        }
    }
    side
}

impl App {
    fn next_scan_key(&mut self) -> u64 {
        self.scan_seq += 1;
        self.scan_seq
    }

    fn plan_for(&self, game: &str, local: &Path) -> Option<Result<LinkPlan, String>> {
        let root = self.root()?;
        if game.trim().is_empty() {
            return None;
        }
        Some(link::plan_link(&root, game.trim(), local, None).map_err(err_string))
    }

    // ----- one game, in Add game ----------------------------------------

    /// The folder "Scan for saves" looks in: the prefix's user folder, or
    /// on Windows the home folder. Linux custom folders have no default.
    fn add_scan_dir(&self) -> Option<PathBuf> {
        match self.add.source? {
            Source::Steam | Source::Heroic => {
                let prefix = self.add_prefix()?;
                let user = if self.add.user.is_empty() { "steamuser" } else { &self.add.user };
                Some(detect::prefix_user_dir(&prefix, user)).filter(|d| d.is_dir())
            }
            Source::Folder if cfg!(windows) => platform::user_dir(),
            Source::Folder => None,
        }
    }

    /// Starts a scan of `dir`, or of the default place for the chosen source.
    pub(super) fn start_add_scan(&mut self, dir: Option<PathBuf>) {
        let (dir, user_dir) = match dir {
            Some(d) => (d, false),
            None => match self.add_scan_dir() {
                Some(d) => (d, true),
                None => {
                    self.set_status(Level::Warn, "Nothing to scan yet: start the game once so its prefix exists.");
                    return;
                }
            },
        };
        if let Some(c) = &self.add.scan_cancel {
            c.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let key = self.next_scan_key();
        let limits = ScanLimits {
            cancel: Some(cancel.clone()),
            ..Default::default()
        };
        let game = self.add.name.trim().to_string();
        let d = dir.clone();
        if self.jobs.spawn(Kind::Scan, move || Msg::Scanned {
            key,
            result: if user_dir { scan::scan_user_dir(&d, &game, &limits) } else { scan::scan_folder(&d, &game, &limits) },
            dir: d,
        }) {
            self.add.scan_key = key;
            self.add.scan_cancel = Some(cancel);
            self.add.scan = None;
        } else {
            self.set_status(Level::Warn, "A scan is still stopping; try again in a moment.");
        }
    }

    pub(super) fn on_scanned(&mut self, key: u64, dir: PathBuf, result: ScanResult) {
        if key != self.add.scan_key {
            return;
        }
        self.add.scan_cancel = None;
        if result.cancelled {
            return;
        }
        // Fill in the best find unless the user already typed something.
        // Marked as chosen, so the form's own guess doesn't replace it.
        if let Some(best) = result.hits.first() {
            match self.add.source {
                Some(Source::Steam | Source::Heroic) if !self.add.subpath_touched => {
                    if let Ok(rel) = best.path.strip_prefix(&dir) {
                        self.add.subpath = rel.to_string_lossy().replace('\\', "/");
                        self.add.subpath_touched = true;
                    }
                }
                Some(Source::Folder) if !self.add.folder_touched => {
                    self.add.folder = best.path.display().to_string();
                    self.add.folder_touched = true;
                }
                _ => {}
            }
            self.add.choice = None;
            self.add.dirty = true;
        }
        self.add.scan = Some((dir, result));
    }

    /// The scan button, and the finds under it.
    pub(super) fn ui_add_scan(&mut self, ui: &mut egui::Ui, changed: &mut bool, actions: &mut Vec<Action>) {
        let scanning = self.add.scan_cancel.is_some();
        let default_dir = self.add_scan_dir();
        ui.horizontal(|ui| {
            if scanning {
                ui.spinner();
                ui.label(RichText::new("Scanning…").color(WEAK));
                if ui.button("Cancel").clicked() {
                    actions.push(Action::CancelScan);
                }
            } else {
                if default_dir.is_some() && ui.button("🔍 Scan for saves").on_hover_text("Look through this game's folders for its saves").clicked() {
                    actions.push(Action::ScanAdd(None));
                }
                if self.add.source == Some(Source::Folder) && ui.button("Scan a folder…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().set_title("Choose a folder to scan for saves").pick_folder() {
                        actions.push(Action::ScanAdd(Some(p)));
                    }
                }
            }
        });

        // Show finds only while they still belong to what's chosen.
        let Some((dir, result)) = &self.add.scan else { return };
        let current = match self.add.source {
            Some(Source::Folder) => true,
            Some(_) => default_dir.as_ref() == Some(dir),
            None => false,
        };
        if !current || scanning {
            return;
        }
        let (dir, result) = (dir.clone(), result.clone());
        if result.hits.is_empty() {
            ui.label(RichText::new("No save folders found. Start the game and save once, or choose the folder yourself.").small().color(WEAK));
        }
        let selected = self.add_local_path();
        for h in &result.hits {
            let is_sel = selected.as_ref().is_some_and(|p| fsutil::same_path(p, &h.path));
            let label = if h.name_match { RichText::new(&h.relative).color(OK) } else { RichText::new(&h.relative) };
            let r = ui.selectable_label(is_sel, label).on_hover_text(h.path.display().to_string());
            ui.label(RichText::new(hit_detail(h)).small().color(WEAK));
            if r.clicked() {
                match self.add.source {
                    Some(Source::Folder) => {
                        self.add.folder = h.path.display().to_string();
                        self.add.folder_touched = true;
                    }
                    _ => {
                        if let Ok(rel) = h.path.strip_prefix(&dir) {
                            self.add.subpath = rel.to_string_lossy().replace('\\', "/");
                            self.add.subpath_touched = true;
                        }
                    }
                }
                *changed = true;
            }
        }
        if !result.complete {
            ui.label(RichText::new("The scan stopped early, so some folders weren't checked.").small().color(WARN));
        }
    }

    // ----- every game -----------------------------------------------------

    pub(super) fn start_scan_all(&mut self) {
        self.panel = Panel::Scan;
        let Some(root) = self.root() else { return };
        if let Some(c) = &self.scan_all.cancel {
            c.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let limits = ScanLimits {
            cancel: Some(cancel.clone()),
            time: Duration::from_secs(60),
            ..Default::default()
        };
        if self.jobs.spawn(Kind::ScanAll, move || {
            let config = SharedConfig::load(&root).unwrap_or_default();
            Msg::ScannedAll(scan::scan_all(&config, &detect::steam_games(), &detect::heroic_games(), &limits))
        }) {
            self.scan_all.cancel = Some(cancel);
        }
    }

    pub(super) fn on_scanned_all(&mut self, r: AllScan) {
        self.scan_all.cancel = None;
        if r.cancelled {
            return;
        }
        let mut rows = Vec::new();
        for (i, g) in r.games.iter().enumerate() {
            if let Some(h) = g.hits.first() {
                let plan = self.plan_for(&g.name, &h.path);
                let checked = plan.as_ref().is_some_and(|p| p.as_ref().is_ok_and(|p| p.ready()));
                rows.push(Row { game: i, pick: 0, checked, plan });
            }
        }
        let extra = r
            .unclaimed
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let name = h.suggested_name();
                ExtraRow {
                    hit: i,
                    plan: self.plan_for(&name, &h.path),
                    name,
                    checked: false,
                }
            })
            .collect();
        self.scan_all.rows = rows;
        self.scan_all.extra = extra;
        self.scan_all.result = Some(r);
    }

    /// Opens a scanned game in Add game, to choose a conflict or a folder.
    pub(super) fn review_game(&mut self, game: UnlinkedGame, hit: Option<ScanHit>) {
        let here = Os::current();
        let relink = self.config.games.get(&game.name).and_then(|g| g.side(here)).cloned();
        let mut add = AddState {
            name: game.name.clone(),
            name_touched: true,
            dirty: true,
            from_scan: true,
            relink: relink.filter(|_| game.in_config),
            ..Default::default()
        };
        match &game.source {
            GameSource::Steam { appid } => {
                add.source = Some(Source::Steam);
                add.steam_idx = self.steam.iter().position(|g| g.appid == *appid);
            }
            GameSource::Heroic { app_name } => {
                add.source = Some(Source::Heroic);
                add.heroic_idx = self.heroic.iter().position(|g| g.app_name == *app_name);
            }
            GameSource::Folder => add.source = Some(Source::Folder),
        }
        if let Some(h) = hit {
            if add.source == Some(Source::Folder) {
                add.folder = h.path.display().to_string();
                add.folder_touched = true;
            } else if let Ok(rel) = h.path.strip_prefix(&game.user_dir) {
                add.subpath = rel.to_string_lossy().replace('\\', "/");
                add.subpath_touched = true;
            }
        }
        self.add = add;
        self.panel = Panel::Add;
    }

    pub(super) fn link_selected(&mut self) {
        let (Some(root), Some(r)) = (self.root(), self.scan_all.result.as_ref()) else { return };
        let busy = health::processes_using(&root);
        if !busy.is_empty() {
            self.set_status(Level::Warn, format!("Close {} first; it has files open in the shared folder.", busy.join(", ")));
            return;
        }
        let here = Os::current();
        let mut jobs = Vec::new();
        let mut seen = HashSet::new();
        let mut skipped = Vec::new();
        let mut take = |name: &str, plan: &Option<Result<LinkPlan, String>>, source: &GameSource| {
            let Some(Ok(plan)) = plan else { return };
            if !plan.ready() {
                return;
            }
            if !seen.insert(name.to_lowercase()) {
                skipped.push(name.to_string());
                return;
            }
            let existing = self.config.games.get(name).and_then(|g| g.side(here)).cloned();
            jobs.push((plan.clone(), side_for(source, existing)));
        };
        for row in self.scan_all.rows.iter().filter(|r| r.checked) {
            let g = &r.games[row.game];
            take(&g.name, &row.plan, &g.source);
        }
        for row in self.scan_all.extra.iter().filter(|r| r.checked) {
            take(row.name.trim(), &row.plan, &GameSource::Folder);
        }
        if !skipped.is_empty() {
            self.set_status(Level::Warn, format!("{} was chosen twice; only the first is linked.", skipped.join(", ")));
        }
        if jobs.is_empty() {
            return;
        }
        self.jobs.spawn(Kind::Link, move || {
            Msg::LinkedMany(
                jobs.into_iter()
                    .map(|(plan, mut side)| {
                        side.path = plan.local_path.display().to_string();
                        let result = link::apply_link(&plan)
                            .and_then(|r| {
                                link::record_link(&plan.shared_root, &plan.game, here, side)?;
                                Ok(r)
                            })
                            .map_err(err_string);
                        (plan.game, result)
                    })
                    .collect(),
            )
        });
    }

    pub(super) fn on_linked_many(&mut self, results: Vec<(String, Result<link::ApplyReport, String>)>) {
        let ok: Vec<_> = results.iter().filter(|(_, r)| r.is_ok()).map(|(g, _)| g.as_str()).collect();
        let failed: Vec<_> = results
            .iter()
            .filter_map(|(g, r)| r.as_ref().err().map(|e| format!("{g}: {e}")))
            .collect();
        if failed.is_empty() {
            self.set_status(Level::Ok, format!("Linked {}.", ok.join(", ")));
        } else {
            let lead = if ok.is_empty() { String::new() } else { format!("Linked {}. ", ok.join(", ")) };
            self.set_status(Level::Error, format!("{lead}Failed: {}", failed.join("; ")));
        }
        self.refresh();
        self.start_scan_all();
    }

    pub(super) fn ui_scan_all(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.label(RichText::new("Find saves for all games").size(19.0).strong());
        let running = self.scan_all.cancel.is_some();
        let what = if cfg!(windows) {
            "Looks through your user folder for the saves of games that aren't linked here yet."
        } else {
            "Looks through each Steam and Heroic game's prefix for the saves of games that aren't linked here yet."
        };
        ui.label(RichText::new(what).color(WEAK));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if running {
                ui.spinner();
                ui.label("Scanning…");
                if ui.button("Cancel").clicked() {
                    actions.push(Action::CancelScanAll);
                }
            } else if ui.button("⟳ Scan again").clicked() {
                actions.push(Action::ScanAll);
            }
        });
        let Some(r) = self.scan_all.result.clone() else { return };
        if running {
            return;
        }
        if !r.complete {
            ui.colored_label(WARN, "The scan stopped early (time or size limit), so some folders weren't checked.");
        }
        if self.scan_all.rows.is_empty() && self.scan_all.extra.is_empty() {
            ui.add_space(6.0);
            ui.label(if r.games.is_empty() {
                "Every game found on this computer is already linked."
            } else {
                "No saves found for the games that aren't linked yet."
            });
        }

        let mut review: Option<(UnlinkedGame, Option<ScanHit>)> = None;
        let root = self.root();
        for row in &mut self.scan_all.rows {
            let g = &r.games[row.game];
            theme::card(ui, |ui| {
                ui.set_width(ui.available_width());
                let ready = row.plan.as_ref().is_some_and(|p| p.as_ref().is_ok_and(|p| p.ready()));
                ui.horizontal(|ui| {
                    ui.add_enabled(ready, egui::Checkbox::without_text(&mut row.checked));
                    ui.label(RichText::new(&g.name).strong());
                    let store = match g.source {
                        GameSource::Steam { .. } => "Steam",
                        GameSource::Heroic { .. } => "Heroic",
                        GameSource::Folder => "Folder",
                    };
                    theme::chip(ui, store, ACCENT);
                    if g.in_config {
                        theme::chip(ui, &format!("set up on {}", Os::current().other().label()), OK);
                    }
                });
                let mut pick = row.pick;
                if g.hits.len() > 1 {
                    egui::ComboBox::from_id_salt(("pick", row.game))
                        .width(ui.available_width())
                        .selected_text(&g.hits[pick].relative)
                        .show_ui(ui, |ui| {
                            for (i, h) in g.hits.iter().enumerate() {
                                ui.selectable_value(&mut pick, i, &h.relative);
                            }
                        });
                } else {
                    ui.label(&g.hits[0].relative);
                }
                let h = &g.hits[pick];
                ui.label(RichText::new(hit_detail(h)).small().color(WEAK));
                match &row.plan {
                    Some(Ok(p)) => {
                        let (t, c) = plan_summary(p);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(t).small().color(c));
                            if p.conflict && ui.small_button("Review…").clicked() {
                                review = Some((g.clone(), Some(h.clone())));
                            }
                        });
                    }
                    Some(Err(e)) => {
                        ui.colored_label(ERR, e);
                    }
                    None => {}
                }
                if pick != row.pick {
                    row.pick = pick;
                    row.plan = root.as_ref().map(|root| link::plan_link(root, &g.name, &g.hits[pick].path, None).map_err(err_string));
                    row.checked = row.plan.as_ref().is_some_and(|p| p.as_ref().is_ok_and(|p| p.ready()));
                }
            });
            ui.add_space(2.0);
        }

        if !self.scan_all.extra.is_empty() {
            ui.add_space(6.0);
            theme::section_title(ui, "Other folders that look like saves");
            ui.label(RichText::new("Name a game to link it. Use the same name as on the other OS.").small().color(WEAK));
            for row in &mut self.scan_all.extra {
                let h = &r.unclaimed[row.hit];
                theme::card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let ready = row.plan.as_ref().is_some_and(|p| p.as_ref().is_ok_and(|p| p.ready()));
                    ui.horizontal(|ui| {
                        ui.add_enabled(ready, egui::Checkbox::without_text(&mut row.checked));
                        if ui.add(TextEdit::singleline(&mut row.name).desired_width(ui.available_width())).changed() {
                            row.plan = root.as_ref().and_then(|root| {
                                (!row.name.trim().is_empty())
                                    .then(|| link::plan_link(root, row.name.trim(), &h.path, None).map_err(err_string))
                            });
                            row.checked &= row.plan.as_ref().is_some_and(|p| p.as_ref().is_ok_and(|p| p.ready()));
                        }
                    });
                    ui.label(RichText::new(&h.relative).small()).on_hover_text(h.path.display().to_string());
                    ui.label(RichText::new(hit_detail(h)).small().color(WEAK));
                    match &row.plan {
                        Some(Ok(p)) => {
                            let (t, c) = plan_summary(p);
                            ui.label(RichText::new(t).small().color(c));
                        }
                        Some(Err(e)) => {
                            ui.colored_label(ERR, e);
                        }
                        None => {}
                    }
                });
                ui.add_space(2.0);
            }
        }

        let missing: Vec<&UnlinkedGame> = r.games.iter().filter(|g| g.hits.is_empty()).collect();
        if !missing.is_empty() {
            ui.add_space(6.0);
            egui::CollapsingHeader::new(format!("No saves found ({})", missing.len()))
                .id_salt("missing")
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Native Linux games keep saves outside the prefix; add those with Custom folder.")
                            .small()
                            .color(WEAK),
                    );
                    for g in missing {
                        ui.horizontal(|ui| {
                            ui.label(&g.name);
                            if ui.small_button("Add by hand…").clicked() {
                                review = Some((g.clone(), None));
                            }
                        });
                    }
                });
        }

        let n = self.scan_all.rows.iter().filter(|r| r.checked).count() + self.scan_all.extra.iter().filter(|r| r.checked).count();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let busy = self.jobs.is_busy(Kind::Link);
            let label = if busy {
                "Linking…".to_string()
            } else {
                format!("Link {n} selected")
            };
            if ui.add_enabled(n > 0 && !busy, theme::primary(&label)).clicked() {
                actions.push(Action::LinkSelected);
            }
            if busy {
                ui.spinner();
            }
        });
        ui.label(
            RichText::new("Each game's saves move into the shared folder and a link takes their place, as in Add game.")
                .small()
                .color(WEAK),
        );

        if let Some((g, h)) = review {
            actions.push(Action::Review(Box::new(g), h.map(Box::new)));
        }
    }
}

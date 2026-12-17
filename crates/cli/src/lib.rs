//! The `savesync` command line. Also reachable as `savesync --cli ...` from
//! the GUI binary (and so from the AppImage).

use anyhow::{anyhow, bail, Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use savesync_core::config::{GithubSettings, Launcher, LocalSettings, Os, SharedConfig, SideEntry};
use savesync_core::link::{self, ConflictChoice, LinkStatus};
use savesync_core::{detect, fsutil, github, gitsync, health, platform, scan, secrets};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    name = "savesync",
    version,
    about = "Share game saves between Windows and Linux on a dual-boot PC, with optional backup to GitHub."
)]
struct Cli {
    /// Shared saves folder to use instead of the saved one.
    #[arg(long, global = true, value_name = "PATH")]
    root: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List games and whether they are linked on each OS.
    Status,
    /// Check the shared drive, Fast Startup and every link.
    Health,
    /// Set the shared saves folder.
    SetRoot {
        path: PathBuf,
        /// Create the folder if it doesn't exist.
        #[arg(long)]
        create: bool,
    },
    /// List Steam and Heroic games found on this computer.
    Detect,
    /// Look through folders for a game's saves, or every unlinked game's with --all.
    Scan(ScanArgs),
    /// Link a game's save folder on this OS to the shared folder.
    Link(LinkArgs),
    /// Remove this OS's link for a game. Shared saves are never deleted.
    Unlink {
        game: String,
        /// Leave a copy of the saves at the old location.
        #[arg(long)]
        copy_back: bool,
    },
    /// Remove a game from the config (its shared folder stays on disk).
    Forget { game: String },
    /// List the backups SaveSync made of a game.
    Backups { game: String },
    /// Back up the shared folder to a private GitHub repository.
    #[command(subcommand)]
    Github(GithubCmd),
}

#[derive(Args)]
struct LinkArgs {
    /// Game name; must be the same on Windows and Linux.
    game: String,
    /// The exact save folder.
    #[arg(long, conflicts_with_all = ["steam", "heroic"])]
    path: Option<PathBuf>,
    /// Steam AppID of a Proton game.
    #[arg(long, value_name = "APPID", conflicts_with = "heroic")]
    steam: Option<String>,
    /// Heroic app name or title.
    #[arg(long, value_name = "NAME")]
    heroic: Option<String>,
    /// Save folder inside the prefix's user folder [default: AppData/Roaming/<GAME>].
    #[arg(long)]
    subpath: Option<String>,
    /// Wine user inside the prefix [default: detected, usually steamuser].
    #[arg(long)]
    user: Option<String>,
    /// If both copies have saves, which one to keep.
    #[arg(long, value_enum)]
    keep: Option<Keep>,
    /// Show what would happen and change nothing.
    #[arg(long)]
    dry_run: bool,
    /// Don't ask for confirmation.
    #[arg(long, short)]
    yes: bool,
    /// Link even if a program has files open in the game's shared folder.
    #[arg(long)]
    force: bool,
}

#[derive(Args)]
struct ScanArgs {
    /// Game name to look for [default: the Steam or Heroic title].
    game: Option<String>,
    /// Scan this folder.
    #[arg(long, conflicts_with_all = ["steam", "heroic"])]
    path: Option<PathBuf>,
    /// Scan the Proton prefix of this Steam AppID.
    #[arg(long, value_name = "APPID", conflicts_with = "heroic")]
    steam: Option<String>,
    /// Scan the prefix of this Heroic app name or title.
    #[arg(long, value_name = "NAME")]
    heroic: Option<String>,
    /// Look for the saves of every game that isn't linked on this OS yet.
    #[arg(long, conflicts_with_all = ["game", "path", "steam", "heroic"])]
    all: bool,
    /// Give up after this many seconds.
    #[arg(long, default_value_t = 30)]
    seconds: u64,
}

#[derive(Clone, Copy, ValueEnum)]
enum Keep {
    Shared,
    Local,
}

#[derive(Subcommand)]
enum GithubCmd {
    /// Connect a private repository. The token is read from
    /// SAVESYNC_GITHUB_TOKEN or asked for, and kept in the system keychain.
    Setup {
        /// owner/name or the repository URL.
        repo: String,
        /// Sync whenever the app starts.
        #[arg(long)]
        sync_on_start: bool,
        /// Minutes between automatic syncs while the app is open (0 = off).
        #[arg(long, default_value_t = 0)]
        every: u32,
    },
    /// Commit, download, merge and upload.
    Sync {
        /// For a game changed on both sides: keep this computer's copy.
        #[arg(long, value_name = "GAME")]
        keep_local: Vec<String>,
        /// For a game changed on both sides: keep GitHub's copy.
        #[arg(long, value_name = "GAME")]
        keep_remote: Vec<String>,
        /// Sync even if a program has files open in the shared folder.
        #[arg(long)]
        force: bool,
    },
    /// Show what hasn't been synced yet.
    Status,
    /// Versions of a game's saves on GitHub.
    History {
        game: String,
        #[arg(short, default_value_t = 20)]
        n: usize,
    },
    /// Put a game's saves back as they were in an earlier version.
    Restore { game: String, commit: String },
    /// Forget the repository and delete the stored token.
    Logout,
}

/// Runs the CLI with `args` (the first one is the program name) and returns
/// the exit code.
pub fn run<I, T>(args: I) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() { 2 } else { 0 };
        }
    };
    match dispatch(cli) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e:#}");
            1
        }
    }
}

fn shared_root(cli_root: &Option<PathBuf>) -> Result<PathBuf> {
    if let Some(r) = cli_root {
        return Ok(r.clone());
    }
    let s = LocalSettings::load()?;
    match s.shared_root {
        Some(r) if r.is_dir() => Ok(r),
        Some(r) => bail!("the shared folder {} isn't there; is the drive mounted?", r.display()),
        None => bail!("no shared folder set; run `savesync set-root <PATH>` first"),
    }
}

fn dispatch(cli: Cli) -> Result<()> {
    match cli.command {
        Cmd::SetRoot { path, create } => set_root(&path, create),
        Cmd::Status => status(&shared_root(&cli.root)?),
        Cmd::Health => {
            let root = shared_root(&cli.root).ok();
            let checks = health::run_checks(root.as_deref());
            for c in &checks {
                let tag = match c.level {
                    health::Level::Ok => "  ok ",
                    health::Level::Info => "info ",
                    health::Level::Warn => "WARN ",
                    health::Level::Error => " ERR ",
                };
                println!("[{tag}] {}: {}", c.title, c.detail);
                if let Some(h) = &c.hint {
                    println!("        → {h}");
                }
            }
            if health::worst(&checks) == health::Level::Error {
                bail!("some checks failed");
            }
            Ok(())
        }
        Cmd::Detect => {
            let steam = detect::steam_games();
            println!("Steam ({}):", steam.len());
            for g in steam {
                println!(
                    "  {:>8}  {}{}",
                    g.appid,
                    g.name,
                    if g.prefix_exists { "" } else { "  (no prefix yet: start it once)" }
                );
            }
            let heroic = detect::heroic_games();
            println!("Heroic ({}):", heroic.len());
            for g in heroic {
                println!("  {}  [{}]  {}", g.title, g.app_name, g.prefix.display());
            }
            Ok(())
        }
        Cmd::Scan(a) => scan_cmd(&cli.root, a),
        Cmd::Link(a) => link_cmd(&shared_root(&cli.root)?, a),
        Cmd::Unlink { game, copy_back } => {
            let root = shared_root(&cli.root)?;
            let r = link::unlink_game(&root, &game, Os::current(), copy_back)?;
            match (r.removed_link, &r.path) {
                (true, Some(p)) => println!("Removed the link at {}.", p.display()),
                _ => println!("There was no link to remove."),
            }
            if r.copied_back {
                println!("Left a copy of the saves there.");
            }
            println!("The shared saves in {} are untouched.", root.join(&game).display());
            Ok(())
        }
        Cmd::Forget { game } => {
            let root = shared_root(&cli.root)?;
            link::forget_game(&root, &game)?;
            println!("Removed {game} from the config. {} is still on disk.", root.join(&game).display());
            Ok(())
        }
        Cmd::Backups { game } => {
            let root = shared_root(&cli.root)?;
            let list = fsutil::list_backups(&root, &game);
            if list.is_empty() {
                println!("No backups of {game}.");
            }
            for b in list {
                println!("{}", b.display());
            }
            Ok(())
        }
        Cmd::Github(g) => github_cmd(cli.root, g),
    }
}

fn set_root(path: &Path, create: bool) -> Result<()> {
    if !path.is_dir() {
        if create {
            std::fs::create_dir_all(path).with_context(|| format!("creating {}", path.display()))?;
        } else {
            bail!("{} doesn't exist (add --create to make it)", path.display());
        }
    }
    let path = &std::path::absolute(path)?;
    let mut s = LocalSettings::load()?;
    s.shared_root = Some(path.to_path_buf());
    s.save()?;
    println!("Shared folder set to {}.", path.display());
    Ok(())
}

fn status(root: &Path) -> Result<()> {
    let cfg = SharedConfig::load(root)?;
    println!("Shared folder: {}", root.display());
    if !cfg.ignored.is_empty() {
        let names: Vec<&str> = cfg.ignored.keys().map(String::as_str).collect();
        println!("note: ignoring games whose names can't be folder names: {}", names.join(", "));
    }
    if cfg.games.is_empty() {
        println!("No games yet. Add one with `savesync link <GAME> ...`.");
        return Ok(());
    }
    for (name, entry) in &cfg.games {
        println!("* {name}");
        for os in [Os::Windows, Os::Linux] {
            let side = entry.side(os);
            let text = if os == Os::current() {
                match link::link_status(root, name, side) {
                    LinkStatus::Ok => format!("linked → {}", side.unwrap().path),
                    LinkStatus::NotSetUp => "not set up".into(),
                    LinkStatus::Unlinked => "unlinked".into(),
                    LinkStatus::Missing => format!("BROKEN: {} is no longer a link", side.unwrap().path),
                    LinkStatus::WrongTarget(t) => format!(
                        "BROKEN: points to {}",
                        t.map(|t| t.display().to_string()).unwrap_or_else(|| "?".into())
                    ),
                }
            } else {
                match side {
                    Some(s) if s.linked => format!("linked → {}", s.path),
                    Some(_) => "unlinked".into(),
                    None => "not set up".into(),
                }
            };
            println!("    {:<8} {text}", format!("{}:", os.label()));
        }
    }
    Ok(())
}

/// Works out the save folder and launcher details from the link arguments.
fn resolve_local(a: &LinkArgs) -> Result<(PathBuf, SideEntry)> {
    let mut side = SideEntry::default();
    let subpath = |a: &LinkArgs| -> String {
        let s = a.subpath.clone().unwrap_or_else(|| format!("AppData/Roaming/{}", a.game));
        // The Python script took paths relative to AppData; accept those too.
        let s = s.replace('\\', "/");
        if ["Roaming/", "Local/", "LocalLow/"].iter().any(|p| s.starts_with(p)) {
            format!("AppData/{s}")
        } else {
            s
        }
    };
    let in_prefix = |prefix: &Path| -> PathBuf {
        let user = a
            .user
            .clone()
            .or_else(|| detect::prefix_users(prefix).into_iter().next())
            .unwrap_or_else(|| "steamuser".into());
        detect::prefix_user_dir(prefix, &user).join(subpath(a))
    };

    if let Some(p) = &a.path {
        side.launcher = Some(if cfg!(windows) { Launcher::Native } else { Launcher::Custom });
        return Ok((p.clone(), side));
    }
    if let Some(appid) = &a.steam {
        let prefix = detect::find_steam_prefix(appid).ok_or_else(|| {
            anyhow!("no Proton prefix for AppID {appid}. Start the game once through Steam, or use --path.")
        })?;
        side.launcher = Some(Launcher::Steam);
        side.steam_appid = Some(appid.trim().to_string());
        return Ok((in_prefix(&prefix), side));
    }
    if let Some(name) = &a.heroic {
        let games = detect::heroic_games();
        let g = games
            .iter()
            .find(|g| g.app_name == *name || g.title.eq_ignore_ascii_case(name))
            .ok_or_else(|| anyhow!("no Heroic game called {name}; see `savesync detect`"))?;
        side.launcher = Some(Launcher::Heroic);
        side.heroic_app = Some(g.app_name.clone());
        return Ok((in_prefix(&g.prefix), side));
    }
    match platform::default_windows_save_path(&a.game) {
        Some(p) => {
            side.launcher = Some(Launcher::Native);
            Ok((p, side))
        }
        None => bail!("say where the saves are: --steam <APPID>, --heroic <NAME> or --path <FOLDER>"),
    }
}

fn print_hit(h: &scan::ScanHit, indent: &str) {
    let s = &h.stats;
    println!(
        "{indent}{}  ({}; {} file{}, {}, updated {})",
        h.relative,
        h.reasons.join(", "),
        s.files,
        if s.files == 1 { "" } else { "s" },
        fsutil::human_bytes(s.bytes),
        s.newest.map(fsutil::human_time).unwrap_or_else(|| "?".into())
    );
}

/// The `savesync link` command that would link a find.
fn link_hint(game: &str, source: &scan::GameSource, hit: &scan::ScanHit) -> String {
    match source {
        scan::GameSource::Steam { appid } => format!("savesync link \"{game}\" --steam {appid} --subpath \"{}\"", hit.relative),
        scan::GameSource::Heroic { app_name } => {
            format!("savesync link \"{game}\" --heroic \"{app_name}\" --subpath \"{}\"", hit.relative)
        }
        scan::GameSource::Folder => format!("savesync link \"{game}\" --path \"{}\"", hit.path.display()),
    }
}

fn scan_cmd(cli_root: &Option<PathBuf>, a: ScanArgs) -> Result<()> {
    let limits = scan::ScanLimits {
        time: std::time::Duration::from_secs(a.seconds.max(1)),
        ..Default::default()
    };
    if a.all {
        let root = shared_root(cli_root)?;
        let config = SharedConfig::load(&root)?;
        let r = scan::scan_all(&config, &detect::steam_games(), &detect::heroic_games(), &limits);
        let (found, missing): (Vec<_>, Vec<_>) = r.games.iter().partition(|g| !g.hits.is_empty());
        if found.is_empty() && missing.is_empty() && r.unclaimed.is_empty() {
            println!("Every game found on this computer is already linked.");
        }
        for g in &found {
            let extra = if g.title != g.name { format!("  ({})", g.title) } else { String::new() };
            let known = if g.in_config { "  [set up on the other OS]" } else { "" };
            println!("{}{extra}{known}", g.name);
            print_hit(&g.hits[0], "  → ");
            for h in g.hits.iter().skip(1).take(3) {
                print_hit(h, "    ");
            }
            println!("    {}", link_hint(&g.name, &g.source, &g.hits[0]));
        }
        if !r.unclaimed.is_empty() {
            println!("\nOther folders that look like saves:");
            for h in &r.unclaimed {
                print_hit(h, "  ");
                println!("    {}", link_hint(&h.suggested_name(), &scan::GameSource::Folder, h));
            }
        }
        if !missing.is_empty() {
            let names: Vec<_> = missing.iter().map(|g| g.name.as_str()).collect();
            println!("\nNo saves found for: {}", names.join(", "));
        }
        if !r.complete {
            println!("\nThe scan stopped early (time or size limit); some folders weren't checked. Try --seconds.");
        }
        return Ok(());
    }

    let (dir, game, source, in_user_dir) = if let Some(p) = &a.path {
        (p.clone(), a.game.clone().unwrap_or_default(), scan::GameSource::Folder, false)
    } else if let Some(appid) = &a.steam {
        let g = detect::steam_games()
            .into_iter()
            .find(|g| g.appid == appid.trim())
            .ok_or_else(|| anyhow!("no installed Steam game with AppID {appid}; see `savesync detect`"))?;
        let user = detect::prefix_users(&g.prefix).into_iter().next().unwrap_or_else(|| "steamuser".into());
        let name = a.game.clone().unwrap_or_else(|| detect::clean_name(&g.name));
        (detect::prefix_user_dir(&g.prefix, &user), name, scan::GameSource::Steam { appid: g.appid }, true)
    } else if let Some(h) = &a.heroic {
        let g = detect::heroic_games()
            .into_iter()
            .find(|g| g.app_name == *h || g.title.eq_ignore_ascii_case(h))
            .ok_or_else(|| anyhow!("no Heroic game called {h}; see `savesync detect`"))?;
        let user = detect::prefix_users(&g.prefix).into_iter().next().unwrap_or_else(|| "steamuser".into());
        let name = a.game.clone().unwrap_or_else(|| detect::clean_name(&g.title));
        (detect::prefix_user_dir(&g.prefix, &user), name, scan::GameSource::Heroic { app_name: g.app_name }, true)
    } else if cfg!(windows) {
        let home = platform::user_dir().ok_or_else(|| anyhow!("can't find your user folder"))?;
        (home, a.game.clone().unwrap_or_default(), scan::GameSource::Folder, true)
    } else {
        bail!("say where to look: --steam <APPID>, --heroic <NAME> or --path <FOLDER>");
    };
    if !dir.is_dir() {
        bail!("{} isn't there. For Steam and Heroic games, start the game once first.", dir.display());
    }
    println!("Looking in {}…", dir.display());
    let r = if in_user_dir {
        scan::scan_user_dir(&dir, &game, &limits)
    } else {
        scan::scan_folder(&dir, &game, &limits)
    };
    if r.hits.is_empty() {
        println!("No save folders found.");
    }
    for (i, h) in r.hits.iter().enumerate() {
        print_hit(h, if i == 0 { "→ " } else { "  " });
    }
    if let Some(best) = r.hits.first() {
        let name = if game.is_empty() { best.suggested_name() } else { game.clone() };
        // A Steam or Heroic find is a subpath only inside the prefix's user folder.
        println!("\nTo link the best one:\n  {}", link_hint(&name, &source, best));
    }
    if !r.complete {
        println!("The scan stopped early (time or size limit); some folders weren't checked. Try --seconds.");
    }
    Ok(())
}

fn confirm(question: &str) -> Result<bool> {
    if !io::stdin().is_terminal() {
        bail!("add --yes to run without asking");
    }
    print!("{question} [y/N] ");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

fn link_cmd(root: &Path, a: LinkArgs) -> Result<()> {
    let (local, side) = resolve_local(&a)?;
    let choice = a.keep.map(|k| match k {
        Keep::Shared => ConflictChoice::KeepShared,
        Keep::Local => ConflictChoice::KeepLocal,
    });
    let plan = link::plan_link(root, &a.game, &local, choice)?;

    println!("Game:          {}", plan.game);
    println!("Save folder:   {}", plan.local_path.display());
    println!("Shared folder: {}", plan.shared_path.display());
    if let Some(s) = plan.local_stats() {
        println!(
            "  here:   {} files, {}, newest {}",
            s.files,
            fsutil::human_bytes(s.bytes),
            s.newest.map(fsutil::human_time).unwrap_or_default()
        );
    }
    if let Some(s) = plan.shared_stats {
        println!(
            "  shared: {} files, {}, newest {}",
            s.files,
            fsutil::human_bytes(s.bytes),
            s.newest.map(fsutil::human_time).unwrap_or_default()
        );
    }
    for w in &plan.warnings {
        println!("note: {w}");
    }
    if plan.conflict && plan.choice.is_none() {
        bail!("both copies have saves. Run again with --keep shared (usually right) or --keep local. The other copy is backed up first.");
    }
    println!("Steps:");
    for s in &plan.steps {
        println!("  - {s}");
    }
    if a.dry_run {
        println!("(dry run: nothing changed)");
        return Ok(());
    }
    let busy = health::processes_using(&plan.shared_path);
    if !busy.is_empty() && !a.force {
        bail!("{} has files open in the shared folder; close the game first (or add --force)", busy.join(", "));
    }
    if !a.yes && !confirm("Go ahead?")? {
        println!("Cancelled.");
        return Ok(());
    }
    let report = link::apply_link(&plan)?;
    link::record_link(
        root,
        &plan.game,
        Os::current(),
        SideEntry {
            path: plan.local_path.display().to_string(),
            ..side
        },
    )?;
    for b in &report.backups {
        println!("Backed up to {}", b.display());
    }
    println!(
        "Done: {} is linked ({}).",
        plan.game,
        report.link_kind.map(|k| k.label()).unwrap_or("link")
    );
    Ok(())
}

fn github_settings() -> Result<GithubSettings> {
    let mut s = LocalSettings::load()?;
    if s.adopt_repo_branch() {
        s.save()?;
    }
    s.github
        .ok_or_else(|| anyhow!("GitHub sync isn't set up; run `savesync github setup <owner/repo>`"))
}

fn token() -> Result<String> {
    secrets::load_token()
        .map(|(t, _)| t)
        .ok_or_else(|| anyhow!("no GitHub token saved; run `savesync github setup` again"))
}

fn github_cmd(cli_root: Option<PathBuf>, cmd: GithubCmd) -> Result<()> {
    match cmd {
        GithubCmd::Setup { repo, sync_on_start, every } => {
            let repo = github::parse_repo(&repo)?;
            let token = match std::env::var(secrets::TOKEN_ENV) {
                Ok(t) if !t.trim().is_empty() => t,
                _ => {
                    println!("Make a fine-grained token at {}", github::TOKEN_HELP_URL);
                    println!("Give it access to only {repo}, with \"Contents: Read and write\".");
                    rpassword::prompt_password("Token (hidden): ")?
                }
            };
            let info = github::verify_backup_repo(&repo, &token)?;
            let store = secrets::save_token(&token)?;
            let mut s = LocalSettings::load()?;
            let mut gh = GithubSettings::new(&info.full_name);
            gh.branch = info.default_branch.clone();
            gh.sync_on_start = sync_on_start;
            gh.interval_minutes = every;
            s.github = Some(gh);
            // A repository already in the shared folder wins.
            s.adopt_repo_branch();
            s.save()?;
            println!("Connected to {} (private). Token stored in {}.", info.full_name, store.describe());
            println!("Run `savesync github sync` to upload your saves.");
            Ok(())
        }
        GithubCmd::Sync { keep_local, keep_remote, force } => {
            let root = shared_root(&cli_root)?;
            let gh = github_settings()?;
            let busy = health::processes_using(&root);
            if !busy.is_empty() && !force {
                bail!("{} has files open in the shared folder; close the game first (or add --force)", busy.join(", "));
            }
            let mut resolutions = BTreeMap::new();
            for g in keep_local {
                resolutions.insert(g, gitsync::Resolution::KeepLocal);
            }
            for g in keep_remote {
                resolutions.insert(g, gitsync::Resolution::KeepRemote);
            }
            let report = gitsync::sync(&gitsync::SyncRequest {
                root,
                remote_url: gh.remote_url(),
                branch: gh.branch.clone(),
                token: Some(token()?),
                resolutions,
                github_repo: Some(gh.repo.clone()),
            })?;
            for w in &report.warnings {
                println!("note: {w}");
            }
            for c in &report.conflicts {
                println!(
                    "* {}: changed here (newest file {}) and on GitHub ({}: {})",
                    c.game,
                    c.local_time.map(fmt_time).unwrap_or_else(|| "?".into()),
                    fmt_time(c.remote_time),
                    c.remote_summary
                );
            }
            for b in &report.backups {
                println!("Backed up to {}", b.display());
            }
            println!("{}", report.summary());
            if report.needs_resolution() {
                bail!("run again with --keep-local <GAME> or --keep-remote <GAME> for each game above");
            }
            Ok(())
        }
        GithubCmd::Status => {
            let root = shared_root(&cli_root)?;
            let gh = github_settings()?;
            let st = gitsync::status(&root, &gh.branch)?;
            println!("Repository: {} ({})", gh.repo, gh.branch);
            match secrets::load_token() {
                Some((_, store)) => println!("Token: in {}", store.describe()),
                None => println!("Token: missing"),
            }
            if !st.is_repo {
                println!("Not synced yet.");
                return Ok(());
            }
            if let Some((msg, t)) = st.last_commit {
                println!("Last change: {} ({})", msg, fmt_time(t));
            }
            println!("Changed files not synced: {}", st.local_changes);
            println!("Versions not uploaded: {}", st.ahead);
            Ok(())
        }
        GithubCmd::History { game, n } => {
            let root = shared_root(&cli_root)?;
            let h = gitsync::game_history(&root, &game, n)?;
            if h.is_empty() {
                println!("No synced versions of {game} yet.");
            }
            for e in h {
                println!("{}  {}  {}", e.short_id, fmt_time(e.time), e.message);
            }
            Ok(())
        }
        GithubCmd::Restore { game, commit } => {
            let root = shared_root(&cli_root)?;
            let id = git_full_id(&root, &game, &commit)?;
            let backup = gitsync::restore_game(&root, &game, &id)?;
            if let Some(b) = backup {
                println!("Current saves backed up to {}", b.display());
            }
            println!("Restored {game} from {}. Sync to upload the restore.", &id[..8]);
            Ok(())
        }
        GithubCmd::Logout => {
            secrets::delete_token()?;
            let mut s = LocalSettings::load()?;
            s.github = None;
            s.save()?;
            println!("GitHub sync turned off and token deleted. The shared folder's .git history is kept.");
            Ok(())
        }
    }
}

/// Expands a short commit id using the game's history.
fn git_full_id(root: &Path, game: &str, prefix: &str) -> Result<String> {
    let hist = gitsync::game_history(root, game, 1000)?;
    let matches: Vec<_> = hist.iter().filter(|h| h.id.starts_with(prefix)).collect();
    match matches.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => bail!("no version {prefix} of {game}; see `savesync github history {game}`"),
        _ => bail!("{prefix} matches several versions; use more characters"),
    }
}

fn fmt_time(secs: i64) -> String {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs.max(0) as u64);
    fsutil::human_time(t)
}

# SaveSync

Share PC game saves between **Windows** and **Linux** on a dual-boot machine. Play on Linux, reboot into Windows, and your progress is already there. Optionally, keep a history of every save in a **private GitHub repository**.

SaveSync is one native app (Rust + egui) for both systems: a single `.exe` on Windows and an AppImage on Linux. It works with Steam (Proton), Heroic (Epic, GOG and Amazon through Wine or Proton) and any other game whose saves live in one folder.

```
Windows  %APPDATA%\Balatro ───────────────┐
                                          ├──►  D:\GameSaves\Balatro   (the real files, on a shared drive)
Linux    …/compatdata/2379780/…/Balatro ──┘
```

## How it works

Each OS normally keeps its own copy of a game's saves. SaveSync moves the real files to a folder on a drive both systems can write to (NTFS or exFAT), then replaces each OS's save folder with a link to it: a **directory junction** on Windows and a **symlink** on Linux. The game doesn't notice anything; both systems read and write the same files.

Nothing is ever deleted without a backup: before SaveSync replaces or removes saves, it copies them to `.backups/<game>/<time>` in the shared folder. Moves between drives are copied, checked byte for byte, and only then removed.

## Download

Get the latest release from the [Releases page](https://github.com/Akiro-aki/dual-boot-save-sync/releases):

- **Linux:** `SaveSync-<version>-x86_64.AppImage`. Make it executable (`chmod +x`, or *Properties → Allow executing* in your file manager) and open it. Choose **☰ → Add to app menu** to put it in your launcher. It runs on any distro with glibc 2.35 or newer (Ubuntu 22.04+, Debian 12+, Fedora 36+, Arch, and others), on Wayland and X11. AppImageUpdate and Gear Lever can update it.
- **Windows:** `SaveSync-<version>-x86_64.exe`. No installer and no admin rights needed.
- **Android (DroidDeck):** `SaveSync-<version>-android.apk`. Android 8 or newer. See [Android and DroidDeck](#android-and-droiddeck).

## Before you start: turn off Windows Fast Startup

With Fast Startup on, Windows doesn't fully release the shared drive when it shuts down, so Linux mounts it **read-only** and saves silently stop syncing. SaveSync's health check warns you about this on both systems.

*Control Panel → Power Options → Choose what the power buttons do → Change settings that are currently unavailable →* untick **Turn on fast startup**, then shut down once.

## Quick start

1. **On either OS, open SaveSync** and pick a folder on the shared drive, for example `D:\GameSaves` on Windows or `/mnt/shared/GameSaves` on Linux. This is remembered per OS.
2. **Add a game** with **+ Add game**:
   - **Windows:** type the game's name. SaveSync suggests its save folder (from `%APPDATA%`, `%LOCALAPPDATA%`, `Documents\My Games`, `Saved Games`); use **Browse…** if it's elsewhere.
   - **Linux:** choose **Steam** or **Heroic** and pick the game from the list. SaveSync finds its Proton/Wine prefix, the Wine user and likely save folders for you. Start the game once first so the prefix exists. Use **Custom folder** for anything else.
3. **Check the preview.** It shows both copies (file count, size, newest file) and every step. If both sides already have saves, choose which copy to keep; the other one is backed up first. Then press **Link saves**.
4. **Do the same on the other OS** with the **same game name**. Both systems share one `sync_config.json`, so the list shows each game's status on both.

Close a game before switching OS, so it isn't writing its saves while you reboot.

## Finding saves automatically

Don't know where a game keeps its saves? Let SaveSync look.

- **One game:** in **+ Add game**, press **🔍 Scan for saves**. SaveSync searches the game's prefix (Linux) or your user folder (Windows): AppData, Documents and Saved Games, including folders several levels deep such as `AppData/LocalLow/<Studio>/<Game>`. The best match fills the save folder, and every match is listed with why it was picked, its size and when it last changed. With **Custom folder** you can also **Scan a folder…** of your choice.
- **Every game at once:** choose **☰ → Find saves for all games…** (or **🔍 Find saves automatically** when the list is empty). On Linux it scans each Steam and Heroic game that isn't linked yet; on Windows it scans your user folder and matches what it finds to games already set up on Linux. Tick the games you want and press **Link N selected**. Games already set up on the other OS keep their name, so both sides share one folder. A game with saves on both sides is left unticked: **Review…** opens it in Add game so you can choose which copy to keep. On Windows, other folders that look like saves are listed too; name one to link it.

The scan only reads files. It prefers folders named like the game, holding save-like files (`*.sav`, `save1.dat`, `slot0`, ...) or called `Saves`, and passes over caches, logs and big folders. It never follows links, and stops after a time limit. Native Linux games keep their saves outside any prefix, so add those with **Custom folder**.

## GitHub backup (optional)

Back the shared folder up to a private GitHub repository to keep a history of your saves, survive a dead drive, or move them to another PC.

1. [Create an empty **private** repository](https://github.com/new).
2. [Create a fine-grained token](https://github.com/settings/personal-access-tokens/new) with access to **only that repository** and **Contents: Read and write**.
3. In SaveSync open **GitHub backup…**, enter `owner/repository` and the token, and press **Connect**. SaveSync refuses public repositories.

Then press **Sync**, or turn on *Sync when SaveSync opens* and *Sync every N minutes*. A sync saves local changes as a new version, downloads changes from GitHub, merges them and uploads.

- **Conflicts:** if the same game changed here and on GitHub, SaveSync stops and asks which copy to keep, per game, showing when each was last changed. The other copy goes to `.backups`.
- **History:** *… → History and backups* on a game lists every synced version; **Restore** puts an old one back (backing up the current saves first).
- **The token** is kept in the system keychain (Windows Credential Manager, or GNOME Keyring/KWallet through the Secret Service). If no keychain is running, it goes to a file only you can read in the settings folder, never in the shared folder.
- **What's synced:** everything in the shared folder except `.backups/` and `sync_config.json` (which holds this PC's link paths). Files over 100 MB are refused (GitHub's limit).
- On Linux, syncing and linking wait while a program has files open in the shared folder, so a running game isn't caught mid-save.

## Android and DroidDeck

[DroidDeck](https://github.com/Droid-Deck/DroidDeck) runs Steam and Proton on Android handhelds. SaveSync for Android carries your saves between DroidDeck and your PCs through the [GitHub backup](#github-backup-optional): a game you sync on Windows or Linux shows up on the handheld, and saves made on the handheld go back to your PCs the next time they sync.

```
PC   shared folder  ──sync──►  private GitHub repo  ◄──sync──  Android  DroidDeck prefix
```

1. Set up the GitHub backup on a PC first, and sync once.
2. On the handheld, open SaveSync, enter the same repository and a token (a second fine-grained token for the same repository is a good idea, so you can revoke it alone), and press **Connect**.
3. Press **Allow access to DroidDeck**. Android's folder picker opens on DroidDeck's files (if it doesn't, choose **DroidDeck** in the picker's ☰ menu); keep its top folder and press **Use this folder**, then **Allow**. No root is needed: DroidDeck shares its files through the picker itself.
4. Every game on GitHub is listed. Press **Set up on this device** on one: SaveSync picks the game's DroidDeck prefix by its Steam name (non-Steam games added as shortcuts too) and finds the save folder inside it, preferring a folder that holds the same files as on GitHub. Check it, or browse or type the folder (relative to `C:\users\steamuser`; it can be one that doesn't exist yet), and press **Save and sync**.
5. Games that are only on the handheld can be added with **+ Add a game from DroidDeck**. Use the same name on your PCs and link it there as usual; SaveSync on the PC gets the files at its next sync.

Then press **Sync now** before and after playing, or turn on *Sync when SaveSync opens*. Close the game in DroidDeck before syncing.

- **How it works:** Android can't link folders across apps, so the handheld copies instead. A sync compares each game's files on the handheld, on GitHub and as they were at the last sync: changes on one side are copied to the other (uploads are one commit, like a PC's), and a game changed on both sides asks which copy to keep, showing when each changed.
- **Use this device's saves:** to make the handheld's copy win even where GitHub's is newer (you played on the PC, then want the handheld's progress back on it), press **Use this device's saves** on a game, or **Use this device's saves for every game…** below the list. GitHub's copy is replaced, and the commit reads "*Game* replaced with the Android saves". Your PCs take it at their next sync; if the game also changed on a PC, choose **GitHub** when it asks. A game with no saves on the handheld is refused, so this never empties GitHub.
- **Nothing is lost:** GitHub keeps every version, and before saves on the handheld are replaced SaveSync backs them up inside the app (the last ten per game). If a game's saves disappear from one side (a reset prefix, say), SaveSync asks instead of deleting them on the other.
- **The token** is encrypted with a key kept in Android's keystore, and the app's data is excluded from Android backups.
- **SD card libraries:** a Steam library on an SD card has its own `steamapps/compatdata`. Add it with **Add a library folder…**.
- The phone keeps no clone of the repository; it fetches only the games set up on it. The same files are skipped as on a PC (`.backups/`, `*.tmp`, ...), and files over 100 MB are refused.

## Command line

Everything in the app is also available from a terminal, as `savesync-cli`, `SaveSync.AppImage --cli` or `SaveSync.exe --cli` (shown as `savesync` below).

```text
savesync set-root /mnt/shared/GameSaves      # pick the shared folder
savesync detect                              # list Steam and Heroic games found
savesync scan --steam 367520                 # where does this game keep its saves?
savesync scan --all                          # saves of every game not linked here yet
savesync link Balatro --steam 2379780        # Proton prefix found automatically
savesync link Hades --heroic "Hades" --subpath AppData/Roaming/Hades
savesync link "Hollow Knight" --path "/path/to/save folder" --dry-run
savesync link Balatro --steam 2379780 --keep shared   # both sides have saves
savesync status                              # games and links on both OSes
savesync health                              # drive, Fast Startup, broken links
savesync unlink Balatro --copy-back          # remove the link, keep a copy
savesync github setup me/game-saves --sync-on-start --every 30
savesync github sync [--keep-local GAME] [--keep-remote GAME]
savesync github history Balatro
savesync github restore Balatro 1a2b3c4d
```

`link` shows the plan and asks before it changes anything; `--yes` skips the question for scripts. `SAVESYNC_GITHUB_TOKEN` overrides the stored token.

## Moving from the Python scripts

The app reads the same `sync_config.json` and the same per-OS settings file (`%APPDATA%\SaveSyncTool\settings.json`, `~/.config/save-sync/settings.json`), so your existing links keep working: open SaveSync and they are there. The old scripts are in [`legacy/`](legacy/). If you backed the shared folder up to git with the scripts, connect the same repository under **GitHub backup** and SaveSync carries on with that history, on the branch it already uses (often `master`).

Two small differences: the Linux save path is now relative to the prefix's *user* folder (`AppData/Roaming/Balatro` instead of `Roaming/Balatro`; the CLI accepts both), and new Windows links are junctions instead of symlinks. Junctions behave the same for games but need no admin rights or Developer Mode.

## Troubleshooting

| Symptom | Likely cause |
|---|---|
| Health check: *Shared drive is read-only* | Fast Startup is on, or Windows was hibernated. Turn it off and shut Windows down fully. |
| A game shows **link missing** | The game (or Steam/Heroic) recreated its save folder. Press **Repair**; your shared saves are safe. |
| The game doesn't see old saves after linking | Wrong save folder (`Roaming` vs `Local` vs `LocalLow`). Re-link and pick another suggestion. |
| No prefix found for a Linux game | Start the game once through Steam or Heroic, close it, then add it. |
| GitHub: *token can't push* | Give the token **Contents: Read and write** on that repository. |
| A game shows *not set up* on the other OS | You haven't linked it there yet, or used a different name. |
| Android: *No Steam games were found in that folder* | Pick DroidDeck's top folder in the picker (☰ → DroidDeck), not one inside it. Steam must be set up in DroidDeck. |
| Android: *has no prefix in DroidDeck* | Start the game once in DroidDeck, close it, then sync. |

## Limits

- Only for games that keep saves in one folder. Platform cloud saves and saves in the Windows registry aren't covered.
- Never run the same game on both systems at once (not possible when dual-booting, but it is with VMs).
- SaveSync only moves save files and makes links. It never touches game installs.

## Building from source

Needs Rust (stable) and a C compiler (libgit2 and, on Linux, OpenSSL are built in). The Android app needs JDK 17+ and the Android SDK (`ANDROID_HOME`).

```bash
cargo run -p savesync            # the app
cargo run -p savesync-cli -- status
cargo test --workspace
packaging/appimage/build-in-container.sh   # AppImage built in Ubuntu 22.04 (podman or docker)
cd android && ./gradlew test assembleDebug # the Android app
```

To try the Android app without a real repository, run `android/tools/fake_github.py --seed <folder>`, then `adb reverse tcp:8765 tcp:8765` and `./gradlew installDebug -Psavesync.apiBase=http://127.0.0.1:8765`, and connect to `test/saves` with any token. Only debug builds can be pointed elsewhere; release builds always use `https://api.github.com`.

Releases are built by GitHub Actions (`.github/workflows/ci.yml`) when a `v*` tag is pushed: tests on Ubuntu and Windows, then the AppImage (on Ubuntu 22.04), the Windows exe and the Android APK are attached to the release. The APK is signed with the key in the `SAVESYNC_KEYSTORE_BASE64` secret (with `SAVESYNC_KEYSTORE_PASSWORD`, `SAVESYNC_KEY_ALIAS` and `SAVESYNC_KEY_PASSWORD`); without it, with a throwaway debug key.

```
crates/core   the library: config, linking, Steam/Heroic detection, health checks, GitHub sync
crates/cli    savesync-cli (also reachable as `savesync --cli`)
crates/gui    the egui app
android/      the Android app (Kotlin, Jetpack Compose) for DroidDeck
packaging/    AppImage scripts and metadata
legacy/       the original Python scripts
```

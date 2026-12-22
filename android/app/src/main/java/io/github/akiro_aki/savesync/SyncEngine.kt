package io.github.akiro_aki.savesync

import android.content.ContentResolver
import android.net.Uri
import io.github.akiro_aki.savesync.core.FileMap
import io.github.akiro_aki.savesync.core.GitHash
import io.github.akiro_aki.savesync.core.Names
import io.github.akiro_aki.savesync.core.Planner
import io.github.akiro_aki.savesync.core.Planner.Action
import io.github.akiro_aki.savesync.github.GitHub
import io.github.akiro_aki.savesync.github.GitHubException
import io.github.akiro_aki.savesync.github.RemoteMovedException
import io.github.akiro_aki.savesync.storage.DocTree
import io.github.akiro_aki.savesync.storage.DroidDeck
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * Syncs the games set up on this phone with the GitHub repository the
 * desktop app backs up to. The repository holds one folder per game, the
 * same folders as the shared saves folder on Windows and Linux, so a game
 * linked there shows up here and the other way round.
 *
 * The phone can't link a prefix's save folder anywhere (DroidDeck's files are
 * private to it), so saves are copied: changes made on the phone are
 * uploaded as one commit, and changes from GitHub are written into the
 * prefix. Saves on the phone are backed up inside SaveSync before they are
 * replaced.
 */
class SyncEngine(
    private val store: Store,
    private val resolver: ContentResolver,
    private val github: GitHub,
    private val repo: String,
    private val branch: String,
    private val progress: (String) -> Unit = {},
) {
    enum class Status { UpToDate, Uploaded, Downloaded, Conflict, Error }

    data class ConflictInfo(
        val kind: Planner.Conflict,
        val phoneFiles: Int,
        val phoneNewest: Long,
        val githubFiles: Int,
        /** When the game last changed on GitHub, and from where (the commit message). */
        val githubWhen: Long?,
        val githubWhat: String?,
    )

    data class Outcome(val game: String, val status: Status, val detail: String, val conflict: ConflictInfo? = null)

    data class Report(val outcomes: List<Outcome>, val commit: String?) {
        val summary: String
            get() {
                val up = outcomes.filter { it.status == Status.Uploaded }.map { it.game }
                val down = outcomes.filter { it.status == Status.Downloaded }.map { it.game }
                val conflicts = outcomes.filter { it.status == Status.Conflict }.map { it.game }
                val errors = outcomes.filter { it.status == Status.Error }.map { it.game }
                val parts = buildList {
                    if (up.isNotEmpty()) add("uploaded ${up.joinToString()}")
                    if (down.isNotEmpty()) add("got updates for ${down.joinToString()}")
                    if (conflicts.isNotEmpty()) add("choose which copy to keep for ${conflicts.joinToString()}")
                    if (errors.isNotEmpty()) add("${errors.joinToString()} couldn't be synced (see below)")
                }
                return if (parts.isEmpty()) "Everything is up to date." else parts.joinToString().replaceFirstChar { it.uppercase() } + "."
            }
    }

    /** The games on GitHub: the repository's top-level folders. */
    fun remoteGames(): List<String> {
        val head = github.branchHead(repo, branch) ?: return emptyList()
        val tree = github.tree(repo, github.commitTree(repo, head), recursive = false)
        return tree.entries.filter { it.type == "tree" && !it.path.startsWith(".") && Names.gameNameProblem(it.path) == null }
            .map { it.path }
    }

    /**
     * [overrides]: games whose copy on this device replaces GitHub's, whatever
     * changed where ("Use this device's saves").
     */
    fun sync(games: List<GameLink>, resolutions: Map<String, Planner.Resolution>, overrides: Set<String> = emptySet()): Report {
        repeat(3) {
            try {
                return attempt(games, resolutions, overrides)
            } catch (e: RemoteMovedException) {
                progress("GitHub changed during the sync; starting again…")
            }
        }
        throw GitHubException("GitHub kept changing while syncing. Wait for the other computer to finish, then sync again.")
    }

    private class LocalFile(val entry: DocTree.Entry, val sha: String)

    private class Local(val tree: DocTree, val userDirId: String, val saveDirId: String?, val files: Map<String, LocalFile>) {
        val map: FileMap get() = files.mapValues { it.value.sha }
    }

    private class Prepared(val link: GameLink, val local: Local, val remote: FileMap, val action: Action, val forced: Boolean = false)

    private fun attempt(games: List<GameLink>, resolutions: Map<String, Planner.Resolution>, overrides: Set<String>): Report {
        progress("Checking the GitHub repository…")
        val info = github.verifyBackupRepo(repo)
        val head = headOrCreate(info)
        val rootTree = github.commitTree(repo, head)
        val top = github.tree(repo, rootTree, recursive = false)

        val outcomes = ArrayList<Outcome>()
        val prepared = ArrayList<Prepared>()
        for (link in games) {
            try {
                progress("Reading ${link.name}…")
                val local = readLocal(link)
                val remote = readRemote(top, link.name)
                if (link.name in overrides) {
                    val action = Planner.overrideWithPhone(local.map, remote)
                        ?: throw IllegalStateException("This device has no saves for ${link.name}, so there is nothing to upload. Nothing was changed.")
                    prepared += Prepared(link, local, remote, action, forced = true)
                    continue
                }
                val base = store.base(link.name)
                val d = Planner.decide(local.map, remote, base)
                val action = if (d.action == Action.Conflict) resolutions[link.name]?.let(Planner::resolve) else d.action
                if (action == null) {
                    outcomes += Outcome(link.name, Status.Conflict, conflictText(d.conflict!!), conflictInfo(d.conflict, local, remote, link.name))
                } else {
                    prepared += Prepared(link, local, remote, action)
                }
            } catch (e: Exception) {
                outcomes += Outcome(link.name, Status.Error, e.message ?: e.javaClass.simpleName)
            }
        }

        // Upload first, as one commit. If GitHub moved on meanwhile, nothing
        // on the phone has changed yet and the whole sync starts again.
        val pushes = prepared.filter { it.action == Action.Push }
        var commit: String? = null
        if (pushes.isNotEmpty()) {
            val changes = ArrayList<GitHub.TreeChange>()
            for (p in pushes) {
                progress("Uploading ${p.link.name}…")
                for ((rel, f) in p.local.files) {
                    if (p.remote[rel] == f.sha) continue
                    val bytes = p.local.tree.openRead(f.entry.id).use { it.readBytes() }
                    if (GitHash.blob(bytes) != f.sha) throw IllegalStateException("${p.link.name}/$rel changed while syncing; close the game and sync again")
                    changes += GitHub.TreeChange("${p.link.name}/$rel", github.createBlob(repo, bytes))
                }
                for (rel in p.remote.keys - p.local.files.keys) changes += GitHub.TreeChange("${p.link.name}/$rel", null)
            }
            val newTree = github.createTree(repo, rootTree, changes)
            if (newTree != rootTree) {
                val what = pushes.map { it.link.name }.let { if (it.size > 4) "${it.size} games" else it.joinToString(", ") }
                val verb = if (pushes.all { it.forced }) "replaced with the Android saves" else "updated on Android"
                val msg = "$what $verb at ${SimpleDateFormat("yyyy-MM-dd HH:mm", Locale.ROOT).format(Date())}"
                val c = github.createCommit(repo, msg, newTree, head, AUTHOR)
                github.updateBranch(repo, branch, c)
                commit = msg
            }
            for (p in pushes) {
                store.setBase(p.link.name, p.local.map)
                val detail = if (p.forced) "Replaced GitHub's copy with this device's ${p.local.files.size} file(s)."
                else "Uploaded ${p.local.files.size} file(s) to GitHub."
                outcomes += Outcome(p.link.name, Status.Uploaded, detail)
            }
        }

        for (p in prepared.filter { it.action == Action.Pull }) {
            try {
                progress("Downloading ${p.link.name}…")
                val backup = pull(p)
                store.setBase(p.link.name, p.remote)
                outcomes += Outcome(
                    p.link.name, Status.Downloaded,
                    "Got ${p.remote.size} file(s) from GitHub." + if (backup != null) " This device's copy was backed up first." else "",
                )
            } catch (e: Exception) {
                outcomes += Outcome(p.link.name, Status.Error, e.message ?: e.javaClass.simpleName)
            }
        }

        for (p in prepared.filter { it.action == Action.UpToDate }) {
            store.setBase(p.link.name, p.local.map)
            outcomes += Outcome(p.link.name, Status.UpToDate, if (p.forced) "GitHub already has this device's saves." else "Up to date.")
        }

        val now = System.currentTimeMillis()
        for (o in outcomes) store.setLastSync(o.game, LastSync(now, o.detail, o.status != Status.Error && o.status != Status.Conflict))
        return Report(outcomes.sortedBy { it.game.lowercase() }, commit)
    }

    private fun headOrCreate(info: GitHub.RepoInfo): String {
        github.branchHead(repo, branch)?.let { return it }
        val defaultHead = github.branchHead(repo, info.defaultBranch)
        if (defaultHead == null) {
            progress("Setting up the empty repository…")
            val first = github.initEmptyRepo(repo, GITIGNORE, AUTHOR)
            if (branch == info.defaultBranch) return first
            github.createBranch(repo, branch, first)
            return first
        }
        github.createBranch(repo, branch, defaultHead)
        return defaultHead
    }

    private fun readRemote(top: GitHub.Tree, game: String): FileMap {
        val entry = top.entries.firstOrNull { it.path == game } ?: return emptyMap()
        if (entry.type != "tree") throw IllegalStateException("On GitHub, $game is a file, not a folder")
        val t = github.tree(repo, entry.sha, recursive = true)
        if (t.truncated) throw IllegalStateException("$game has too many files on GitHub to sync from this device")
        return t.entries.filter { it.type == "blob" && !Planner.isIgnored(it.path) }.associate { it.path to it.sha }
    }

    private fun readLocal(link: GameLink): Local {
        val treeUri = Uri.parse(link.treeUri)
        val granted = resolver.persistedUriPermissions.any { it.uri == treeUri && it.isReadPermission && it.isWritePermission }
        if (!granted) throw IllegalStateException("SaveSync no longer has access to DroidDeck's files. Grant it again on the main screen.")
        val tree = DocTree(resolver, treeUri)
        val root = if (link.steamRoot.isEmpty()) tree.stat(tree.rootId) else tree.resolve(tree.rootId, link.steamRoot)
        root ?: throw IllegalStateException("DroidDeck's Steam folder wasn't found (${link.steamRoot}). Is DroidDeck still installed?")
        val compat = tree.resolve(root.id, listOf("steamapps", "compatdata", link.compatId))
            ?: throw IllegalStateException("${link.title} has no prefix in DroidDeck. Start the game once in DroidDeck, close it, then sync.")
        val userDir = tree.resolve(compat.id, DroidDeck.PREFIX_USER_DIR.split('/'))
            ?: throw IllegalStateException("${link.title}'s prefix isn't set up yet. Start the game once in DroidDeck, close it, then sync.")
        val parts = Names.splitRelative(link.subpath) ?: throw IllegalStateException("The save folder ${link.subpath} isn't a valid path")
        val saveDir = tree.resolve(userDir.id, parts)
        if (saveDir != null && !saveDir.isDir) throw IllegalStateException("${link.subpath} is a file, not a folder")
        if (saveDir == null) return Local(tree, userDir.id, null, emptyMap())

        val walk = tree.walkFiles(saveDir.id)
        if (walk.truncated) throw IllegalStateException("${link.subpath} holds too many files to be a save folder. Pick the game's own folder.")
        val files = LinkedHashMap<String, LocalFile>()
        for ((rel, e) in walk.files) {
            if (Planner.isIgnored(rel)) continue
            if ((e.size ?: 0) > Planner.MAX_FILE_BYTES) throw IllegalStateException("$rel is over 100 MB, which GitHub refuses")
            val sha = e.size?.let { size -> tree.openRead(e.id).use { GitHash.blob(size, it) } }
                ?: tree.openRead(e.id).use { GitHash.blob(it.readBytes()) }
            files[rel] = LocalFile(e, sha)
        }
        return Local(tree, userDir.id, saveDir.id, files)
    }

    /** Writes GitHub's copy into the prefix. Returns the backup folder, if the phone had saves. */
    private fun pull(p: Prepared): File? {
        val local = p.local
        val tree = local.tree
        val backup = if (local.files.isNotEmpty()) backup(p.link.name, local) else null
        val saveDirId = local.saveDirId ?: tree.mkdirs(local.userDirId, Names.splitRelative(p.link.subpath)!!)
        // Deletions first, so a file that became a folder on GitHub is out of the way.
        for (rel in local.files.keys - p.remote.keys) tree.delete(local.files.getValue(rel).entry.id)
        val dirs = HashMap<String, String>()
        for ((rel, sha) in p.remote) {
            if (local.files[rel]?.sha == sha) continue
            val parts = rel.split('/')
            if (!parts.all(Names::safeComponent)) throw IllegalStateException("GitHub has a file with an unusable name: $rel")
            val dirKey = parts.dropLast(1).joinToString("/")
            val dirId = dirs.getOrPut(dirKey) { tree.mkdirs(saveDirId, parts.dropLast(1)) }
            val bytes = github.blob(repo, sha)
            if (GitHash.blob(bytes) != sha) throw IllegalStateException("$rel came from GitHub damaged; nothing else was changed")
            tree.writeFile(dirId, parts.last(), bytes)
        }
        return backup
    }

    private fun backup(game: String, local: Local): File {
        val stamp = SimpleDateFormat("yyyy-MM-dd_HH-mm-ss", Locale.ROOT).format(Date())
        val gameDir = File(store.backupsDir, game)
        val dest = File(gameDir, stamp)
        for ((rel, f) in local.files) {
            val out = File(dest, rel)
            out.parentFile?.mkdirs()
            local.tree.openRead(f.entry.id).use { input -> out.outputStream().use { input.copyTo(it) } }
        }
        // Keep the newest ten per game.
        gameDir.listFiles()?.filter { it.isDirectory }?.sortedByDescending { it.name }?.drop(KEEP_BACKUPS)?.forEach { it.deleteRecursively() }
        return dest
    }

    private fun conflictText(kind: Planner.Conflict) = when (kind) {
        Planner.Conflict.BothChanged -> "Changed on this device and on GitHub since the last sync."
        Planner.Conflict.FirstSync -> "Both this device and GitHub have saves, and they differ."
        Planner.Conflict.GoneOnPhone -> "The saves on this device are gone (was the game or its prefix reset?). GitHub still has them."
        Planner.Conflict.GoneOnGitHub -> "The game's folder was removed from GitHub. This device still has saves."
    }

    private fun conflictInfo(kind: Planner.Conflict, local: Local, remote: FileMap, game: String): ConflictInfo {
        val last = runCatching { github.lastCommitTouching(repo, branch, game) }.getOrNull()
        return ConflictInfo(
            kind, local.files.size, local.files.values.maxOfOrNull { it.entry.modified } ?: 0L,
            remote.size, last?.first, last?.second,
        )
    }

    companion object {
        const val AUTHOR = "SaveSync (Android)"
        const val KEEP_BACKUPS = 10
        /** What the desktop app writes into a new repository's .gitignore. */
        const val GITIGNORE = "# Managed by SaveSync\n.backups/\nsync_config.json\n.savesync-*\n*.tmp\n"
    }
}

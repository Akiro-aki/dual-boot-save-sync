package io.github.akiro_aki.savesync.storage

import android.net.Uri
import android.provider.DocumentsContract
import io.github.akiro_aki.savesync.core.Names
import io.github.akiro_aki.savesync.core.Vdf

/**
 * Where DroidDeck keeps Steam and its Proton prefixes, as seen through its
 * documents provider (`com.droiddeck.launcher.documents`, rooted at the app's
 * data folder):
 *
 * ```
 * files/linuxfs/root/.local/share/Steam                       the ARM64 Steam client
 * files/linuxfs/root/.droiddeck-x64/.local/share/Steam        the x86-64 Steam client
 *     steamapps/appmanifest_<id>.acf                           installed games (names)
 *     steamapps/compatdata/<id>/pfx/drive_c/users/steamuser    a game's Windows user folder
 *     userdata/<account>/config/shortcuts.vdf                  non-Steam games (names)
 * ```
 *
 * A Steam library on an SD card has the same `steamapps` layout and can be
 * added as another folder.
 */
object DroidDeck {
    const val PACKAGE = "com.droiddeck.launcher"
    const val AUTHORITY = "$PACKAGE.documents"

    /**
     * Where the folder picker opens: DroidDeck's root. (A document URI for its
     * top folder is ignored by the picker; the root URI is honoured.)
     */
    val pickerStart: Uri = DocumentsContract.buildRootUri(AUTHORITY, "app")

    /** Steam folders inside a granted tree, relative to its top, with a label. */
    private val STEAM_ROOTS = listOf(
        "files/linuxfs/root/.local/share/Steam" to "Steam",
        "files/linuxfs/root/.droiddeck-x64/.local/share/Steam" to "Steam (x86-64 client)",
        // The user picked a Steam folder or a library folder directly.
        "" to "Steam library",
    )

    const val PREFIX_USER_DIR = "pfx/drive_c/users/steamuser"

    data class SteamRoot(val tree: DocTree, val relative: String, val label: String, val id: String)

    /** A Proton prefix: one game's Windows. */
    data class Prefix(
        val root: SteamRoot,
        /** The compatdata folder name: a Steam appid, or a shortcut id (maybe signed). */
        val compatId: String,
        val title: String,
        val isShortcut: Boolean,
    )

    fun isDroidDeck(uri: Uri): Boolean = uri.authority == AUTHORITY

    fun steamRoots(tree: DocTree): List<SteamRoot> = STEAM_ROOTS.mapNotNull { (rel, label) ->
        val dir = if (rel.isEmpty()) tree.stat(tree.rootId) else tree.resolve(tree.rootId, rel)
        val compat = dir?.let { tree.resolve(it.id, listOf("steamapps", "compatdata")) }
        if (dir != null && compat?.isDir == true) SteamRoot(tree, rel, label, dir.id) else null
    }

    fun prefixes(root: SteamRoot): List<Prefix> {
        val tree = root.tree
        val steamapps = tree.child(root.id, "steamapps") ?: return emptyList()
        val compat = tree.child(steamapps.id, "compatdata") ?: return emptyList()
        val manifests = tree.list(steamapps.id).filter { !it.isDir && MANIFEST.matches(it.name) }
            .associateBy { MANIFEST.matchEntire(it.name)!!.groupValues[1] }
        val shortcuts = shortcuts(root)
        return tree.list(compat.id)
            .filter { it.isDir && ID.matches(it.name) && it.name != "0" }
            .mapNotNull { dir ->
                val id = dir.name
                val n = id.toLong()
                val isShortcut = n < 0 || n >= (1L shl 31)
                val title = if (isShortcut) {
                    shortcuts.firstOrNull { Vdf.sameShortcutId(id, it.appId) }?.name
                } else {
                    manifests[id]?.let { m -> readSmall(tree, m.id)?.let { Vdf.appManifestName(it.toString(Charsets.UTF_8)) } }
                }
                Prefix(root, id, title ?: if (isShortcut) "Non-Steam game $id" else "Steam app $id", isShortcut)
            }
            .sortedBy { it.title.lowercase() }
    }

    private fun shortcuts(root: SteamRoot): List<Vdf.Shortcut> {
        val tree = root.tree
        val userdata = tree.child(root.id, "userdata") ?: return emptyList()
        return tree.list(userdata.id).filter { it.isDir }.flatMap { account ->
            val file = tree.resolve(account.id, listOf("config", "shortcuts.vdf"))
            file?.let { readSmall(tree, it.id) }?.let(Vdf::shortcuts).orEmpty()
        }
    }

    private fun readSmall(tree: DocTree, id: String): ByteArray? =
        runCatching { tree.openRead(id).use { it.readBytes() } }.getOrNull()?.takeIf { it.size < 4 * 1024 * 1024 }

    /** The prefix's `C:\users\steamuser`, or null if the game hasn't been started yet. */
    fun userDir(prefix: Prefix): DocTree.Entry? {
        val tree = prefix.root.tree
        val compat = tree.resolve(prefix.root.id, listOf("steamapps", "compatdata", prefix.compatId)) ?: return null
        return tree.resolve(compat.id, PREFIX_USER_DIR.split('/'))
    }

    /** A folder in the prefix that may hold the game's saves. */
    data class Candidate(
        /** Relative to `C:\users\steamuser`, with `/`. */
        val relative: String,
        val id: String,
        val nameMatch: Boolean,
        /** Top-level names it shares with the game's folder on GitHub. */
        val sharedNames: Int,
        val files: Int,
        val bytes: Long,
        val newest: Long,
        val score: Int,
    )

    private val SAVE_PARENTS = listOf(
        "AppData/Roaming", "AppData/Local", "AppData/LocalLow", "Documents/My Games", "Documents", "Saved Games",
    )

    /** Folders that are never a game's saves. Also skips Wine's and DXVK/FEX caches. */
    private val NOISE = setOf(
        "microsoft", "temp", "packages", "wine", "openwith", "crashdumps", "connecteddevicesplatform",
        "d3dscache", "nvidia", "nvidia corporation", "amd", "intel", "comms", "virtualstore", "my games",
        "my music", "my pictures", "my videos", "desktop.ini", "programs", "history", "unity",
        "dxvk", "fex-emu", "vkd3d", "mesa_shader_cache", "steam", "cef", "unrealengine",
    )

    /**
     * Folders under the usual save places of [userDir], best first. A folder
     * named like [game] ranks high; one holding the same files as the game's
     * folder on GitHub ([githubNames], its top-level names) ranks higher.
     * `AppData/LocalLow/<Studio>/<Game>` (Unity) is looked into one level deeper.
     */
    fun candidates(tree: DocTree, userDir: DocTree.Entry, game: String, githubNames: Set<String>): List<Candidate> {
        val want = Names.normalize(game)
        val found = ArrayList<Candidate>()
        fun consider(dir: DocTree.Entry, relative: String, parentMatched: Boolean) {
            val n = Names.normalize(dir.name)
            val nameMatch = parentMatched || Names.looksAlike(n, want)
            val walk = tree.walkFiles(dir.id, maxEntries = 3000, maxDepth = 6)
            if (walk.files.isEmpty() && !nameMatch) return
            val top = tree.list(dir.id).map { it.name }.toSet()
            val shared = if (githubNames.isEmpty()) 0 else top.count { it in githubNames }
            val bytes = walk.files.sumOf { it.second.size ?: 0L }
            var score = 0
            if (nameMatch) score += 100
            if (githubNames.isNotEmpty()) score += 300 * shared / githubNames.size
            if (walk.files.isNotEmpty()) score += 10
            if (bytes > 200L * 1024 * 1024) score -= 80 // caches and installs are big; saves are small
            found += Candidate(
                relative, dir.id, nameMatch, shared, walk.files.size, bytes,
                walk.files.maxOfOrNull { it.second.modified } ?: 0L, score,
            )
        }
        for (parent in SAVE_PARENTS) {
            val p = tree.resolve(userDir.id, parent) ?: continue
            for (child in tree.list(p.id)) {
                if (!child.isDir || child.name.lowercase() in NOISE) continue
                val rel = "$parent/${child.name}"
                if (parent == "AppData/LocalLow" || parent == "AppData/Local") {
                    // Studio folders: look one level in for the game.
                    val inner = tree.list(child.id).filter { it.isDir && it.name.lowercase() !in NOISE }
                    val studioMatch = Names.looksAlike(Names.normalize(child.name), want)
                    for (g in inner) {
                        if (studioMatch || Names.looksAlike(Names.normalize(g.name), want)) {
                            consider(g, "$rel/${g.name}", parentMatched = false)
                        }
                    }
                }
                consider(child, rel, parentMatched = false)
            }
        }
        return found.sortedWith(compareByDescending<Candidate> { it.score }.thenBy { it.relative.length }).take(15)
    }

    private val MANIFEST = Regex("""appmanifest_(\d+)\.acf""")
    private val ID = Regex("""-?\d+""")
}

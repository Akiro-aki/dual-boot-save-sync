package io.github.akiro_aki.savesync

import android.app.Application
import android.content.Intent
import android.net.Uri
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import io.github.akiro_aki.savesync.core.Names
import io.github.akiro_aki.savesync.core.Planner
import io.github.akiro_aki.savesync.github.GitHub
import io.github.akiro_aki.savesync.storage.DocTree
import io.github.akiro_aki.savesync.storage.DroidDeck
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

data class TreeInfo(val uri: String, val label: String, val granted: Boolean, val steamRoots: List<String>)

data class Banner(val text: String, val error: Boolean, val warn: Boolean = false)

data class BrowseState(val path: List<String>, val dirs: List<String>?)

data class SetupState(
    val name: String,
    /** False when the game is already on GitHub: its folder name is fixed. */
    val nameEditable: Boolean,
    val prefixes: List<DroidDeck.Prefix>? = null,
    val filter: String = "",
    /** Showing the list of prefixes to pick from. */
    val choosing: Boolean = true,
    val selected: DroidDeck.Prefix? = null,
    /** Null while looking. */
    val candidates: List<DroidDeck.Candidate>? = null,
    val prefixReady: Boolean = true,
    val subpath: String = "",
    val browse: BrowseState? = null,
    val error: String? = null,
)

data class UiState(
    val repo: String? = null,
    val branch: String = "main",
    val hasToken: Boolean = false,
    val syncOnOpen: Boolean = false,
    val trees: List<TreeInfo> = emptyList(),
    val droidDeckInstalled: Boolean = false,
    /** The games on GitHub; null until loaded. */
    val remoteGames: List<String>? = null,
    val links: List<GameLink> = emptyList(),
    val lastSync: Map<String, LastSync> = emptyMap(),
    val outcomes: Map<String, SyncEngine.Outcome> = emptyMap(),
    val busy: String? = null,
    val banner: Banner? = null,
    val setup: SetupState? = null,
) {
    val connected get() = repo != null && hasToken
    val hasAccess get() = trees.any { it.granted && it.steamRoots.isNotEmpty() }
}

class AppViewModel(app: Application) : AndroidViewModel(app) {
    private val store = Store(app)
    private val resolver = app.contentResolver
    private val _state = MutableStateFlow(UiState())
    val state: StateFlow<UiState> = _state
    private var work: Job? = null
    private var setupJob: Job? = null

    init {
        reload()
        viewModelScope.launch {
            refreshTrees()
            if (_state.value.connected) {
                refreshRemote()
                if (store.syncOnOpen && store.games.isNotEmpty()) sync()
            }
        }
    }

    private fun reload() {
        val links = store.games
        _state.update {
            it.copy(
                repo = store.repo,
                branch = store.branch,
                hasToken = store.loadToken() != null,
                syncOnOpen = store.syncOnOpen,
                links = links,
                lastSync = links.mapNotNull { l -> store.lastSync(l.name)?.let { l.name to it } }.toMap(),
                droidDeckInstalled = isInstalled(DroidDeck.PACKAGE),
            )
        }
    }

    private fun isInstalled(pkg: String) = runCatching {
        getApplication<Application>().packageManager.getPackageInfo(pkg, 0)
    }.isSuccess

    fun dismissBanner() = _state.update { it.copy(banner = null) }

    private fun banner(text: String, error: Boolean = false, warn: Boolean = false) =
        _state.update { it.copy(banner = Banner(text, error, warn)) }

    /** Runs [block] off the main thread, one job at a time, showing [what] meanwhile. */
    private fun run(what: String, block: suspend () -> Unit) {
        if (work?.isActive == true) return
        work = viewModelScope.launch {
            _state.update { it.copy(busy = what, banner = null) }
            try {
                withContext(Dispatchers.IO) { block() }
            } catch (e: Exception) {
                banner(e.message ?: e.javaClass.simpleName, error = true)
            } finally {
                _state.update { it.copy(busy = null) }
            }
        }
    }

    private fun github(): GitHub? = store.loadToken()?.let(::GitHub)

    // ---- GitHub

    fun connect(repoInput: String, token: String, branchInput: String) {
        val repo = GitHub.parseRepo(repoInput)
        if (repo == null) {
            banner("Use the form owner/repository, for example me/game-saves.", error = true)
            return
        }
        val useToken = token.trim().ifEmpty { store.loadToken() ?: "" }
        if (useToken.isEmpty()) {
            banner("Paste a GitHub token first.", error = true)
            return
        }
        run("Checking $repo…") {
            val info = GitHub(useToken).verifyBackupRepo(repo)
            store.saveToken(useToken)
            store.repo = info.fullName
            store.branch = branchInput.trim().ifEmpty { info.defaultBranch }
            reload()
            banner("Connected to ${info.fullName} (${store.branch}).")
            loadRemote()
        }
    }

    fun disconnect() {
        store.deleteToken()
        store.repo = null
        reload()
        _state.update { it.copy(remoteGames = null) }
    }

    fun setSyncOnOpen(on: Boolean) {
        store.syncOnOpen = on
        reload()
    }

    fun refreshRemote() = run("Looking at GitHub…") { loadRemote() }

    private fun loadRemote() {
        val gh = github() ?: return
        val repo = store.repo ?: return
        val games = SyncEngine(store, resolver, gh, repo, store.branch).remoteGames()
        _state.update { it.copy(remoteGames = games.sortedBy(String::lowercase)) }
    }

    // ---- Access to DroidDeck's files

    fun onTreeGranted(uri: Uri?) {
        uri ?: return
        val flags = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        try {
            resolver.takePersistableUriPermission(uri, flags)
        } catch (e: SecurityException) {
            banner("Android didn't let SaveSync keep access to that folder.", error = true)
            return
        }
        store.trees = (store.trees - uri.toString()) + uri.toString()
        viewModelScope.launch {
            refreshTrees()
            val info = _state.value.trees.firstOrNull { it.uri == uri.toString() }
            if (info?.steamRoots.isNullOrEmpty()) {
                banner(
                    "No Steam games were found in that folder. Choose DroidDeck in the picker's menu and keep its " +
                        "top folder selected, or pick a Steam library folder that holds steamapps.",
                    error = true,
                )
            } else {
                banner("SaveSync can see ${info!!.label}'s games.")
            }
        }
    }

    fun removeTree(uri: String) {
        runCatching {
            resolver.releasePersistableUriPermission(
                Uri.parse(uri), Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
            )
        }
        store.trees = store.trees - uri
        viewModelScope.launch { refreshTrees() }
    }

    private suspend fun refreshTrees() {
        val held = resolver.persistedUriPermissions.filter { it.isReadPermission && it.isWritePermission }.map { it.uri.toString() }.toSet()
        val infos = withContext(Dispatchers.IO) {
            store.trees.map { s ->
                val uri = Uri.parse(s)
                val granted = s in held
                val roots = if (granted) runCatching { DroidDeck.steamRoots(DocTree(resolver, uri)).map { it.label } }.getOrDefault(emptyList()) else emptyList()
                TreeInfo(s, if (DroidDeck.isDroidDeck(uri)) "DroidDeck" else (uri.lastPathSegment?.substringAfterLast(':') ?: s), granted, roots)
            }
        }
        _state.update { it.copy(trees = infos) }
    }

    // ---- Sync

    fun sync(only: String? = null, resolution: Planner.Resolution? = null) = runSync(only, resolution, override = false)

    /**
     * Uploads this device's saves for [only] (every game set up here when
     * null), replacing GitHub's copy even where GitHub is newer.
     */
    fun overrideWithDevice(only: String? = null) = runSync(only, null, override = true)

    private fun runSync(only: String?, resolution: Planner.Resolution?, override: Boolean) {
        val gh = github() ?: return banner("Connect GitHub first.", error = true)
        val repo = store.repo ?: return
        val games = store.games.filter { only == null || it.name == only }
        if (games.isEmpty()) return banner("Set up a game first.", error = true)
        val resolutions = if (only != null && resolution != null) mapOf(only to resolution) else emptyMap()
        val overrides = if (override) games.map { it.name }.toSet() else emptySet()
        run(if (override) "Uploading this device's saves…" else "Syncing…") {
            val engine = SyncEngine(store, resolver, gh, repo, store.branch) { msg -> _state.update { it.copy(busy = msg) } }
            val report = engine.sync(games, resolutions, overrides)
            _state.update { s -> s.copy(outcomes = s.outcomes + report.outcomes.associateBy { it.game }) }
            reload()
            banner(
                report.summary,
                error = report.outcomes.any { it.status == SyncEngine.Status.Error },
                warn = report.outcomes.any { it.status == SyncEngine.Status.Conflict },
            )
            runCatching { loadRemote() }
        }
    }

    fun unlink(name: String) {
        store.removeGame(name)
        _state.update { it.copy(outcomes = it.outcomes - name) }
        reload()
        banner("$name is no longer synced on this device. Its saves were left where they are.")
    }

    // ---- Setting a game up

    /** [name]: a game on GitHub, or null for a new one from DroidDeck. */
    fun startSetup(name: String?) {
        val existing = name?.let { n -> store.games.firstOrNull { it.name == n } }
        _state.update { it.copy(setup = SetupState(name = name ?: "", nameEditable = name == null, subpath = existing?.subpath ?: "")) }
        setupJob?.cancel()
        setupJob = viewModelScope.launch {
            val prefixes = withContext(Dispatchers.IO) { allPrefixes() }
            val pick = existing?.let { e -> prefixes.firstOrNull { it.root.tree.treeUri.toString() == e.treeUri && it.compatId == e.compatId } }
                ?: name?.let { n -> bestPrefixFor(n, prefixes) }
            updateSetup { it.copy(prefixes = prefixes) }
            if (pick != null) selectPrefix(pick, keepSubpath = existing != null)
        }
    }

    fun cancelSetup() {
        setupJob?.cancel()
        _state.update { it.copy(setup = null) }
    }

    private fun updateSetup(f: (SetupState) -> SetupState) = _state.update { s -> s.copy(setup = s.setup?.let(f)) }

    private fun allPrefixes(): List<DroidDeck.Prefix> =
        resolver.persistedUriPermissions.filter { it.isReadPermission && it.isWritePermission && it.uri.toString() in store.trees }
            .flatMap { p -> runCatching { DroidDeck.steamRoots(DocTree(resolver, p.uri)).flatMap(DroidDeck::prefixes) }.getOrDefault(emptyList()) }

    private fun bestPrefixFor(name: String, prefixes: List<DroidDeck.Prefix>): DroidDeck.Prefix? {
        val want = Names.normalize(name)
        return prefixes.firstOrNull { Names.normalize(it.title) == want }
            ?: prefixes.firstOrNull { Names.looksAlike(Names.normalize(it.title), want) || Names.looksAlike(want, Names.normalize(it.title)) }
    }

    fun setSetupName(name: String) = updateSetup { it.copy(name = name, error = null) }

    fun setSetupFilter(text: String) = updateSetup { it.copy(filter = text) }

    fun chooseAnotherPrefix() = updateSetup { it.copy(choosing = true, filter = "") }

    fun setSubpath(path: String) = updateSetup { it.copy(subpath = path, error = null) }

    fun selectPrefix(prefix: DroidDeck.Prefix, keepSubpath: Boolean = false) {
        val setup = _state.value.setup ?: return
        val gameName = setup.name.ifBlank { Names.cleanName(prefix.title) }
        updateSetup {
            it.copy(
                selected = prefix, candidates = null, browse = null, choosing = false, filter = "",
                name = if (it.nameEditable && it.name.isBlank()) Names.cleanName(prefix.title) else it.name,
                subpath = if (keepSubpath) it.subpath else "",
            )
        }
        setupJob?.cancel()
        setupJob = viewModelScope.launch {
            val (ready, candidates) = withContext(Dispatchers.IO) {
                val userDir = DroidDeck.userDir(prefix) ?: return@withContext false to emptyList()
                val githubNames = runCatching { remoteTopNames(gameName) }.getOrDefault(emptySet())
                true to DroidDeck.candidates(prefix.root.tree, userDir, gameName, githubNames)
            }
            updateSetup { s ->
                s.copy(
                    prefixReady = ready, candidates = candidates,
                    subpath = if (s.subpath.isBlank()) candidates.firstOrNull()?.relative ?: "" else s.subpath,
                )
            }
        }
    }

    /** The top-level names in the game's folder on GitHub, to recognise its save folder by content. */
    private fun remoteTopNames(game: String): Set<String> {
        val gh = github() ?: return emptySet()
        val repo = store.repo ?: return emptySet()
        val head = gh.branchHead(repo, store.branch) ?: return emptySet()
        val top = gh.tree(repo, gh.commitTree(repo, head), recursive = false)
        val entry = top.entries.firstOrNull { it.path == game && it.type == "tree" } ?: return emptySet()
        return gh.tree(repo, entry.sha, recursive = false).entries.map { it.path }.toSet()
    }

    fun saveSetup() {
        val s = _state.value.setup ?: return
        val prefix = s.selected ?: return updateSetup { it.copy(error = "Choose the game in DroidDeck.") }
        Names.gameNameProblem(s.name)?.let { p -> return updateSetup { it.copy(error = p) } }
        if (s.nameEditable && (_state.value.remoteGames.orEmpty().any { it.equals(s.name, ignoreCase = true) } ||
                store.games.any { it.name.equals(s.name, ignoreCase = true) })
        ) {
            return updateSetup { it.copy(error = "${s.name} already exists. Set it up from the list instead, or choose another name.") }
        }
        val parts = Names.splitRelative(s.subpath)
        if (parts.isNullOrEmpty()) return updateSetup { it.copy(error = "Choose the save folder, for example AppData/Roaming/${s.name}.") }
        val clash = store.games.firstOrNull {
            it.name != s.name && it.treeUri == prefix.root.tree.treeUri.toString() && it.compatId == prefix.compatId &&
                overlaps(Names.splitRelative(it.subpath).orEmpty(), parts)
        }
        if (clash != null) return updateSetup { it.copy(error = "That folder overlaps ${clash.name}'s save folder (${clash.subpath}).") }
        store.putGame(
            GameLink(s.name, prefix.root.tree.treeUri.toString(), prefix.root.relative, prefix.compatId, prefix.title, parts.joinToString("/"))
        )
        store.setBase(s.name, null) // a new place: the first sync compares both sides afresh
        _state.update { it.copy(setup = null) }
        reload()
        sync(only = s.name)
    }

    private fun overlaps(a: List<String>, b: List<String>): Boolean {
        val n = minOf(a.size, b.size)
        return a.take(n).map(String::lowercase) == b.take(n).map(String::lowercase)
    }

    // ---- Browsing a prefix for the save folder

    fun browse(path: List<String>) {
        val prefix = _state.value.setup?.selected ?: return
        updateSetup { it.copy(browse = BrowseState(path, null)) }
        viewModelScope.launch {
            val dirs = withContext(Dispatchers.IO) {
                val userDir = DroidDeck.userDir(prefix) ?: return@withContext emptyList()
                val tree = prefix.root.tree
                val dir = tree.resolve(userDir.id, path) ?: return@withContext emptyList()
                tree.list(dir.id).filter { it.isDir }.map { it.name }.sortedBy(String::lowercase)
            }
            updateSetup { s -> if (s.browse?.path == path) s.copy(browse = BrowseState(path, dirs)) else s }
        }
    }

    fun closeBrowse(choose: Boolean) = updateSetup { s ->
        val b = s.browse
        if (choose && b != null && b.path.isNotEmpty()) s.copy(browse = null, subpath = b.path.joinToString("/")) else s.copy(browse = null)
    }
}

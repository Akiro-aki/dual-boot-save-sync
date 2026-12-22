package io.github.akiro_aki.savesync.ui

import android.text.format.DateUtils
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.akiro_aki.savesync.AppViewModel
import io.github.akiro_aki.savesync.GameLink
import io.github.akiro_aki.savesync.SetupState
import io.github.akiro_aki.savesync.SyncEngine
import io.github.akiro_aki.savesync.UiState
import io.github.akiro_aki.savesync.core.Planner
import io.github.akiro_aki.savesync.github.GitHub
import io.github.akiro_aki.savesync.storage.DroidDeck

@Composable
fun App(
    state: UiState,
    vm: AppViewModel,
    pickDroidDeck: () -> Unit,
    pickOther: () -> Unit,
    openUrl: (String) -> Unit,
    openDroidDeck: () -> Unit,
) {
    // The Surface sets the content colour, so text without a colour of its own is light.
    Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
    Box(
        Modifier.fillMaxSize().safeDrawingPadding().imePadding(),
        contentAlignment = Alignment.TopCenter,
    ) {
        Column(Modifier.widthIn(max = 760.dp).fillMaxSize()) {
            if (state.busy != null) {
                LinearProgressIndicator(Modifier.fillMaxWidth())
                Text(state.busy, Modifier.padding(horizontal = 20.dp, vertical = 6.dp), color = Palette.Weak, style = MaterialTheme.typography.bodySmall)
            }
            val setup = state.setup
            if (setup != null) {
                BackHandler { if (setup.browse != null) vm.closeBrowse(false) else vm.cancelSetup() }
                SetupScreen(setup, state, vm)
            } else {
                HomeScreen(state, vm, pickDroidDeck, pickOther, openUrl, openDroidDeck)
            }
        }
    }
    }
}

// ---------------------------------------------------------------- Home

@Composable
private fun HomeScreen(
    state: UiState,
    vm: AppViewModel,
    pickDroidDeck: () -> Unit,
    pickOther: () -> Unit,
    openUrl: (String) -> Unit,
    openDroidDeck: () -> Unit,
) {
    LazyColumn(
        Modifier.fillMaxSize(),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        item {
            Column(Modifier.padding(horizontal = 4.dp, vertical = 8.dp)) {
                Text("SaveSync", style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold)
                Text(
                    "Your PC game saves on DroidDeck. Games you sync on Windows or Linux come here through your private " +
                        "GitHub backup, and saves made here go back to them.",
                    color = Palette.Weak, style = MaterialTheme.typography.bodyMedium,
                )
            }
        }
        state.banner?.let { b -> item { BannerCard(b.text, b.error, b.warn, vm::dismissBanner) } }
        item { GitHubCard(state, vm, openUrl) }
        item { DroidDeckCard(state, vm, pickDroidDeck, pickOther, openDroidDeck) }
        if (state.connected && state.hasAccess) gamesSection(state, vm)
        item { Spacer(Modifier.height(24.dp)) }
    }
}

@Composable
private fun BannerCard(text: String, error: Boolean, warn: Boolean, dismiss: () -> Unit) {
    val color = when {
        error -> Palette.Err
        warn -> Palette.Warn
        else -> Palette.Ok
    }
    Card(
        colors = CardDefaults.cardColors(containerColor = color.copy(alpha = 0.12f)),
        border = BorderStroke(1.dp, color.copy(alpha = 0.45f)),
        modifier = Modifier.fillMaxWidth().clickable(onClick = dismiss),
    ) {
        Text(text, Modifier.padding(14.dp), color = MaterialTheme.colorScheme.onSurface)
    }
}

@Composable
private fun Section(title: String, subtitle: String? = null, content: @Composable ColumnScope.() -> Unit) {
    Card(
        colors = CardDefaults.cardColors(containerColor = Palette.Card, contentColor = Palette.Text),
        border = BorderStroke(1.dp, Palette.Stroke),
        shape = RoundedCornerShape(14.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            if (subtitle != null) Text(subtitle, color = Palette.Weak, style = MaterialTheme.typography.bodyMedium)
            content()
        }
    }
}

@Composable
private fun Chip(text: String, color: Color) {
    Text(
        text,
        Modifier.background(color.copy(alpha = 0.16f), RoundedCornerShape(50)).padding(horizontal = 10.dp, vertical = 3.dp),
        color = color, style = MaterialTheme.typography.labelMedium,
    )
}

@Composable
private fun GitHubCard(state: UiState, vm: AppViewModel, openUrl: (String) -> Unit) {
    var editing by rememberSaveable { mutableStateOf(false) }
    if (state.connected && !editing) {
        Section("GitHub backup") {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Chip("Connected", Palette.Ok)
                Text("${state.repo} · ${state.branch}", fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodyMedium)
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Sync when SaveSync opens", Modifier.weight(1f))
                Switch(checked = state.syncOnOpen, onCheckedChange = vm::setSyncOnOpen)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(onClick = { editing = true }) { Text("Change…") }
                TextButton(onClick = vm::disconnect) { Text("Disconnect") }
            }
        }
        return
    }
    var repo by rememberSaveable { mutableStateOf(state.repo ?: "") }
    var token by rememberSaveable { mutableStateOf("") }
    var branch by rememberSaveable { mutableStateOf(if (state.repo != null) state.branch else "") }
    Section(
        "GitHub backup",
        "Use the same private repository as SaveSync on your PC (☰ → GitHub backup there). Make a fine-grained token " +
            "for just that repository, with Contents: Read and write.",
    ) {
        OutlinedTextField(repo, { repo = it }, Modifier.fillMaxWidth(), label = { Text("Repository") }, placeholder = { Text("me/game-saves") }, singleLine = true)
        OutlinedTextField(
            token, { token = it }, Modifier.fillMaxWidth(), singleLine = true,
            label = { Text(if (state.hasToken) "Token (leave empty to keep the saved one)" else "Token") },
            visualTransformation = PasswordVisualTransformation(),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
        )
        OutlinedTextField(branch, { branch = it }, Modifier.fillMaxWidth(), label = { Text("Branch") }, placeholder = { Text("the repository's default") }, singleLine = true)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = { vm.connect(repo, token, branch); token = ""; editing = false }, enabled = state.busy == null) { Text("Connect") }
            if (editing) TextButton(onClick = { editing = false }) { Text("Cancel") }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            TextButton(onClick = { openUrl(GitHub.TOKEN_HELP_URL) }) { Text("Make a token") }
            TextButton(onClick = { openUrl(GitHub.NEW_REPO_URL) }) { Text("New repository") }
        }
    }
}

@Composable
private fun DroidDeckCard(state: UiState, vm: AppViewModel, pickDroidDeck: () -> Unit, pickOther: () -> Unit, openDroidDeck: () -> Unit) {
    val granted = state.trees.filter { it.granted }
    if (!state.hasAccess) {
        Section(
            "DroidDeck",
            if (state.droidDeckInstalled) {
                "SaveSync reads and writes saves inside DroidDeck's Proton prefixes through Android's folder picker. " +
                    "No root needed. Press the button, choose DroidDeck if the picker doesn't open on it, keep its " +
                    "top folder, and press Use this folder."
            } else {
                "DroidDeck isn't installed on this device. Install it, start a game once so its prefix exists, then " +
                    "come back. You can also pick a Steam library folder instead."
            },
        ) {
            Button(onClick = pickDroidDeck) { Text("Allow access to DroidDeck") }
            TextButton(onClick = pickOther) { Text("Pick another Steam library folder…") }
            state.trees.filter { !it.granted || it.steamRoots.isEmpty() }.forEach { t ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        "${t.label}: " + if (!t.granted) "access was removed" else "no Steam games found",
                        Modifier.weight(1f), color = Palette.Warn, style = MaterialTheme.typography.bodySmall,
                    )
                    TextButton(onClick = { vm.removeTree(t.uri) }) { Text("Remove") }
                }
            }
        }
        return
    }
    Section("DroidDeck") {
        for (t in granted) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(t.label)
                    Text(
                        if (t.steamRoots.isEmpty()) "No Steam games found here" else t.steamRoots.joinToString(" · "),
                        color = if (t.steamRoots.isEmpty()) Palette.Warn else Palette.Weak, style = MaterialTheme.typography.bodySmall,
                    )
                }
                TextButton(onClick = { vm.removeTree(t.uri) }) { Text("Remove") }
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (state.droidDeckInstalled) OutlinedButton(onClick = openDroidDeck) { Text("Open DroidDeck") }
            TextButton(onClick = pickOther) { Text("Add a library folder…") }
        }
        Text(
            "Close a game in DroidDeck before syncing it, so it isn't writing its saves meanwhile.",
            color = Palette.Weak, style = MaterialTheme.typography.bodySmall,
        )
    }
}

private fun LazyListScope.gamesSection(state: UiState, vm: AppViewModel) {
    val linked = state.links.associateBy { it.name }
    val names = (state.remoteGames.orEmpty() + linked.keys).distinct().sortedBy { it.lowercase() }
    item {
        Row(Modifier.fillMaxWidth().padding(top = 6.dp, start = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Text("Games", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)
            TextButton(onClick = vm::refreshRemote, enabled = state.busy == null) { Text("Refresh") }
            Button(onClick = { vm.sync() }, enabled = state.busy == null && state.links.isNotEmpty()) { Text("Sync now") }
        }
    }
    if (names.isEmpty()) {
        item {
            Text(
                if (state.remoteGames == null) "Loading the games on GitHub…" else
                    "No games on GitHub yet. Sync a game with SaveSync on your PC, or add one from DroidDeck.",
                Modifier.padding(horizontal = 4.dp), color = Palette.Weak,
            )
        }
    }
    items(names, key = { it }) { name -> GameRow(name, linked[name], state, vm) }
    item {
        OutlinedButton(onClick = { vm.startSetup(null) }, enabled = state.busy == null, modifier = Modifier.fillMaxWidth()) {
            Text("+ Add a game from DroidDeck")
        }
    }
    if (state.links.size > 1) item {
        var confirm by remember { mutableStateOf(false) }
        TextButton(onClick = { confirm = true }, enabled = state.busy == null, modifier = Modifier.fillMaxWidth()) {
            Text("Use this device's saves for every game…")
        }
        if (confirm) OverrideDialog(null, { confirm = false }) { confirm = false; vm.overrideWithDevice() }
    }
}

@Composable
private fun GameRow(name: String, link: GameLink?, state: UiState, vm: AppViewModel) {
    val outcome = state.outcomes[name]
    val last = state.lastSync[name]
    var confirmUnlink by remember { mutableStateOf(false) }
    var confirmOverride by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    Card(
        colors = CardDefaults.cardColors(containerColor = Palette.Card, contentColor = Palette.Text),
        border = BorderStroke(1.dp, if (outcome?.status == SyncEngine.Status.Conflict) Palette.Warn.copy(alpha = 0.6f) else Palette.Stroke),
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(name, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                when {
                    link == null -> Chip("Not set up here", Palette.Weak)
                    outcome?.status == SyncEngine.Status.Conflict -> Chip("Choose a copy", Palette.Warn)
                    outcome?.status == SyncEngine.Status.Error || last?.ok == false && outcome == null -> Chip("Problem", Palette.Err)
                    last != null -> Chip("Synced", Palette.Ok)
                    else -> Chip("Not synced yet", Palette.Accent)
                }
            }
            if (link != null) {
                Text("${link.title} · C:\\users\\steamuser\\${link.subpath.replace('/', '\\')}", color = Palette.Weak, style = MaterialTheme.typography.bodySmall)
            }
            val detail = outcome?.detail ?: last?.let { l ->
                "${l.summary} (${DateUtils.getRelativeTimeSpanString(l.time)})"
            }
            if (detail != null) Text(detail, style = MaterialTheme.typography.bodyMedium)
            val c = outcome?.conflict
            if (outcome?.status == SyncEngine.Status.Conflict && c != null) ConflictChoice(name, c, vm, state.busy == null)
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                if (link == null) {
                    Button(onClick = { vm.startSetup(name) }, enabled = state.busy == null) { Text("Set up on this device") }
                } else {
                    TextButton(onClick = { vm.sync(only = name) }, enabled = state.busy == null) { Text("Sync") }
                    TextButton(onClick = { confirmOverride = true }, enabled = state.busy == null) { Text("Use this device's saves") }
                    Box {
                        TextButton(onClick = { menu = true }, enabled = state.busy == null) { Text("More") }
                        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                            DropdownMenuItem(text = { Text("Change folder") }, onClick = { menu = false; vm.startSetup(name) })
                            DropdownMenuItem(text = { Text("Stop syncing") }, onClick = { menu = false; confirmUnlink = true })
                        }
                    }
                }
            }
        }
    }
    if (confirmOverride) OverrideDialog(name, { confirmOverride = false }) { confirmOverride = false; vm.overrideWithDevice(name) }
    if (confirmUnlink) {
        AlertDialog(
            onDismissRequest = { confirmUnlink = false },
            title = { Text("Stop syncing $name here?") },
            text = { Text("Its saves stay in DroidDeck and on GitHub. Nothing is deleted.") },
            confirmButton = { TextButton(onClick = { confirmUnlink = false; vm.unlink(name) }) { Text("Stop syncing") } },
            dismissButton = { TextButton(onClick = { confirmUnlink = false }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun ConflictChoice(name: String, c: SyncEngine.ConflictInfo, vm: AppViewModel, enabled: Boolean) {
    fun ago(t: Long) = if (t > 0) DateUtils.getRelativeTimeSpanString(t).toString() else "unknown"
    Column(
        Modifier.fillMaxWidth().background(Palette.CardHi, RoundedCornerShape(10.dp)).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text("This device: ${c.phoneFiles} file(s), newest changed ${ago(c.phoneNewest)}", style = MaterialTheme.typography.bodySmall)
        Text(
            "GitHub: ${c.githubFiles} file(s)" + (c.githubWhen?.let { ", last changed ${ago(it)}" } ?: "") +
                (c.githubWhat?.let { " — “$it”" } ?: ""),
            style = MaterialTheme.typography.bodySmall,
        )
        Text(
            "The copy you don't keep stays recoverable: GitHub keeps every version, and this device's copy is backed up inside SaveSync first.",
            color = Palette.Weak, style = MaterialTheme.typography.bodySmall,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton(onClick = { vm.sync(name, Planner.Resolution.KeepPhone) }, enabled = enabled) {
                Text(if (c.kind == Planner.Conflict.GoneOnPhone) "Keep it empty" else "Keep this device's")
            }
            OutlinedButton(onClick = { vm.sync(name, Planner.Resolution.KeepGitHub) }, enabled = enabled) {
                Text(if (c.kind == Planner.Conflict.GoneOnGitHub) "Remove here too" else "Keep GitHub's")
            }
        }
    }
}

/** Confirms "Use this device's saves" for [name], or for every game set up here when null. */
@Composable
private fun OverrideDialog(name: String?, dismiss: () -> Unit, confirm: () -> Unit) {
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text(if (name != null) "Use this device's saves for $name?" else "Use this device's saves for every game?") },
        text = {
            Text(
                "GitHub's copy is replaced with the saves on this device, even if GitHub's is newer. " +
                    "Your PC takes this copy at its next sync. If the game also changed on the PC, SaveSync there " +
                    "asks which copy to keep: choose GitHub.\n\n" +
                    "GitHub keeps every earlier version, so the old saves can still be restored from the game's " +
                    "History and backups on the PC.",
            )
        },
        confirmButton = { TextButton(onClick = confirm) { Text("Replace GitHub's copy") } },
        dismissButton = { TextButton(onClick = dismiss) { Text("Cancel") } },
    )
}

// ---------------------------------------------------------------- Setup

@Composable
private fun SetupScreen(s: SetupState, state: UiState, vm: AppViewModel) {
    LazyColumn(
        Modifier.fillMaxSize(),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item {
            Row(verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = vm::cancelSetup) { Text("← Back") }
                Text(
                    if (s.nameEditable) "Add a game" else "Set up ${s.name}",
                    style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold,
                )
            }
        }
        if (s.nameEditable) {
            item {
                OutlinedTextField(
                    s.name, vm::setSetupName, Modifier.fillMaxWidth(), singleLine = true, label = { Text("Game name") },
                    supportingText = { Text("Use the same name on your PCs, so they find the same folder on GitHub.") },
                )
            }
        }
        item { Text("1. The game in DroidDeck", style = MaterialTheme.typography.titleMedium) }
        val prefixes = s.prefixes
        when {
            prefixes == null -> item { Text("Looking through DroidDeck…", color = Palette.Weak) }
            prefixes.isEmpty() -> item {
                Text(
                    "No game prefixes found. Start the game once in DroidDeck (so Proton makes its prefix), close it, and come back.",
                    color = Palette.Warn,
                )
            }
            !s.choosing && s.selected != null -> item {
                Column {
                    PrefixRow(s.selected, selected = true) {}
                    TextButton(onClick = vm::chooseAnotherPrefix) { Text("Choose another game") }
                }
            }
            else -> {}
        }
        if (prefixes != null && prefixes.isNotEmpty() && (s.choosing || s.selected == null)) {
            item {
                OutlinedTextField(s.filter, vm::setSetupFilter, Modifier.fillMaxWidth(), singleLine = true, label = { Text("Search") })
            }
            val f = s.filter.trim().lowercase()
            items(prefixes.filter { f.isEmpty() || it.title.lowercase().contains(f) || it.compatId.contains(f) }, key = { it.root.label + it.compatId }) { p ->
                PrefixRow(p, selected = p == s.selected) { vm.selectPrefix(p) }
            }
        }
        if (s.selected != null && !s.choosing) {
            item { HorizontalDivider(color = Palette.Stroke) }
            item { Text("2. Its save folder", style = MaterialTheme.typography.titleMedium) }
            when {
                !s.prefixReady -> item {
                    Text("This prefix isn't set up yet. Start the game once in DroidDeck, close it, and come back.", color = Palette.Warn)
                }
                s.candidates == null -> item { Text("Looking for saves…", color = Palette.Weak) }
                s.candidates.isEmpty() -> item {
                    Text("No likely save folders found. Browse for it, or type where the game keeps its saves.", color = Palette.Weak)
                }
                else -> items(s.candidates, key = { it.relative }) { c ->
                    CandidateRow(c, selected = c.relative == s.subpath) { vm.setSubpath(c.relative) }
                }
            }
            if (s.prefixReady) {
                item {
                    OutlinedTextField(
                        s.subpath, vm::setSubpath, Modifier.fillMaxWidth(), singleLine = true,
                        label = { Text("Save folder, inside C:\\users\\steamuser") },
                        placeholder = { Text("AppData/Roaming/${s.name.ifBlank { "Game" }}") },
                        supportingText = { Text("It may not exist yet; it is made when saves come from GitHub.") },
                    )
                }
                item { OutlinedButton(onClick = { vm.browse(emptyList()) }) { Text("Browse the prefix…") } }
            }
        }
        s.error?.let { e -> item { Text(e, color = Palette.Err) } }
        item {
            Button(
                onClick = vm::saveSetup,
                enabled = state.busy == null && s.selected != null && s.subpath.isNotBlank() && s.name.isNotBlank(),
                modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
            ) { Text("Save and sync") }
        }
        item {
            Text(
                "The first sync compares this folder with GitHub. If both have saves and they differ, you choose which to keep; nothing is overwritten without a backup.",
                color = Palette.Weak, style = MaterialTheme.typography.bodySmall,
            )
        }
    }
    s.browse?.let { b -> BrowseDialog(b, vm) }
}

@Composable
private fun PrefixRow(p: DroidDeck.Prefix, selected: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick)
            .background(if (selected) Palette.CardHi else Color.Transparent, RoundedCornerShape(10.dp)).padding(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RadioButton(selected = selected, onClick = onClick)
        Column(Modifier.weight(1f)) {
            Text(p.title)
            Text(
                (if (p.isShortcut) "Non-Steam game" else "Steam ${p.compatId}") + " · ${p.root.label}",
                color = Palette.Weak, style = MaterialTheme.typography.bodySmall,
            )
        }
    }
}

@Composable
private fun CandidateRow(c: DroidDeck.Candidate, selected: Boolean, onClick: () -> Unit) {
    val reasons = buildList {
        if (c.sharedNames > 0) add("same files as on GitHub")
        if (c.nameMatch) add("named like the game")
        add(if (c.files == 0) "empty" else "${c.files} file(s), ${sizeText(c.bytes)}")
        if (c.newest > 0) add("changed ${DateUtils.getRelativeTimeSpanString(c.newest)}")
    }
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick)
            .background(if (selected) Palette.CardHi else Color.Transparent, RoundedCornerShape(10.dp)).padding(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RadioButton(selected = selected, onClick = onClick)
        Column(Modifier.weight(1f)) {
            Text(c.relative, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodyMedium)
            Text(reasons.joinToString(" · "), color = Palette.Weak, style = MaterialTheme.typography.bodySmall)
        }
    }
}

private fun sizeText(bytes: Long): String = when {
    bytes < 1024 -> "$bytes B"
    bytes < 1024 * 1024 -> "${bytes / 1024} KB"
    else -> "%.1f MB".format(bytes / 1024.0 / 1024.0)
}

@Composable
private fun BrowseDialog(b: io.github.akiro_aki.savesync.BrowseState, vm: AppViewModel) {
    AlertDialog(
        onDismissRequest = { vm.closeBrowse(false) },
        title = { Text("C:\\users\\steamuser\\" + b.path.joinToString("\\"), fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.titleSmall) },
        text = {
            LazyColumn(Modifier.height(360.dp)) {
                if (b.path.isNotEmpty()) {
                    item { BrowseItem("⬑ ..") { vm.browse(b.path.dropLast(1)) } }
                }
                val dirs = b.dirs
                if (dirs == null) {
                    item { Text("Loading…", color = Palette.Weak) }
                } else if (dirs.isEmpty()) {
                    item { Text("No folders here.", color = Palette.Weak) }
                } else {
                    items(dirs) { d -> BrowseItem("📁 $d") { vm.browse(b.path + d) } }
                }
            }
        },
        confirmButton = { TextButton(onClick = { vm.closeBrowse(true) }, enabled = b.path.isNotEmpty()) { Text("Use this folder") } },
        dismissButton = { TextButton(onClick = { vm.closeBrowse(false) }) { Text("Cancel") } },
    )
}

@Composable
private fun BrowseItem(text: String, onClick: () -> Unit) {
    Text(text, Modifier.fillMaxWidth().clickable(onClick = onClick).padding(vertical = 10.dp, horizontal = 4.dp), color = Palette.Text)
}

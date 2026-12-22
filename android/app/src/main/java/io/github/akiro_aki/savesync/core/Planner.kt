package io.github.akiro_aki.savesync.core

/** A game's files: path inside its save folder ("slot1/save.dat") → git blob id. */
typealias FileMap = Map<String, String>

/**
 * Decides what a sync does with one game, from three views of its files:
 * the phone's, GitHub's, and both as they were after the last sync here
 * (the base). Pure, so it can be tested without a phone or a network.
 */
object Planner {
    enum class Action { UpToDate, Push, Pull, Conflict }

    enum class Conflict {
        /** Changed on the phone and on GitHub since the last sync. */
        BothChanged,
        /** Both have saves, and this phone has never synced the game. */
        FirstSync,
        /** The phone's saves are gone (the game or its prefix was reset); GitHub still has them. */
        GoneOnPhone,
        /** GitHub no longer has the game; the phone still has saves. */
        GoneOnGitHub,
    }

    enum class Resolution { KeepPhone, KeepGitHub }

    data class Decision(val action: Action, val conflict: Conflict? = null)

    fun decide(local: FileMap, remote: FileMap, base: FileMap?): Decision {
        if (local == remote) return Decision(Action.UpToDate)
        if (base == null) {
            return when {
                local.isEmpty() -> Decision(Action.Pull)
                remote.isEmpty() -> Decision(Action.Push)
                else -> Decision(Action.Conflict, Conflict.FirstSync)
            }
        }
        // Emptying a side is never passed on by itself: a reset prefix would
        // otherwise delete the saves on GitHub, and from there on every PC.
        return when {
            local == base && remote.isEmpty() -> Decision(Action.Conflict, Conflict.GoneOnGitHub)
            local == base -> Decision(Action.Pull)
            remote == base && local.isEmpty() -> Decision(Action.Conflict, Conflict.GoneOnPhone)
            remote == base -> Decision(Action.Push)
            else -> Decision(Action.Conflict, Conflict.BothChanged)
        }
    }

    /** What a conflict turns into once someone chose which copy to keep. */
    fun resolve(resolution: Resolution): Action = when (resolution) {
        Resolution.KeepPhone -> Action.Push
        Resolution.KeepGitHub -> Action.Pull
    }

    /**
     * "Use this device's saves": GitHub gets the phone's copy whatever changed
     * where. Null when the phone has no saves, since uploading nothing would
     * delete the game from GitHub.
     */
    fun overrideWithPhone(local: FileMap, remote: FileMap): Action? = when {
        local.isEmpty() -> null
        local == remote -> Action.UpToDate
        else -> Action.Push
    }

    /**
     * Files never synced, the same as the .gitignore the desktop app writes:
     * `.backups/`, `sync_config.json`, `.savesync-*` and `*.tmp`, at any depth.
     */
    fun isIgnored(relativePath: String): Boolean {
        val parts = relativePath.split('/')
        val dirs = parts.dropLast(1)
        val name = parts.last()
        if (dirs.any { it == ".backups" }) return true
        return parts.any { it.startsWith(".savesync-") || it.endsWith(".tmp") } || name == "sync_config.json"
    }

    /** GitHub refuses files over 100 MB. */
    const val MAX_FILE_BYTES: Long = 100L * 1024 * 1024
}

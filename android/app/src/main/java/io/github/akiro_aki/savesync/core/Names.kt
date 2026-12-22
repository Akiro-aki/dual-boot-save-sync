package io.github.akiro_aki.savesync.core

/**
 * Game names and save paths. The rules match the desktop app
 * (crates/core/src/link.rs and detect.rs), because a game's name is the name of
 * its folder in the GitHub repository, which Windows and Linux check out too.
 */
object Names {
    private const val CONFIG_FILENAME = "sync_config.json"

    /** Null if [name] can be used as a game name, else why not. */
    fun gameNameProblem(name: String): String? {
        val n = name.trim()
        if (n.isEmpty()) return "The game name can't be empty."
        if (n != name) return "The game name can't start or end with spaces."
        if (n.startsWith('.')) return "The game name can't start with a dot."
        if (n.equals(CONFIG_FILENAME, ignoreCase = true)) return "That name is reserved."
        n.firstOrNull { it in "<>:\"/\\|?*" || it.isISOControl() }?.let {
            return "The game name can't contain '$it' (it has to work as a folder name on Windows and Linux)."
        }
        val stem = n.uppercase().substringBefore('.')
        if (stem in setOf("CON", "PRN", "AUX", "NUL") ||
            ((stem.startsWith("COM") || stem.startsWith("LPT")) && stem.length == 4 && stem[3].isDigit())
        ) {
            return "'$n' is a reserved name on Windows."
        }
        return null
    }

    /** Turns a store title like "Hades™" into a folder-safe game name. */
    fun cleanName(title: String): String =
        title.filterNot { it in "™®©" }
            .map { if (it in "<>:\"/\\|?*") ' ' else it }
            .joinToString("")
            .split(Regex("\\s+"))
            .filter { it.isNotEmpty() }
            .joinToString(" ")

    /** Letters and digits only, lower case: "Hollow Knight" → "hollowknight". */
    fun normalize(s: String): String = s.filter { it.isLetterOrDigit() }.lowercase()

    /** Is a folder or title called [a] named like the game [b]? Both normalized. */
    fun looksAlike(a: String, b: String): Boolean {
        if (a.length < 3 || b.length < 3) return false
        return a == b || a.contains(b) || (a.length >= 5 && a.length * 2 >= b.length && b.contains(a))
    }

    /**
     * Splits a relative save path ("AppData/Roaming/Balatro" or
     * "AppData\Roaming\Balatro") into its folders, or null if it would leave
     * the folder it is relative to.
     */
    fun splitRelative(path: String): List<String>? {
        val parts = path.replace('\\', '/').split('/').map { it.trim() }.filter { it.isNotEmpty() }
        if (parts.any { it == "." || it == ".." || it.any { c -> c.isISOControl() } }) return null
        return parts
    }

    /** One component of a path that came from GitHub, checked before it is written to disk. */
    fun safeComponent(name: String): Boolean =
        name.isNotEmpty() && name != "." && name != ".." && '/' !in name && '\\' !in name &&
            name.none { it.isISOControl() }
}

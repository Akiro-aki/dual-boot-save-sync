package io.github.akiro_aki.savesync.core

/** The two Steam file formats SaveSync reads to put names on prefixes. */
object Vdf {
    private val NAME = Regex("\"name\"\\s+\"((?:[^\"\\\\]|\\\\.)*)\"", RegexOption.IGNORE_CASE)

    /** The game's title from a text `appmanifest_<id>.acf`. */
    fun appManifestName(text: String): String? =
        NAME.find(text)?.groupValues?.get(1)?.replace("\\\"", "\"")?.replace("\\\\", "\\")?.takeIf { it.isNotBlank() }

    data class Shortcut(val appId: Long, val name: String)

    /**
     * The non-Steam games in a binary `shortcuts.vdf`. [Shortcut.appId] is the
     * unsigned 32-bit id; Steam names the prefix folder with either that or its
     * signed form, so match with [sameShortcutId].
     */
    fun shortcuts(bytes: ByteArray): List<Shortcut> {
        val root = runCatching { BinaryParser(bytes).parseMap() }.getOrNull() ?: return emptyList()
        val list = root.entries.firstOrNull { it.key.equals("shortcuts", ignoreCase = true) }?.value as? Map<*, *>
            ?: return emptyList()
        return list.values.mapNotNull { entry ->
            val m = (entry as? Map<*, *>)?.entries?.associate { (it.key as String).lowercase() to it.value } ?: return@mapNotNull null
            val id = (m["appid"] as? Int)?.toLong()?.and(0xFFFFFFFFL) ?: return@mapNotNull null
            val name = (m["appname"] as? String)?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            Shortcut(id, name)
        }
    }

    /** Does the compatdata folder [folder] (signed or unsigned) belong to the shortcut [appId]? */
    fun sameShortcutId(folder: String, appId: Long): Boolean {
        val n = folder.toLongOrNull() ?: return false
        return (n and 0xFFFFFFFFL) == (appId and 0xFFFFFFFFL)
    }

    private class BinaryParser(private val b: ByteArray) {
        private var i = 0

        fun parseMap(): Map<String, Any> {
            val out = LinkedHashMap<String, Any>()
            while (i < b.size) {
                val type = b[i++].toInt() and 0xFF
                if (type == 0x08) return out
                val key = cstring()
                out[key] = when (type) {
                    0x00 -> parseMap()
                    0x01 -> cstring()
                    0x02 -> int32()
                    0x07 -> { i += 8; 0L } // uint64, unused here
                    else -> error("unknown type $type")
                }
            }
            return out
        }

        private fun cstring(): String {
            val start = i
            while (i < b.size && b[i] != 0.toByte()) i++
            val s = String(b, start, i - start, Charsets.UTF_8)
            i++ // the terminator
            return s
        }

        private fun int32(): Int {
            require(i + 4 <= b.size)
            val v = (b[i].toInt() and 0xFF) or ((b[i + 1].toInt() and 0xFF) shl 8) or
                ((b[i + 2].toInt() and 0xFF) shl 16) or ((b[i + 3].toInt() and 0xFF) shl 24)
            i += 4
            return v
        }
    }
}

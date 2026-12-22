package io.github.akiro_aki.savesync.core

import java.io.InputStream
import java.security.MessageDigest

/**
 * Git's id for a file's content: SHA-1 of "blob <size>\0<bytes>". Comparing
 * these with the ids in the GitHub tree tells which files differ without
 * downloading anything.
 */
object GitHash {
    fun blob(bytes: ByteArray): String {
        val md = MessageDigest.getInstance("SHA-1")
        md.update("blob ${bytes.size}\u0000".toByteArray(Charsets.US_ASCII))
        md.update(bytes)
        return md.digest().toHex()
    }

    /**
     * Hashes a stream whose length is said to be [size]. Returns null if the
     * stream held a different number of bytes (the file changed, or its size
     * was reported wrongly); then read it whole and use [blob].
     */
    fun blob(size: Long, input: InputStream): String? {
        val md = MessageDigest.getInstance("SHA-1")
        md.update("blob $size\u0000".toByteArray(Charsets.US_ASCII))
        val buf = ByteArray(64 * 1024)
        var total = 0L
        while (true) {
            val n = input.read(buf)
            if (n < 0) break
            md.update(buf, 0, n)
            total += n
            if (total > size) return null
        }
        return if (total == size) md.digest().toHex() else null
    }

    private fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it) }
}

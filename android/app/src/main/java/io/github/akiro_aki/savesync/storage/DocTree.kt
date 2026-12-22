package io.github.akiro_aki.savesync.storage

import android.content.ContentResolver
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import io.github.akiro_aki.savesync.core.Names
import java.io.FileNotFoundException
import java.io.InputStream
import java.io.OutputStream

/**
 * A folder tree the user granted through the system picker (Storage Access
 * Framework). For DroidDeck that is its documents provider, which serves the
 * app's data folder, Proton prefixes included, without root.
 *
 * Everything is addressed by document id. DroidDeck's ids are absolute paths,
 * so a child's id can be built directly; any other provider (an SD card
 * library, say) is walked by listing folders.
 */
class DocTree(private val resolver: ContentResolver, val treeUri: Uri) {
    data class Entry(val id: String, val name: String, val isDir: Boolean, val size: Long?, val modified: Long)

    val rootId: String = DocumentsContract.getTreeDocumentId(treeUri)

    fun uri(id: String): Uri = DocumentsContract.buildDocumentUriUsingTree(treeUri, id)

    /** The document, or null if it doesn't exist or isn't readable. */
    fun stat(id: String): Entry? = try {
        resolver.query(uri(id), COLUMNS, null, null, null)?.use { c ->
            if (c.moveToFirst()) row(c) else null
        }
    } catch (e: Exception) {
        null // FileNotFound, or outside the granted tree
    }

    fun list(dirId: String): List<Entry> = try {
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, dirId)
        resolver.query(children, COLUMNS, null, null, null)?.use { c ->
            buildList { while (c.moveToNext()) add(row(c)) }
        } ?: emptyList()
    } catch (e: Exception) {
        emptyList()
    }

    fun child(dirId: String, name: String): Entry? {
        if (dirId.startsWith("/")) {
            // Path-shaped ids: try the obvious id first, and fall back to
            // listing if the provider spells it differently.
            stat("${dirId.trimEnd('/')}/$name")?.let { if (it.name == name) return it }
        }
        return list(dirId).firstOrNull { it.name == name }
    }

    /** Follows [parts] down from [dirId]. */
    fun resolve(dirId: String, parts: List<String>): Entry? {
        var cur = stat(dirId) ?: return null
        for (p in parts) {
            if (!cur.isDir) return null
            cur = child(cur.id, p) ?: return null
        }
        return cur
    }

    fun resolve(dirId: String, relative: String): Entry? = Names.splitRelative(relative)?.let { resolve(dirId, it) }

    /** Like [resolve], creating missing folders. Returns the last folder's id. */
    fun mkdirs(dirId: String, parts: List<String>): String {
        var cur = dirId
        for (p in parts) {
            require(Names.safeComponent(p)) { "unsafe folder name '$p'" }
            val existing = child(cur, p)
            cur = when {
                existing == null -> create(cur, Document.MIME_TYPE_DIR, p)
                existing.isDir -> existing.id
                else -> throw FileNotFoundException("$p is a file, not a folder")
            }
        }
        return cur
    }

    private fun create(parentId: String, mime: String, name: String): String {
        val made = DocumentsContract.createDocument(resolver, uri(parentId), mime, name)
            ?: throw FileNotFoundException("couldn't create $name")
        val id = DocumentsContract.getDocumentId(made)
        // Providers rename on a clash ("name (2)"); that must never happen here.
        val actual = stat(id)?.name
        if (actual != null && actual != name) {
            runCatching { DocumentsContract.deleteDocument(resolver, made) }
            throw FileNotFoundException("couldn't create $name (the folder already holds something by that name)")
        }
        return id
    }

    /** Replaces the file [name] in [dirId] with [bytes], creating it if needed. */
    fun writeFile(dirId: String, name: String, bytes: ByteArray) {
        require(Names.safeComponent(name)) { "unsafe file name '$name'" }
        val existing = child(dirId, name)
        if (existing?.isDir == true) throw FileNotFoundException("$name is a folder, not a file")
        val id = existing?.id ?: create(dirId, "application/octet-stream", name)
        openWrite(id).use { it.write(bytes) }
    }

    fun openRead(id: String): InputStream =
        resolver.openInputStream(uri(id)) ?: throw FileNotFoundException("couldn't open $id")

    /** "wt": truncate, or a shorter file would keep the old file's tail. */
    fun openWrite(id: String): OutputStream =
        resolver.openOutputStream(uri(id), "wt") ?: throw FileNotFoundException("couldn't write $id")

    fun delete(id: String) {
        if (!DocumentsContract.deleteDocument(resolver, uri(id))) throw FileNotFoundException("couldn't delete $id")
    }

    /**
     * Every file under [dirId] with its path relative to it ("slot1/save.dat").
     * Stops after [maxEntries] so a wrong folder (a whole prefix) can't take
     * forever; [truncated] in the result says so.
     */
    fun walkFiles(dirId: String, maxEntries: Int = 20_000, maxDepth: Int = 16): Walk {
        val out = ArrayList<Pair<String, Entry>>()
        var seen = 0
        var truncated = false
        fun go(id: String, prefix: String, depth: Int) {
            for (e in list(id)) {
                if (++seen > maxEntries) {
                    truncated = true
                    return
                }
                val rel = if (prefix.isEmpty()) e.name else "$prefix/${e.name}"
                if (e.isDir) {
                    if (depth < maxDepth) go(e.id, rel, depth + 1) else truncated = true
                } else {
                    out += rel to e
                }
                if (truncated) return
            }
        }
        go(dirId, "", 0)
        return Walk(out, truncated)
    }

    data class Walk(val files: List<Pair<String, Entry>>, val truncated: Boolean)

    private fun row(c: android.database.Cursor): Entry {
        val sizeIdx = c.getColumnIndex(Document.COLUMN_SIZE)
        return Entry(
            id = c.getString(c.getColumnIndexOrThrow(Document.COLUMN_DOCUMENT_ID)),
            name = c.getString(c.getColumnIndexOrThrow(Document.COLUMN_DISPLAY_NAME)) ?: "",
            isDir = c.getString(c.getColumnIndexOrThrow(Document.COLUMN_MIME_TYPE)) == Document.MIME_TYPE_DIR,
            size = if (sizeIdx >= 0 && !c.isNull(sizeIdx)) c.getLong(sizeIdx) else null,
            modified = c.getColumnIndex(Document.COLUMN_LAST_MODIFIED).let { if (it >= 0 && !c.isNull(it)) c.getLong(it) else 0L },
        )
    }

    companion object {
        private val COLUMNS = arrayOf(
            Document.COLUMN_DOCUMENT_ID,
            Document.COLUMN_DISPLAY_NAME,
            Document.COLUMN_MIME_TYPE,
            Document.COLUMN_SIZE,
            Document.COLUMN_LAST_MODIFIED,
        )
    }
}

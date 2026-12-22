package io.github.akiro_aki.savesync

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import io.github.akiro_aki.savesync.core.FileMap
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.security.KeyStore
import java.security.MessageDigest
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Where one game's saves are on this phone. */
data class GameLink(
    /** The game's folder in the GitHub repository; the same name as on Windows and Linux. */
    val name: String,
    /** The granted folder tree (DroidDeck's files, or a Steam library). */
    val treeUri: String,
    /** The Steam folder inside that tree, relative to its top ("" for the top itself). */
    val steamRoot: String,
    /** The compatdata folder: a Steam appid or a shortcut id. */
    val compatId: String,
    /** The game's title in DroidDeck, for people. */
    val title: String,
    /** The save folder, relative to the prefix's `C:\users\steamuser`. */
    val subpath: String,
) {
    fun toJson(): JSONObject = JSONObject().put("name", name).put("tree", treeUri).put("steam_root", steamRoot)
        .put("compat_id", compatId).put("title", title).put("subpath", subpath)

    companion object {
        fun fromJson(o: JSONObject) = GameLink(
            o.getString("name"), o.getString("tree"), o.optString("steam_root"), o.getString("compat_id"),
            o.optString("title"), o.getString("subpath"),
        )
    }
}

data class LastSync(val time: Long, val summary: String, val ok: Boolean)

/**
 * SaveSync's settings on this phone. Nothing here leaves the device:
 * backups of the app's data are turned off in the manifest.
 */
class Store(private val context: Context) {
    private val prefs = context.getSharedPreferences("savesync", Context.MODE_PRIVATE)

    var repo: String?
        get() = prefs.getString("repo", null)
        set(v) = prefs.edit().putString("repo", v).apply()

    var branch: String
        get() = prefs.getString("branch", null) ?: "main"
        set(v) = prefs.edit().putString("branch", v).apply()

    var syncOnOpen: Boolean
        get() = prefs.getBoolean("sync_on_open", false)
        set(v) = prefs.edit().putBoolean("sync_on_open", v).apply()

    /** Granted folder trees, as URI strings. */
    var trees: List<String>
        get() = prefs.getString("trees", null)?.let { s -> JSONArray(s).let { a -> (0 until a.length()).map(a::getString) } }
            ?: emptyList()
        set(v) = prefs.edit().putString("trees", JSONArray(v).toString()).apply()

    var games: List<GameLink>
        get() = prefs.getString("games", null)?.let { s ->
            JSONArray(s).let { a -> (0 until a.length()).map { GameLink.fromJson(a.getJSONObject(it)) } }
        } ?: emptyList()
        set(v) = prefs.edit().putString("games", JSONArray().apply { v.forEach { put(it.toJson()) } }.toString()).apply()

    fun putGame(link: GameLink) {
        games = games.filter { it.name != link.name } + link
    }

    fun removeGame(name: String) {
        games = games.filter { it.name != name }
        setBase(name, null)
    }

    fun lastSync(name: String): LastSync? = prefs.getString("last:$name", null)?.let {
        val o = JSONObject(it)
        LastSync(o.getLong("time"), o.getString("summary"), o.getBoolean("ok"))
    }

    fun setLastSync(name: String, v: LastSync) {
        prefs.edit().putString("last:$name", JSONObject().put("time", v.time).put("summary", v.summary).put("ok", v.ok).toString()).apply()
    }

    // ---- The base: each game's files as they were after its last sync here.

    private fun baseFile(name: String): File {
        val key = MessageDigest.getInstance("SHA-256").digest(name.toByteArray()).joinToString("") { "%02x".format(it) }
        return File(context.filesDir, "state/$key.json")
    }

    fun base(name: String): FileMap? {
        val f = baseFile(name)
        if (!f.exists()) return null
        return runCatching {
            val o = JSONObject(f.readText())
            o.keys().asSequence().associateWith { o.getString(it) }
        }.getOrNull()
    }

    fun setBase(name: String, files: FileMap?) {
        val f = baseFile(name)
        if (files == null) {
            f.delete()
            return
        }
        f.parentFile?.mkdirs()
        val tmp = File(f.parentFile, f.name + ".tmp")
        tmp.writeText(JSONObject(files).toString())
        if (!tmp.renameTo(f)) {
            f.delete()
            tmp.renameTo(f)
        }
    }

    // ---- The GitHub token, encrypted with a key kept in the Android Keystore.

    fun saveToken(token: String) {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val data = cipher.doFinal(token.trim().toByteArray())
        val enc = Base64.getEncoder()
        prefs.edit().putString("token_iv", enc.encodeToString(cipher.iv)).putString("token", enc.encodeToString(data)).apply()
    }

    fun loadToken(): String? {
        val iv = prefs.getString("token_iv", null) ?: return null
        val data = prefs.getString("token", null) ?: return null
        return runCatching {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, Base64.getDecoder().decode(iv)))
            String(cipher.doFinal(Base64.getDecoder().decode(data)))
        }.getOrNull()
    }

    fun deleteToken() {
        prefs.edit().remove("token").remove("token_iv").apply()
    }

    private fun key(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getEntry(KEY_ALIAS, null) as? KeyStore.SecretKeyEntry)?.let { return it.secretKey }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(KEY_ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build()
        )
        return gen.generateKey()
    }

    // ---- Backups made before saves on the phone are replaced.

    val backupsDir: File get() = File(context.filesDir, "backups")

    private companion object {
        const val KEY_ALIAS = "savesync-github-token"
    }
}

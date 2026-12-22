package io.github.akiro_aki.savesync.github

import io.github.akiro_aki.savesync.BuildConfig
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.util.Base64

class GitHubException(message: String, val status: Int = 0) : Exception(message)

/** The ref moved on GitHub while this sync ran: another computer pushed. */
class RemoteMovedException : Exception("GitHub changed while syncing")

/**
 * The few GitHub REST calls SaveSync needs. The repository is read and
 * written through the Git Data API (trees, blobs, commits, refs), so the phone
 * keeps no clone: only what it needs for the games set up on it.
 *
 * The token is only ever sent to api.github.com, over HTTPS.
 */
class GitHub(private val token: String) {
    data class RepoInfo(
        val fullName: String,
        val private: Boolean,
        val canPush: Boolean,
        val defaultBranch: String,
    )

    data class TreeEntry(val path: String, val mode: String, val type: String, val sha: String, val size: Long)

    data class Tree(val sha: String, val entries: List<TreeEntry>, val truncated: Boolean)

    /** A change for [createTree]: a file's new blob, or null to delete it. */
    data class TreeChange(val path: String, val sha: String?)

    fun repoInfo(repo: String): RepoInfo {
        val o = try {
            json("GET", "/repos/$repo") as JSONObject
        } catch (e: GitHubException) {
            throw when (e.status) {
                401 -> GitHubException("GitHub rejected the token (it may have expired or been revoked).", 401)
                403 -> GitHubException("GitHub refused the request; the token may lack access to $repo.", 403)
                404 -> GitHubException(notFoundMessage(repo), 404)
                else -> e
            }
        }
        return RepoInfo(
            fullName = o.getString("full_name"),
            private = o.optBoolean("private"),
            canPush = o.optJSONObject("permissions")?.optBoolean("push") ?: false,
            defaultBranch = o.optString("default_branch").ifEmpty { "main" },
        )
    }

    /** Checks the repo is private and pushable, as the desktop app does. */
    fun verifyBackupRepo(repo: String): RepoInfo {
        val info = repoInfo(repo)
        if (!info.private) {
            throw GitHubException(
                "${info.fullName} is public. Save files can contain personal data, so SaveSync only backs up " +
                    "to private repositories. Make it private in the repository's Settings, then try again."
            )
        }
        if (!info.canPush) {
            throw GitHubException(
                "The token can read ${info.fullName} but can't push to it. Give the token " +
                    "\"Contents: Read and write\" access."
            )
        }
        return info
    }

    private fun notFoundMessage(repo: String): String {
        val owner = repo.substringBefore('/')
        val fix = "Edit the token on GitHub (Settings → Developer settings → Fine-grained tokens): under " +
            "Repository access choose \"Only select repositories\" and pick $repo, with Contents: Read and write."
        val login = runCatching { (json("GET", "/user") as JSONObject).getString("login") }.getOrNull()
        return when {
            login != null && !login.equals(owner, ignoreCase = true) ->
                "$repo wasn't found. The token belongs to $login, not $owner: make the token with Resource owner " +
                    "set to $owner, or check the repository name."
            login != null ->
                "The token works, but it can't see $repo. If the repository exists, the token wasn't given access " +
                    "to it. $fix If it doesn't exist yet, create it on GitHub first (private)."
            else -> "$repo wasn't found, or the token isn't allowed to see it. $fix"
        }
    }

    /** The commit [branch] points at, or null if the branch (or the whole repo) is empty. */
    fun branchHead(repo: String, branch: String): String? = try {
        val o = json("GET", "/repos/$repo/git/ref/heads/${enc(branch)}") as JSONObject
        o.getJSONObject("object").getString("sha")
    } catch (e: GitHubException) {
        // 404: no such branch. 409: the repository has no commits at all.
        if (e.status == 404 || e.status == 409) null else throw e
    }

    fun commitTree(repo: String, commit: String): String =
        (json("GET", "/repos/$repo/git/commits/$commit") as JSONObject).getJSONObject("tree").getString("sha")

    fun tree(repo: String, sha: String, recursive: Boolean): Tree {
        val o = json("GET", "/repos/$repo/git/trees/$sha" + if (recursive) "?recursive=1" else "") as JSONObject
        val arr = o.getJSONArray("tree")
        val entries = (0 until arr.length()).map {
            val e = arr.getJSONObject(it)
            TreeEntry(e.getString("path"), e.getString("mode"), e.getString("type"), e.getString("sha"), e.optLong("size"))
        }
        return Tree(o.getString("sha"), entries, o.optBoolean("truncated"))
    }

    /** When [path] last changed on [branch], and the first line of that commit's message. */
    fun lastCommitTouching(repo: String, branch: String, path: String): Pair<Long, String>? {
        val arr = json("GET", "/repos/$repo/commits?sha=${enc(branch)}&path=${enc(path)}&per_page=1") as? JSONArray ?: return null
        if (arr.length() == 0) return null
        val c = arr.getJSONObject(0).getJSONObject("commit")
        val date = c.getJSONObject("committer").getString("date")
        return java.time.Instant.parse(date).toEpochMilli() to c.getString("message").lineSequence().first()
    }

    fun blob(repo: String, sha: String): ByteArray =
        request("GET", "/repos/$repo/git/blobs/$sha", null, accept = "application/vnd.github.raw+json")

    fun createBlob(repo: String, bytes: ByteArray): String {
        val body = JSONObject().put("content", Base64.getEncoder().encodeToString(bytes)).put("encoding", "base64")
        return (json("POST", "/repos/$repo/git/blobs", body) as JSONObject).getString("sha")
    }

    fun createTree(repo: String, baseTree: String?, changes: List<TreeChange>): String {
        val arr = JSONArray()
        for (c in changes) {
            arr.put(
                JSONObject().put("path", c.path).put("mode", "100644").put("type", "blob")
                    .put("sha", c.sha ?: JSONObject.NULL)
            )
        }
        val body = JSONObject().put("tree", arr)
        if (baseTree != null) body.put("base_tree", baseTree)
        return (json("POST", "/repos/$repo/git/trees", body) as JSONObject).getString("sha")
    }

    fun createCommit(repo: String, message: String, tree: String, parent: String, authorName: String): String {
        val author = JSONObject().put("name", authorName).put("email", "savesync@localhost")
        val body = JSONObject().put("message", message).put("tree", tree)
            .put("parents", JSONArray().put(parent)).put("author", author).put("committer", author)
        return (json("POST", "/repos/$repo/git/commits", body) as JSONObject).getString("sha")
    }

    /** Moves [branch] to [commit], only as a fast-forward. */
    fun updateBranch(repo: String, branch: String, commit: String) {
        try {
            json("PATCH", "/repos/$repo/git/refs/heads/${enc(branch)}", JSONObject().put("sha", commit).put("force", false))
        } catch (e: GitHubException) {
            if (e.status == 422 || e.status == 409) throw RemoteMovedException()
            throw e
        }
    }

    fun createBranch(repo: String, branch: String, commit: String) {
        json("POST", "/repos/$repo/git/refs", JSONObject().put("ref", "refs/heads/$branch").put("sha", commit))
    }

    /**
     * Gives an empty repository its first commit (the Git Data API refuses to
     * work on a repository without one): the .gitignore the desktop app
     * would write. Returns the new commit.
     */
    fun initEmptyRepo(repo: String, gitignore: String, authorName: String): String {
        val author = JSONObject().put("name", authorName).put("email", "savesync@localhost")
        val body = JSONObject().put("message", "Set up SaveSync")
            .put("content", Base64.getEncoder().encodeToString(gitignore.toByteArray()))
            .put("committer", author).put("author", author)
        val o = json("PUT", "/repos/$repo/contents/.gitignore", body) as JSONObject
        return o.getJSONObject("commit").getString("sha")
    }

    private fun enc(s: String) = s.split('/').joinToString("/") { URLEncoder.encode(it, "UTF-8").replace("+", "%20") }

    private fun json(method: String, path: String, body: JSONObject? = null): Any {
        val text = request(method, path, body?.toString()?.toByteArray(), accept = "application/vnd.github+json")
            .toString(Charsets.UTF_8)
        return if (text.trimStart().startsWith("[")) JSONArray(text) else JSONObject(text.ifBlank { "{}" })
    }

    private fun request(method: String, path: String, body: ByteArray?, accept: String): ByteArray {
        val conn = URL(API + path).openConnection() as HttpURLConnection
        try {
            try {
                conn.requestMethod = method // Android's HttpURLConnection accepts PATCH
            } catch (e: java.net.ProtocolException) {
                conn.requestMethod = "POST"
                conn.setRequestProperty("X-HTTP-Method-Override", method)
            }
            conn.connectTimeout = 20_000
            conn.readTimeout = 90_000
            conn.instanceFollowRedirects = false
            conn.setRequestProperty("Authorization", "Bearer ${token.trim()}")
            conn.setRequestProperty("Accept", accept)
            conn.setRequestProperty("X-GitHub-Api-Version", "2022-11-28")
            conn.setRequestProperty("User-Agent", "savesync-android/${BuildConfig.VERSION_NAME}")
            if (body != null) {
                conn.doOutput = true
                conn.setRequestProperty("Content-Type", "application/json")
                conn.setFixedLengthStreamingMode(body.size)
                conn.outputStream.use { it.write(body) }
            }
            val status = conn.responseCode
            if (status in 200..299) return conn.inputStream.use { it.readBytes() }
            val err = conn.errorStream?.use { it.readBytes().toString(Charsets.UTF_8) }.orEmpty()
            val msg = runCatching { JSONObject(err).optString("message") }.getOrNull().orEmpty()
            throw GitHubException(
                "GitHub answered $status${if (msg.isNotEmpty()) ": $msg" else ""} ($method ${path.substringBefore('?')})",
                status,
            )
        } catch (e: IOException) {
            throw GitHubException("Couldn't reach GitHub (${e.message ?: e.javaClass.simpleName}). Check your internet connection.")
        } finally {
            conn.disconnect()
        }
    }

    companion object {
        /** Always https://api.github.com in release builds; see app/build.gradle.kts. */
        private val API = BuildConfig.GITHUB_API
        const val TOKEN_HELP_URL = "https://github.com/settings/personal-access-tokens/new"
        const val NEW_REPO_URL = "https://github.com/new"

        /** Accepts `owner/name`, `https://github.com/owner/name(.git)` or `git@github.com:owner/name.git`. */
        fun parseRepo(input: String): String? {
            var s = input.trim().trimEnd('/')
            for (p in listOf("https://github.com/", "http://github.com/", "git@github.com:", "github.com/")) {
                if (s.startsWith(p)) {
                    s = s.removePrefix(p)
                    break
                }
            }
            s = s.removeSuffix(".git")
            val parts = s.split('/')
            val ok = { p: String -> p.isNotEmpty() && p.all { it.isLetterOrDigit() && it.code < 128 || it in "-_." } }
            return if (parts.size == 2 && ok(parts[0]) && ok(parts[1])) "${parts[0]}/${parts[1]}" else null
        }
    }
}

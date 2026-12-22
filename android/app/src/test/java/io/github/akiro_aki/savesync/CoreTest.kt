package io.github.akiro_aki.savesync

import io.github.akiro_aki.savesync.core.GitHash
import io.github.akiro_aki.savesync.core.Names
import io.github.akiro_aki.savesync.core.Planner
import io.github.akiro_aki.savesync.core.Planner.Action
import io.github.akiro_aki.savesync.core.Planner.Conflict
import io.github.akiro_aki.savesync.core.Vdf
import io.github.akiro_aki.savesync.github.GitHub
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream

class PlannerTest {
    private val a = mapOf("save1.dat" to "aaa")
    private val b = mapOf("save1.dat" to "bbb")
    private val c = mapOf("save1.dat" to "ccc")

    @Test fun sameOnBothSidesIsUpToDate() {
        assertEquals(Action.UpToDate, Planner.decide(a, a, null).action)
        assertEquals(Action.UpToDate, Planner.decide(a, a, b).action)
        assertEquals(Action.UpToDate, Planner.decide(emptyMap(), emptyMap(), null).action)
    }

    @Test fun firstSync() {
        assertEquals(Action.Pull, Planner.decide(emptyMap(), a, null).action)
        assertEquals(Action.Push, Planner.decide(a, emptyMap(), null).action)
        assertEquals(Planner.Decision(Action.Conflict, Conflict.FirstSync), Planner.decide(a, b, null))
    }

    @Test fun oneSideChanged() {
        assertEquals(Action.Pull, Planner.decide(a, b, a).action)
        assertEquals(Action.Push, Planner.decide(b, a, a).action)
        // A new file on the phone is a change too.
        assertEquals(Action.Push, Planner.decide(a + ("save2.dat" to "x"), a, a).action)
    }

    @Test fun bothChangedIsAConflict() {
        assertEquals(Planner.Decision(Action.Conflict, Conflict.BothChanged), Planner.decide(b, c, a))
    }

    @Test fun emptyingASideIsNeverPassedOnAlone() {
        // A reset prefix must not delete the saves on GitHub.
        assertEquals(Planner.Decision(Action.Conflict, Conflict.GoneOnPhone), Planner.decide(emptyMap(), a, a))
        // A game removed from GitHub must not delete the phone's saves.
        assertEquals(Planner.Decision(Action.Conflict, Conflict.GoneOnGitHub), Planner.decide(a, emptyMap(), a))
        // Deleting one file of several is an ordinary change.
        assertEquals(Action.Push, Planner.decide(a, a + ("x" to "y"), a + ("x" to "y")).action)
    }

    @Test fun resolutions() {
        assertEquals(Action.Push, Planner.resolve(Planner.Resolution.KeepPhone))
        assertEquals(Action.Pull, Planner.resolve(Planner.Resolution.KeepGitHub))
    }

    @Test fun overrideWithPhone() {
        // GitHub newer, or both changed: the phone's copy still goes up.
        assertEquals(Action.Push, Planner.overrideWithPhone(a, b))
        assertEquals(Action.Push, Planner.overrideWithPhone(a, emptyMap()))
        assertEquals(Action.UpToDate, Planner.overrideWithPhone(a, a))
        // No saves here: uploading would delete the game from GitHub.
        assertNull(Planner.overrideWithPhone(emptyMap(), a))
    }

    @Test fun ignoresWhatTheDesktopGitignoreIgnores() {
        assertTrue(Planner.isIgnored(".savesync-abc.tmp"))
        assertTrue(Planner.isIgnored("slot/write.tmp"))
        assertTrue(Planner.isIgnored("sync_config.json"))
        assertTrue(Planner.isIgnored("x/.backups/old/save.dat"))
        assertFalse(Planner.isIgnored("save.dat"))
        assertFalse(Planner.isIgnored("profiles/temporary/save.dat"))
        assertFalse(Planner.isIgnored(".backups"))
    }
}

class GitHashTest {
    @Test fun matchesGit() {
        // `printf 'hello\n' | git hash-object --stdin`
        assertEquals("ce013625030ba8dba906f756967f9e9ca394464a", GitHash.blob("hello\n".toByteArray()))
        // The empty blob.
        assertEquals("e69de29bb2d1d6434b8b29ae775ad8c2e48c5391", GitHash.blob(ByteArray(0)))
    }

    @Test fun streamingAgreesAndCatchesWrongSizes() {
        val data = ByteArray(200_000) { (it * 31).toByte() }
        assertEquals(GitHash.blob(data), GitHash.blob(data.size.toLong(), data.inputStream()))
        assertNull(GitHash.blob(data.size.toLong() - 1, data.inputStream()))
        assertNull(GitHash.blob(data.size.toLong() + 1, data.inputStream()))
    }
}

class NamesTest {
    @Test fun gameNamesFollowTheDesktopRules() {
        assertNull(Names.gameNameProblem("Hollow Knight"))
        assertNull(Names.gameNameProblem("Balatro"))
        assertNotNull(Names.gameNameProblem(""))
        assertNotNull(Names.gameNameProblem(" Hades"))
        assertNotNull(Names.gameNameProblem(".hidden"))
        assertNotNull(Names.gameNameProblem("a/b"))
        assertNotNull(Names.gameNameProblem("What?"))
        assertNotNull(Names.gameNameProblem("CON"))
        assertNotNull(Names.gameNameProblem("com1.txt"))
        assertNotNull(Names.gameNameProblem("sync_config.json"))
    }

    @Test fun cleansStoreTitles() {
        assertEquals("Hades", Names.cleanName("Hades™"))
        assertEquals("Half-Life 2 Episode One", Names.cleanName("Half-Life 2: Episode One"))
    }

    @Test fun relativePathsStayInside() {
        assertEquals(listOf("AppData", "Roaming", "Balatro"), Names.splitRelative("AppData\\Roaming\\Balatro\\"))
        assertEquals(listOf("AppData", "Roaming"), Names.splitRelative("/AppData//Roaming"))
        assertNull(Names.splitRelative("AppData/../../etc"))
        assertNull(Names.splitRelative("./x"))
        assertFalse(Names.safeComponent(".."))
        assertFalse(Names.safeComponent("a/b"))
        assertTrue(Names.safeComponent("save 1.dat"))
    }

    @Test fun looksAlike() {
        assertTrue(Names.looksAlike(Names.normalize("Hollow Knight"), Names.normalize("hollow_knight")))
        assertTrue(Names.looksAlike(Names.normalize("Team Cherry Hollow Knight"), Names.normalize("Hollow Knight")))
        assertFalse(Names.looksAlike("ab", "ab"))
        assertFalse(Names.looksAlike(Names.normalize("Celeste"), Names.normalize("Hades")))
    }
}

class VdfTest {
    @Test fun readsAppManifestName() {
        val acf = """
            "AppState"
            {
            	"appid"		"2379780"
            	"Universe"		"1"
            	"name"		"Balatro \"Deluxe\""
            	"StateFlags"		"4"
            }
        """.trimIndent()
        assertEquals("Balatro \"Deluxe\"", Vdf.appManifestName(acf))
        assertNull(Vdf.appManifestName("\"AppState\" { }"))
    }

    private fun shortcutsVdf(vararg games: Pair<Int, String>): ByteArray {
        val out = ByteArrayOutputStream()
        fun cstr(s: String) { out.write(s.toByteArray()); out.write(0) }
        out.write(0); cstr("shortcuts")
        games.forEachIndexed { i, (id, name) ->
            out.write(0); cstr(i.toString())
            out.write(2); cstr("appid")
            for (k in 0 until 4) out.write((id shr (8 * k)) and 0xFF)
            out.write(1); cstr("AppName"); cstr(name)
            out.write(1); cstr("Exe"); cstr("\"/x/game.exe\"")
            out.write(0); cstr("tags"); out.write(8)
            out.write(8)
        }
        out.write(8); out.write(8)
        return out.toByteArray()
    }

    @Test fun readsBinaryShortcuts() {
        val list = Vdf.shortcuts(shortcutsVdf(-1561598272 to "Epic Game", 12345 to "Other"))
        assertEquals(listOf(Vdf.Shortcut(2733369024L, "Epic Game"), Vdf.Shortcut(12345L, "Other")), list)
        assertTrue(Vdf.shortcuts(byteArrayOf(0, 1, 2)).isEmpty())
    }

    @Test fun shortcutPrefixesMatchSignedOrUnsigned() {
        assertTrue(Vdf.sameShortcutId("-1561598272", 2733369024L))
        assertTrue(Vdf.sameShortcutId("2733369024", 2733369024L))
        assertFalse(Vdf.sameShortcutId("2733369025", 2733369024L))
        assertFalse(Vdf.sameShortcutId("abc", 1L))
    }
}

class GitHubTest {
    @Test fun repoForms() {
        assertEquals("me/saves", GitHub.parseRepo("me/saves"))
        assertEquals("me/saves", GitHub.parseRepo("https://github.com/me/saves.git"))
        assertEquals("me/game-saves", GitHub.parseRepo("git@github.com:me/game-saves.git"))
        assertEquals("me/saves", GitHub.parseRepo(" https://github.com/me/saves/ "))
        assertNull(GitHub.parseRepo("saves"))
        assertNull(GitHub.parseRepo("a/b/c"))
        assertNull(GitHub.parseRepo("me/sävés"))
    }
}

package com.naituw.humaninloop.android.direct

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DirectUpdateCheckerTest {
    private fun release(
        tag: String,
        apkName: String = "AskHuman-android-v${tag.removePrefix("android-").removePrefix("v")}.apk",
        withChecksum: Boolean = true,
        draft: Boolean = false,
        prerelease: Boolean = false,
    ): DirectUpdateChecker.Release {
        val assets = buildList {
            add(DirectUpdateChecker.Asset(apkName, "https://example.invalid/$apkName"))
            if (withChecksum) {
                add(DirectUpdateChecker.Asset("$apkName.sha256", "https://example.invalid/$apkName.sha256"))
            }
        }
        return DirectUpdateChecker.Release(tag = tag, draft = draft, prerelease = prerelease, assets = assets)
    }

    @Test
    fun parseAndCompareSupportsThreeAndFourPartVersions() {
        assertEquals(listOf(0, 22, 1, 0), DirectUpdateChecker.parseVersion("0.22.1"))
        assertEquals(listOf(0, 22, 1, 1), DirectUpdateChecker.parseVersion("0.22.1.1"))
        assertEquals(listOf(0, 22, 2, 0), DirectUpdateChecker.parseVersion("AskHuman-android-v0.22.2.apk"))
        assertEquals(listOf(0, 22, 2, 3), DirectUpdateChecker.parseVersion("AskHuman-android-v0.22.2.3.apk"))
        assertEquals(listOf(0, 22, 2, 1), DirectUpdateChecker.parseVersion("android-v0.22.2.1"))
        assertNull(DirectUpdateChecker.parseVersion("AskHuman-android-v0.22.2-rc.1.apk"))
        assertNull(DirectUpdateChecker.parseVersion("0.22.2.1.5"))

        assertTrue(DirectUpdateChecker.isNewer("0.22.1.1", "0.22.1"))
        assertTrue(DirectUpdateChecker.isNewer("0.22.2", "0.22.1.1"))
        assertTrue(DirectUpdateChecker.isNewer("0.22.2", "0.22.2-rc.1"))
        assertFalse(DirectUpdateChecker.isNewer("0.22.1", "0.22.1"))
        assertFalse(DirectUpdateChecker.isNewer("0.22.1", "0.22.1.1"))
    }

    @Test
    fun selectBestCandidatePicksHighestEligibleStableReleaseAcrossJointAndHotfixTags() {
        val releases = listOf(
            release("v0.22.2", apkName = "AskHuman-android-v0.22.2.apk", prerelease = true),
            release("android-v0.22.1.2"),
            release("v0.22.3", apkName = "AskHuman-android-v0.22.3.apk"),
            release("android-v0.22.1.1"),
            release("v0.22.4", apkName = "AskHuman-android-v0.22.4-play.apk"),
            release("v0.22.5", apkName = "AskHuman-android-v0.22.5-debug.apk"),
            release("v0.22.6", apkName = "AskHuman-android-v0.22.6.apk", draft = true),
        )

        val picked = DirectUpdateChecker.selectBestCandidate(releases, "0.22.1")
        assertEquals("0.22.3", picked?.version)
        assertEquals("AskHuman-android-v0.22.3.apk", picked?.apk?.name)
        assertEquals("AskHuman-android-v0.22.3.apk.sha256", picked?.checksumAsset?.name)

        val hotfixOnly = DirectUpdateChecker.selectBestCandidate(
            listOf(release("android-v0.22.1.1"), release("android-v0.22.1.2")),
            "0.22.1.1",
        )
        assertEquals("0.22.1.2", hotfixOnly?.version)

        assertNull(DirectUpdateChecker.selectBestCandidate(listOf(release("v0.22.1")), "0.22.1"))
    }
}

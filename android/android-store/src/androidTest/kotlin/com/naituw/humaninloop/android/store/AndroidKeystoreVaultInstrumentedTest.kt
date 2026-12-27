package com.naituw.humaninloop.android.store

import android.content.Context
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.naituw.humaninloop.store.BrokerConfig
import com.naituw.humaninloop.store.PairedMacSecret
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.security.KeyStore

/**
 * Verifies AndroidKeystoreVault against the real AndroidKeyStore provider on an emulator/device.
 */
@RunWith(AndroidJUnit4::class)
class AndroidKeystoreVaultInstrumentedTest {
    private lateinit var context: Context

    @Before
    fun setUp() {
        context = InstrumentationRegistry.getInstrumentation().targetContext
        File(context.filesDir, "vault").deleteRecursively()
        val keyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        if (keyStore.containsAlias("askhuman.vault.master.v1")) {
            keyStore.deleteEntry("askhuman.vault.master.v1")
        }
    }

    @Test
    fun missingMasterKeyDoesNotReplaceAnExistingVault() {
        AndroidKeystoreVault(context)
        val file = File(context.filesDir, "vault/vault.enc")
        val bytes = file.readBytes()
        val keys = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        keys.deleteEntry("askhuman.vault.master.v1")
        val failure = runCatching { AndroidKeystoreVault(context) }.exceptionOrNull()
        assertTrue(failure is VaultCorruptedException)
        assertFalse(keys.containsAlias("askhuman.vault.master.v1"))
        assertArrayEquals(bytes, file.readBytes())
    }

    @Test
    fun truncatedOrUnauthenticatedVaultRequiresExplicitReset() {
        val initial = AndroidKeystoreVault(context).phoneId
        val file = File(context.filesDir, "vault/vault.enc")
        val damaged = file.readBytes()
        damaged[damaged.lastIndex] = (damaged.last().toInt() xor 1).toByte()
        for (blob in listOf(damaged, damaged.copyOf(8))) {
            file.writeBytes(blob)
            val failure = runCatching { AndroidKeystoreVault(context) }.exceptionOrNull()
            assertTrue(failure is VaultCorruptedException)
            assertArrayEquals(blob, file.readBytes())
        }
        val localStoreFile = File(context.filesDir, "store/history.json").apply {
            parentFile?.mkdirs()
            writeText("{\"private\":true}")
        }
        val attachmentCache = File(context.cacheDir, "attachments/secret.txt").apply {
            parentFile?.mkdirs()
            writeText("plaintext")
        }
        AndroidStoreFactory.resetCorruptedVault(context)
        assertFalse(initial == AndroidKeystoreVault(context).phoneId)
        assertFalse("Vault reset must also wipe private local store data", localStoreFile.exists())
        assertFalse("Vault reset must also wipe plaintext share caches", attachmentCache.exists())
    }

    @Test
    fun encryptsPersistsAndDecryptsAcrossInstances() {
        val vault = AndroidKeystoreVault(context)
        val initialPhoneId = vault.phoneId
        assertTrue(initialPhoneId.isNotBlank())

        val keyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        assertTrue("Master key alias must exist in AndroidKeyStore", keyStore.containsAlias("askhuman.vault.master.v1"))

        val secretPassword = "super-secret-broker-pass-98765"
        val broker = BrokerConfig(
            host = "broker.example.invalid",
            port = 8883,
            wsPort = 443,
            username = "testuser",
            password = secretPassword,
            relayUrl = "https://relay.example.invalid",
        )
        val m2p = ByteArray(32) { (it + 1).toByte() }
        val p2m = ByteArray(32) { (it + 65).toByte() }
        val pairing = PairedMacSecret(
            macId = "mac-keystore-1",
            macName = "Sample Studio",
            macIcon = "mac-studio",
            m2p = m2p,
            p2m = p2m,
            pairedAtMs = 1_750_000_000_000L,
            platform = "macos",
        )
        vault.saveBroker(broker)
        vault.savePairing(pairing)

        val vaultFile = File(context.filesDir, "vault/vault.enc")
        assertTrue("Encrypted vault file must exist", vaultFile.exists())
        val raw = vaultFile.readBytes().decodeToString()
        assertFalse("Vault file must not contain plaintext password", raw.contains(secretPassword))
        assertFalse("Vault file must not contain plaintext macName", raw.contains("Sample Studio"))

        // Re-open with a fresh instance backed by the same AndroidKeyStore key.
        val reopened = AndroidKeystoreVault(context)
        assertEquals(initialPhoneId, reopened.phoneId)
        assertEquals(broker, reopened.broker)
        val restored = reopened.pairing("mac-keystore-1")
        assertNotNull(restored)
        assertEquals("Sample Studio", restored!!.macName)
        assertArrayEquals(m2p, restored.m2p)
        assertArrayEquals(p2m, restored.p2m)

        // forgetAll clears broker and pairings while keeping the installation phoneId intact.
        reopened.forgetAll()
        val afterForget = AndroidKeystoreVault(context)
        assertEquals(initialPhoneId, afterForget.phoneId)
        assertNull(afterForget.broker)
        assertTrue(afterForget.pairings.isEmpty())
    }
}

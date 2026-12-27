package com.naituw.humaninloop.android.store

import android.content.Context
import android.os.UserManager
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import com.naituw.humaninloop.store.FileVault
import com.naituw.humaninloop.store.Vault
import com.naituw.humaninloop.store.VaultCipher
import java.io.File
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.ProviderException
import javax.crypto.BadPaddingException
import javax.crypto.Cipher
import javax.crypto.IllegalBlockSizeException
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

sealed class VaultException(message: String, cause: Throwable?) : IllegalStateException(message, cause)

class VaultLockedException(cause: Throwable? = null) : VaultException("Vault temporarily unavailable", cause)

class VaultCorruptedException(cause: Throwable? = null) : VaultException("Vault cannot be decrypted", cause)

class AndroidKeystoreVault(context: Context) : Vault by openVault(context)

private const val KEYSTORE = "AndroidKeyStore"
private const val ALIAS = "askhuman.vault.master.v1"
private const val TRANSFORMATION = "AES/GCM/NoPadding"
private const val IV_BYTES = 12
private const val TAG_BITS = 128

private fun vaultFile(context: Context) = File(context.filesDir, "vault/vault.enc")

internal fun resetVault(context: Context) {
    val store = KeyStore.getInstance(KEYSTORE).apply { load(null) }
    if (store.containsAlias(ALIAS)) store.deleteEntry(ALIAS)
    java.nio.file.Files.deleteIfExists(vaultFile(context).toPath())
}

private fun openVault(context: Context): Vault = try {
    loadVault(context)
} catch (error: KeyPermanentlyInvalidatedException) {
    throw VaultCorruptedException(error)
} catch (error: BadPaddingException) {
    throw VaultCorruptedException(error)
} catch (error: IllegalBlockSizeException) {
    throw VaultCorruptedException(error)
} catch (error: GeneralSecurityException) {
    throw VaultLockedException(error)
} catch (error: ProviderException) {
    throw VaultLockedException(error)
} catch (error: IOException) {
    throw VaultLockedException(error)
}

private fun loadVault(context: Context): Vault {
    if (context.getSystemService(UserManager::class.java)?.isUserUnlocked != true) {
        throw VaultLockedException()
    }
    require(!context.isDeviceProtectedStorage) { "Vault requires credential-encrypted storage" }
    val file = vaultFile(context)
    val store = KeyStore.getInstance(KEYSTORE).apply { load(null) }
    val key = store.getKey(ALIAS, null) as SecretKey? ?: run {
        if (file.exists()) throw VaultCorruptedException()
        val spec = KeyGenParameterSpec.Builder(
            ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .build()
        KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE).run {
            init(spec)
            generateKey()
        }
    }
    return try {
        FileVault(file, KeystoreCipher(key))
    } catch (error: IllegalArgumentException) {
        // A truncated blob or invalid decrypted snapshot cannot be retried with this key.
        throw VaultCorruptedException(error)
    }
}

private class KeystoreCipher(private val key: SecretKey) : VaultCipher {
    override fun encrypt(plaintext: ByteArray): ByteArray {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        // Android Keystore supplies a fresh random IV and rejects caller-chosen IVs.
        cipher.init(Cipher.ENCRYPT_MODE, key)
        val iv = cipher.iv
        check(iv.size == IV_BYTES)
        return iv + cipher.doFinal(plaintext)
    }

    override fun decrypt(blob: ByteArray): ByteArray {
        require(blob.size >= IV_BYTES + TAG_BITS / 8) { "Truncated vault" }
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, blob, 0, IV_BYTES))
        return cipher.doFinal(blob, IV_BYTES, blob.size - IV_BYTES)
    }
}

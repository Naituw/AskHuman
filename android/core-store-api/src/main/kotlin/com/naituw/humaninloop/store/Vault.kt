package com.naituw.humaninloop.store

import com.naituw.humaninloop.protocol.randomDeviceId
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption.ATOMIC_MOVE
import java.nio.file.StandardCopyOption.REPLACE_EXISTING

interface Vault {
    val phoneId: String
    val broker: BrokerConfig?
    val pairings: Map<String, PairedMacSecret>
    val pushRegistrations: Map<String, CachedPushRegistration>
    val pendingProbeAcks: List<PendingProbeAck>
    val unifiedPushKeyPair: UnifiedPushKeyPair?

    fun pairing(macId: String): PairedMacSecret? = pairings[macId]
    fun saveBroker(broker: BrokerConfig?)
    fun savePairing(pairing: PairedMacSecret)
    fun removePairing(macId: String)

    fun pushRegistration(relayUrl: String): CachedPushRegistration? = pushRegistrations[normalizeRelayUrl(relayUrl)]

    fun savePushRegistration(registration: CachedPushRegistration)
    fun removePushRegistration(relayUrl: String)
    fun saveUnifiedPushKeyPair(keyPair: UnifiedPushKeyPair?)
    fun savePendingProbeAck(ack: PendingProbeAck)
    fun removePendingProbeAck(macId: String, probeNonce: String)

    /** Clears account data while retaining this installation's identity. */
    fun forgetAll()
}

class InMemoryVault(phoneId: String = randomDeviceId()) : Vault by SnapshotVault(VaultState(phoneId), {})

interface VaultCipher {
    fun encrypt(plaintext: ByteArray): ByteArray
    fun decrypt(blob: ByteArray): ByteArray
}

/** Plain JSON for JVM tests. Android supplies a Keystore cipher for the entire snapshot. */
class FileVault(file: File, cipher: VaultCipher? = null) : Vault by openVault(file, cipher)

@Serializable
private data class VaultState(
    val phoneId: String,
    val broker: BrokerConfig? = null,
    val pairings: Map<String, PairedMacSecret> = emptyMap(),
    val pushRegistrations: Map<String, CachedPushRegistration> = emptyMap(),
    val pendingProbeAcks: List<PendingProbeAck> = emptyList(),
    val unifiedPushKeyPair: UnifiedPushKeyPair? = null,
)

private fun openVault(file: File, cipher: VaultCipher?): Vault {
    fun save(state: VaultState) {
        val bytes = storeJson.encodeToString(state).encodeToByteArray()
        file.writeAtomically(cipher?.encrypt(bytes) ?: bytes)
    }

    val initial = if (Files.notExists(file.toPath())) {
        VaultState(randomDeviceId()).also(::save)
    } else {
        val bytes = file.readBytes()
        storeJson.decodeFromString<VaultState>((cipher?.decrypt(bytes) ?: bytes).decodeToString())
    }
    return SnapshotVault(initial, ::save)
}

private class SnapshotVault(initial: VaultState, private val persist: (VaultState) -> Unit) : Vault {
    @Volatile private var state = initial

    // Pairing callers can discard or clear their key buffers without changing the saved snapshot.
    private fun PairedMacSecret.snapshot() = copy(m2p = m2p.copyOf(), p2m = p2m.copyOf())

    override val phoneId get() = state.phoneId
    override val broker get() = state.broker
    override val pairings get() = state.pairings.mapValues { it.value.snapshot() }
    override fun pairing(macId: String) = state.pairings[macId]?.snapshot()
    override val pushRegistrations get() = state.pushRegistrations
    override val pendingProbeAcks get() = state.pendingProbeAcks
    override val unifiedPushKeyPair get() = state.unifiedPushKeyPair

    @Synchronized
    private fun update(transform: VaultState.() -> VaultState) {
        val next = state.transform()
        if (next == state) return
        persist(next)
        state = next
    }

    override fun saveBroker(broker: BrokerConfig?) = update { copy(broker = broker) }

    override fun savePairing(pairing: PairedMacSecret) = update {
        copy(pairings = pairings + (pairing.macId to pairing.snapshot()))
    }

    override fun removePairing(macId: String) = update {
        copy(
            pairings = pairings - macId,
            pushRegistrations = pushRegistrations.mapValues { (_, registration) ->
                registration.copy(verifiedByMac = registration.verifiedByMac - macId)
            },
            pendingProbeAcks = pendingProbeAcks.filterNot { it.macId == macId },
        )
    }

    override fun savePushRegistration(registration: CachedPushRegistration) = update {
        val url = normalizeRelayUrl(registration.relayUrl)
        require(url.isNotEmpty()) { "A push registration requires a relay URL" }
        val saved = registration.copy(relayUrl = url, verifiedByMac = registration.verifiedByMac.toMap())
        copy(pushRegistrations = pushRegistrations + (url to saved))
    }

    override fun removePushRegistration(relayUrl: String) = update {
        copy(pushRegistrations = pushRegistrations - normalizeRelayUrl(relayUrl))
    }

    override fun saveUnifiedPushKeyPair(keyPair: UnifiedPushKeyPair?) = update {
        copy(unifiedPushKeyPair = keyPair)
    }

    override fun savePendingProbeAck(ack: PendingProbeAck) = update {
        require(ack.wasBackgroundLocked) { "A foreground probe cannot verify delivery" }
        val others = pendingProbeAcks.filterNot { it.macId == ack.macId && it.probeNonce == ack.probeNonce }
        copy(pendingProbeAcks = others + ack)
    }

    override fun removePendingProbeAck(macId: String, probeNonce: String) = update {
        copy(pendingProbeAcks = pendingProbeAcks.filterNot { it.macId == macId && it.probeNonce == probeNonce })
    }

    override fun forgetAll() = update { VaultState(phoneId) }
}

internal val storeJson = Json {
    ignoreUnknownKeys = true
    encodeDefaults = true
}

internal fun File.writeAtomically(bytes: ByteArray) {
    val target = absoluteFile.toPath()
    val directory = Files.createDirectories(target.parent)
    val temp = Files.createTempFile(directory, ".pending-", ".tmp")
    try {
        temp.toFile().outputStream().use {
            it.write(bytes)
            it.channel.force(true)
        }
        Files.move(temp, target, ATOMIC_MOVE, REPLACE_EXISTING)
    } finally {
        Files.deleteIfExists(temp)
    }
}

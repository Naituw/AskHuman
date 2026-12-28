package com.naituw.humaninloop.android.platform

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import androidx.annotation.RequiresApi
import com.naituw.humaninloop.protocol.isValidId
import com.naituw.humaninloop.transport.DirectBrowser
import com.naituw.humaninloop.transport.DiscoveredDirectService
import com.naituw.humaninloop.transport.isAllowedDirectHost
import com.naituw.humaninloop.transport.isAllowedFixedHost
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import java.net.Inet4Address
import java.net.InetAddress
import java.util.concurrent.Executors

/**
 * Discovers AskHuman computers advertising `_askhuman._tcp` on the local network via Android NsdManager.
 * Uses `registerServiceInfoCallback` on Android 14+ (API 34+) and serialized `resolveService` on API 29-33.
 */
class AndroidDirectBrowser(context: Context) : DirectBrowser {
    private val app = context.applicationContext

    override fun browse(): Flow<Map<String, DiscoveredDirectService>> = callbackFlow {
        val manager = app.getSystemService(NsdManager::class.java)
        if (manager == null) {
            close()
            return@callbackFlow
        }
        val lock = Any()
        val services = linkedMapOf<String, DiscoveredDirectService>()
        val serviceNameToMacId = linkedMapOf<String, String>()
        val api34Callbacks = if (Build.VERSION.SDK_INT >= 34) {
            linkedMapOf<String, NsdManager.ServiceInfoCallback>()
        } else {
            null
        }
        val executor = Executors.newSingleThreadExecutor { runnable ->
            Thread(runnable, "AskHuman-Nsd").apply { isDaemon = true }
        }
        val legacyPending = ArrayDeque<NsdServiceInfo>()
        var legacyResolving = false

        fun emitSnapshotLocked() {
            trySend(services.toMap())
        }

        fun updateResolvedLocked(serviceName: String, info: NsdServiceInfo) {
            val discovered = info.toDiscoveredService() ?: return
            serviceNameToMacId[serviceName] = discovered.macId
            if (services[discovered.macId] != discovered) {
                services[discovered.macId] = discovered
                emitSnapshotLocked()
            }
        }

        fun removeByServiceNameLocked(serviceName: String) {
            val macId = serviceNameToMacId.remove(serviceName)
                ?: serviceName.takeIf { isValidId(it) }
                ?: return
            if (services.remove(macId) != null) {
                emitSnapshotLocked()
            }
        }

        @Suppress("DEPRECATION")
        fun pumpLegacyResolveLocked() {
            if (legacyResolving) return
            val next = legacyPending.removeFirstOrNull() ?: return
            legacyResolving = true
            runCatching {
                manager.resolveService(
                    next,
                    object : NsdManager.ResolveListener {
                        override fun onResolveFailed(serviceInfo: NsdServiceInfo, errorCode: Int) {
                            synchronized(lock) {
                                legacyResolving = false
                                pumpLegacyResolveLocked()
                            }
                        }

                        override fun onServiceResolved(serviceInfo: NsdServiceInfo) {
                            synchronized(lock) {
                                updateResolvedLocked(serviceInfo.serviceName, serviceInfo)
                                legacyResolving = false
                                pumpLegacyResolveLocked()
                            }
                        }
                    },
                )
            }.onFailure {
                legacyResolving = false
                pumpLegacyResolveLocked()
            }
        }

        @RequiresApi(34)
        fun registerCallbackLocked(service: NsdServiceInfo) {
            val name = service.serviceName ?: return
            api34Callbacks?.remove(name)?.let { old ->
                runCatching { manager.unregisterServiceInfoCallback(old) }
            }
            val callback = object : NsdManager.ServiceInfoCallback {
                override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) {
                    synchronized(lock) { api34Callbacks?.remove(name) }
                }

                override fun onServiceUpdated(serviceInfo: NsdServiceInfo) {
                    synchronized(lock) { updateResolvedLocked(name, serviceInfo) }
                }

                override fun onServiceLost() {
                    synchronized(lock) { removeByServiceNameLocked(name) }
                }

                override fun onServiceInfoCallbackUnregistered() = Unit
            }
            api34Callbacks?.put(name, callback)
            runCatching { manager.registerServiceInfoCallback(service, executor, callback) }
                .onFailure { api34Callbacks?.remove(name) }
        }

        var discoveryStarted = false
        val listener = object : NsdManager.DiscoveryListener {
            override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {
                discoveryStarted = false
            }

            override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {
                discoveryStarted = false
            }

            override fun onDiscoveryStarted(serviceType: String) {
                discoveryStarted = true
            }

            override fun onDiscoveryStopped(serviceType: String) {
                discoveryStarted = false
            }

            override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                val type = serviceInfo.serviceType ?: return
                if (!type.startsWith(SERVICE_TYPE_PREFIX)) return
                synchronized(lock) {
                    if (Build.VERSION.SDK_INT >= 34) {
                        registerCallbackLocked(serviceInfo)
                    } else {
                        legacyPending.addLast(serviceInfo)
                        pumpLegacyResolveLocked()
                    }
                }
            }

            override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                val name = serviceInfo.serviceName ?: return
                synchronized(lock) {
                    if (Build.VERSION.SDK_INT >= 34) {
                        api34Callbacks?.remove(name)?.let { cb ->
                            runCatching { manager.unregisterServiceInfoCallback(cb) }
                        }
                    }
                    removeByServiceNameLocked(name)
                }
            }
        }

        runCatching {
            manager.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener)
        }.onFailure {
            executor.shutdownNow()
            close()
            return@callbackFlow
        }

        awaitClose {
            if (discoveryStarted) {
                runCatching { manager.stopServiceDiscovery(listener) }
            }
            synchronized(lock) {
                if (Build.VERSION.SDK_INT >= 34) {
                    api34Callbacks?.values?.forEach { cb ->
                        runCatching { manager.unregisterServiceInfoCallback(cb) }
                    }
                    api34Callbacks?.clear()
                }
                legacyPending.clear()
                services.clear()
                serviceNameToMacId.clear()
            }
            executor.shutdownNow()
        }
    }

    companion object {
        private const val SERVICE_TYPE = "_askhuman._tcp."
        private const val SERVICE_TYPE_PREFIX = "_askhuman._tcp"
    }
}

private fun NsdServiceInfo.toDiscoveredService(): DiscoveredDirectService? {
    val port = port
    if (port !in 1..65535) return null
    val txtId = attributes["id"]?.decodeToString()?.trim()?.takeIf { isValidId(it) }
    val macId = txtId ?: serviceName?.trim()?.takeIf { isValidId(it) } ?: return null
    val addresses: List<InetAddress> = if (Build.VERSION.SDK_INT >= 34) {
        hostAddresses
    } else {
        @Suppress("DEPRECATION")
        listOfNotNull(host)
    }
    val preferred = pickBestDirectHost(addresses) ?: return null
    return DiscoveredDirectService(macId = macId, host = preferred, port = port)
}

internal fun pickBestDirectHost(addresses: List<InetAddress>): String? {
    val cleaned = addresses.mapNotNull { addr ->
        val raw = addr.hostAddress?.substringBefore('%')?.trim().orEmpty()
        raw.takeIf { it.isNotEmpty() }?.let { addr to it }
    }
    // Prefer private/Tailnet IPv4 first, then IPv6 ULA, then any other valid non-loopback unicast.
    cleaned.firstOrNull { (addr, host) -> addr is Inet4Address && isAllowedDirectHost(host) }?.let { return it.second }
    cleaned.firstOrNull { (_, host) -> isAllowedDirectHost(host) }?.let { return it.second }
    return cleaned.firstOrNull { (_, host) -> isAllowedFixedHost(host) }?.second
}

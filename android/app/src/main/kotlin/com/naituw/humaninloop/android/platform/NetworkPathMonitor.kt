package com.naituw.humaninloop.android.platform

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import com.naituw.humaninloop.engine.RemoteBackend
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch

/**
 * Process-wide OS network path observer shared by both `direct` and `play` flavors.
 *
 * Updates [BackgroundMqttHost.online] and forwards structured path changes to
 * [RemoteBackend.onNetworkPathChanged] so Wi-Fi <-> cellular / VPN handovers immediately
 * reset backoff, clear stale direct-unreachable flags, and probe live broker sockets.
 */
internal object NetworkPathMonitor {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    @Volatile
    private var registered = false

    @Synchronized
    fun ensureRegistered(context: Context, backend: RemoteBackend) {
        if (registered) return
        val cm = context.applicationContext.getSystemService(ConnectivityManager::class.java) ?: return
        val callback = object : ConnectivityManager.NetworkCallback() {
            private var activeNetwork: Network? = cm.activeNetwork

            override fun onAvailable(network: Network) {
                activeNetwork = network
                BackgroundMqttHost.online.value = true
                dispatch(network, cm.getNetworkCapabilities(network), satisfied = true)
            }

            override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
                if (activeNetwork != null && activeNetwork != network) return
                activeNetwork = network
                val satisfied = capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                BackgroundMqttHost.online.value = satisfied
                dispatch(network, capabilities, satisfied = satisfied)
            }

            override fun onLost(network: Network) {
                if (activeNetwork != null && activeNetwork != network) return
                val fallback = cm.activeNetwork?.takeIf { it != network }
                activeNetwork = fallback
                if (fallback != null) {
                    BackgroundMqttHost.online.value = true
                    dispatch(fallback, cm.getNetworkCapabilities(fallback), satisfied = true)
                } else {
                    BackgroundMqttHost.online.value = false
                    scope.launch { backend.onNetworkPathChanged(false, "none") }
                }
            }

            private fun dispatch(network: Network, caps: NetworkCapabilities?, satisfied: Boolean) {
                val fingerprint = buildFingerprint(network, caps)
                scope.launch { backend.onNetworkPathChanged(satisfied, fingerprint) }
            }
        }
        val initial = cm.activeNetwork
        BackgroundMqttHost.online.value = initial != null
        try {
            cm.registerDefaultNetworkCallback(callback)
            registered = true
            if (initial != null) {
                val fp = buildFingerprint(initial, cm.getNetworkCapabilities(initial))
                scope.launch { backend.onNetworkPathChanged(true, fp) }
            }
        } catch (_: SecurityException) {
            // Fall back gracefully if ACCESS_NETWORK_STATE is restricted in a test harness.
        }
    }

    private fun buildFingerprint(network: Network, caps: NetworkCapabilities?): String {
        val transports = buildString {
            if (caps != null) {
                if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) append('W')
                if (caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) append('C')
                if (caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) append('E')
                if (caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) append('V')
            }
        }.ifEmpty { "U" }
        return "${network.networkHandle}:$transports"
    }
}

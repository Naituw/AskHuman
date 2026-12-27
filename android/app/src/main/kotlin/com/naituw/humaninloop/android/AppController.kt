package com.naituw.humaninloop.android

import android.content.Context
import com.naituw.humaninloop.android.platform.BackgroundMqttHost
import com.naituw.humaninloop.android.platform.FlavorCapabilities
import com.naituw.humaninloop.android.platform.FlavorCapabilitiesProvider
import com.naituw.humaninloop.android.push.AndroidNotificationPresenter
import com.naituw.humaninloop.android.push.FcmPushTransport
import java.io.File
import com.naituw.humaninloop.android.store.AndroidStoreFactory
import com.naituw.humaninloop.android.store.AndroidStores
import com.naituw.humaninloop.android.webview.WebViewPool
import com.naituw.humaninloop.engine.EngineEvent
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.mock.MockBackend
import com.naituw.humaninloop.store.DeliveryMode
import com.naituw.humaninloop.store.LocalStore
import com.naituw.humaninloop.store.UserPreferences
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch

sealed interface DeepLinkTarget {
    data class Request(val macId: String, val requestId: String) : DeepLinkTarget
    data class Agent(val macId: String, val agentKey: String) : DeepLinkTarget
    data class Todo(val todoId: String, val macId: String? = null) : DeepLinkTarget
}

/** Coordinates the active backend (real PhoneEngine or demo MockBackend), lifecycle, and shared app services. */
@OptIn(ExperimentalCoroutinesApi::class)
class AppController private constructor(private val appContext: Context) {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    val stores: AndroidStores = AndroidStoreFactory.create(appContext)
    val localStore: LocalStore get() = stores.localStore
    val capabilities: FlavorCapabilities = FlavorCapabilitiesProvider.capabilities
    val notificationPresenter = AndroidNotificationPresenter(appContext)
    val webViewPool: WebViewPool = WebViewPool

    private val realBackend: RemoteBackend = BackgroundMqttHost.get(appContext)
    private var mockBackend: MockBackend? = null

    private val _demoMode = MutableStateFlow(false)
    val demoMode: StateFlow<Boolean> = _demoMode.asStateFlow()

    private val _activeBackend = MutableStateFlow<RemoteBackend>(realBackend)
    val backend: RemoteBackend get() = _activeBackend.value

    val state: StateFlow<EngineState> = _activeBackend
        .flatMapLatest { it.state }
        .stateIn(scope, SharingStarted.Eagerly, realBackend.state.value)

    private val _events = MutableSharedFlow<EngineEvent>(extraBufferCapacity = 64)
    val events: SharedFlow<EngineEvent> = _events.asSharedFlow()

    private val _preferences = MutableStateFlow(localStore.preferences)
    val preferences: StateFlow<UserPreferences> = _preferences.asStateFlow()

    private val _deepLink = MutableStateFlow<DeepLinkTarget?>(null)
    val deepLink: StateFlow<DeepLinkTarget?> = _deepLink.asStateFlow()

    private val prefsLock = Any()
    private var started = false
    private var activityForeground = false

    init {
        scope.launch {
            _activeBackend.flatMapLatest { it.events }.collect { event ->
                if (!_demoMode.value) {
                    when (event) {
                        is EngineEvent.InboxSynced ->
                            notificationPresenter.reconcileActiveNotifications(event.macId, event.activeRequestIds)
                        is EngineEvent.MacUnpaired -> {
                            val id = event.macId
                            if (id != null) notificationPresenter.cancelAllForMac(id)
                            else notificationPresenter.cancelAll()
                            clearPlaintextShareCaches()
                        }
                        else -> Unit
                    }
                }
                _events.tryEmit(event)
            }
        }
    }

    fun ensureStarted() {
        if (started) return
        started = true
        scope.launch(Dispatchers.IO) {
            realBackend.start()
        }
    }

    fun onForegroundChanged(foreground: Boolean) {
        activityForeground = foreground
        scope.launch(Dispatchers.IO) {
            if (_demoMode.value) {
                backend.setForeground(foreground)
                realBackend.setForeground(false)
            } else {
                realBackend.setForeground(foreground)
            }
            if (foreground) {
                val freshPrefs = synchronized(prefsLock) { localStore.preferences }
                _preferences.value = freshPrefs
                if (!_demoMode.value) {
                    realBackend.flushPendingProbeAcks()
                    FcmPushTransport(appContext).renewIfDue()
                }
            } else if (!_demoMode.value && capabilities.supportsPersistentMqtt) {
                val mode = synchronized(prefsLock) { localStore.preferences.deliveryMode }
                if (mode == DeliveryMode.BG_MQTT || mode == DeliveryMode.HYBRID) {
                    capabilities.startPersistentMqtt(appContext)
                }
            }
        }
    }

    fun setDemoMode(enabled: Boolean) {
        if (_demoMode.value == enabled) return
        _demoMode.value = enabled
        if (enabled) {
            val mock = mockBackend ?: MockBackend().also { mockBackend = it }
            _activeBackend.value = mock
            scope.launch(Dispatchers.IO) {
                // Drop foreground presence on the real engine so Macs do not suppress background alerts while demoing.
                realBackend.setForeground(false)
                mock.start()
                mock.setForeground(activityForeground)
            }
        } else {
            _activeBackend.value = realBackend
            scope.launch(Dispatchers.IO) {
                realBackend.setForeground(activityForeground)
                if (activityForeground) {
                    realBackend.flushPendingProbeAcks()
                }
            }
        }
    }

    fun updatePreferences(transform: (UserPreferences) -> UserPreferences) {
        scope.launch(Dispatchers.IO) {
            val (previous, updated) = synchronized(prefsLock) {
                val current = localStore.preferences
                val next = transform(current)
                // Preserve store-managed offline unregister queue unless the caller explicitly modified it.
                val merged = if (next.pendingPushUnregisterMacIds == current.pendingPushUnregisterMacIds) {
                    next.copy(pendingPushUnregisterMacIds = localStore.preferences.pendingPushUnregisterMacIds)
                } else {
                    next
                }
                localStore.preferences = merged
                current to merged
            }
            _preferences.value = updated
            if (updated.deliveryMode != previous.deliveryMode) {
                backend.setDeliveryMode(updated.deliveryMode)
                if (capabilities.supportsPersistentMqtt) {
                    if (updated.deliveryMode == DeliveryMode.BG_MQTT || updated.deliveryMode == DeliveryMode.HYBRID) {
                        capabilities.startPersistentMqtt(appContext)
                    } else {
                        capabilities.stopPersistentMqtt(appContext)
                    }
                }
            }
        }
    }

    fun clearPlaintextShareCaches() {
        listOf("attachments", "camera").forEach { dirName ->
            File(appContext.cacheDir, dirName).deleteRecursively()
        }
    }

    fun postDeepLink(target: DeepLinkTarget?) {
        _deepLink.value = target
    }

    fun consumeDeepLink() {
        _deepLink.value = null
    }

    companion object {
        @Volatile
        private var singleton: AppController? = null

        fun get(context: Context): AppController =
            singleton ?: synchronized(this) {
                singleton ?: AppController(context.applicationContext).also { singleton = it }
            }
    }
}

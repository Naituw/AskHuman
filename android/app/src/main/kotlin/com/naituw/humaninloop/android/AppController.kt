package com.naituw.humaninloop.android

import android.content.Context
import androidx.compose.runtime.Stable
import com.naituw.humaninloop.android.platform.BackgroundMqttHost
import com.naituw.humaninloop.android.platform.FlavorCapabilities
import com.naituw.humaninloop.android.platform.FlavorCapabilitiesProvider
import com.naituw.humaninloop.android.push.AndroidNotificationPresenter
import com.naituw.humaninloop.android.push.FcmPushTransport
import com.naituw.humaninloop.android.push.UnifiedPushTransport
import com.naituw.humaninloop.android.store.AndroidStoreFactory
import com.naituw.humaninloop.android.store.AndroidStores
import com.naituw.humaninloop.android.store.R as StoreR
import com.naituw.humaninloop.android.store.VaultCorruptedException
import com.naituw.humaninloop.android.webview.WebViewPool
import com.naituw.humaninloop.engine.EngineEvent
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.RemoteBackend
import com.naituw.humaninloop.mock.MockBackend
import com.naituw.humaninloop.store.DeliveryMode
import com.naituw.humaninloop.store.LocalStore
import com.naituw.humaninloop.store.UserPreferences
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.shareIn
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

sealed interface DeepLinkTarget {
    data class Request(val macId: String, val requestId: String) : DeepLinkTarget
    data class Agent(val macId: String, val agentKey: String) : DeepLinkTarget
    data class Todo(val todoId: String, val macId: String? = null) : DeepLinkTarget
    data class DeliveryProbe(val macId: String) : DeepLinkTarget
}

/** Coordinates the active backend (real PhoneEngine or demo MockBackend), lifecycle, and shared app services. */
@Stable
@OptIn(ExperimentalCoroutinesApi::class)
class AppController private constructor(private val appContext: Context) {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    val stores: AndroidStores get() = AndroidStoreFactory.create(appContext)
    val localStore: LocalStore get() = stores.localStore
    val capabilities: FlavorCapabilities = FlavorCapabilitiesProvider.capabilities
    val notificationPresenter by lazy { AndroidNotificationPresenter(appContext) }
    val webViewPool: WebViewPool = WebViewPool

    private val realBackend by lazy { BackgroundMqttHost.get(appContext) }
    private val _ready = MutableStateFlow(false)
    val ready = _ready.asStateFlow()
    private val _vaultError = MutableStateFlow<String?>(null)
    val vaultError: StateFlow<String?> = _vaultError.asStateFlow()
    internal var canResetVault = false
        private set
    private var initializing = false
    private var mockBackend: MockBackend? = null

    private val _demoMode = MutableStateFlow(false)
    val demoMode: StateFlow<Boolean> = _demoMode.asStateFlow()

    private val _activeBackend = MutableStateFlow<RemoteBackend?>(null)
    val backend: RemoteBackend get() = _activeBackend.value ?: realBackend

    val state: StateFlow<EngineState> = _activeBackend.filterNotNull()
        .flatMapLatest { it.state }
        .stateIn(scope, SharingStarted.Eagerly, EngineState())

    val events: SharedFlow<EngineEvent> = _activeBackend.filterNotNull()
        .flatMapLatest { it.events }
        .shareIn(scope, SharingStarted.Eagerly)

    private val _preferences = MutableStateFlow(UserPreferences())
    val preferences: StateFlow<UserPreferences> = _preferences.asStateFlow()

    private val _deepLink = MutableStateFlow<DeepLinkTarget?>(null)
    val deepLink: StateFlow<DeepLinkTarget?> = _deepLink.asStateFlow()

    private val prefsLock = Mutex()
    private val activityForeground = MutableStateFlow(false)

    init {
        ensureStarted()
    }

    fun ensureStarted() = initialize(reset = false)

    fun resetVaultAndRetry() = initialize(reset = canResetVault)

    private fun initialize(reset: Boolean) {
        if (initializing || _ready.value) return
        initializing = true
        _vaultError.value = null
        scope.launch {
            try {
                withContext(Dispatchers.IO) {
                    if (reset) {
                        notificationPresenter.cancelAll()
                        AndroidStoreFactory.resetCorruptedVault(appContext)
                    }
                    realBackend.setForeground(activityForeground.value)
                    realBackend.start()
                    _preferences.value = localStore.preferences
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                canResetVault = error is VaultCorruptedException
                _vaultError.value = appContext.getString(
                    if (canResetVault) StoreR.string.vault_unreadable else StoreR.string.vault_unavailable,
                )
                return@launch
            } finally {
                initializing = false
            }
            canResetVault = false
            _activeBackend.value = realBackend
            _ready.value = true
            onForegroundChanged(activityForeground.value)
            if (capabilities.supportsPersistentMqtt) {
                // Establish service ownership while visible, including after the first pairing.
                combine(realBackend.state, activityForeground, demoMode) { state, visible, demo ->
                    visible && !demo && state.macs.isNotEmpty() &&
                        (state.deliveryMode == DeliveryMode.BG_MQTT || state.deliveryMode == DeliveryMode.HYBRID)
                }.distinctUntilChanged().collect { start ->
                    if (start) capabilities.startPersistentMqtt(appContext)
                }
            }
        }
    }

    fun onForegroundChanged(foreground: Boolean) {
        activityForeground.value = foreground
        if (!_ready.value) return
        scope.launch(Dispatchers.IO) {
            if (_demoMode.value) {
                backend.setForeground(foreground)
                realBackend.setForeground(false)
            } else {
                realBackend.setForeground(foreground)
            }
            if (foreground) {
                _preferences.value = localStore.preferences
                capabilities.refreshPersistentMqttStatus(appContext)
                if (!_demoMode.value) {
                    realBackend.flushPendingProbeAcks()
                    FcmPushTransport(appContext).renewIfDue()
                    UnifiedPushTransport(appContext).renewIfDue()
                }
            }
        }
    }

    fun setDemoMode(enabled: Boolean) {
        if (_demoMode.value == enabled) return
        _demoMode.value = enabled
        if (enabled) {
            val mock = MockBackend().also { mockBackend = it }
            _activeBackend.value = mock
            scope.launch(Dispatchers.IO) {
                // Drop foreground presence on the real engine so Macs do not suppress background alerts while demoing.
                realBackend.setForeground(false)
                mock.start()
                mock.setForeground(activityForeground.value)
            }
        } else {
            mockBackend = null
            _activeBackend.value = realBackend
            scope.launch(Dispatchers.IO) {
                realBackend.setForeground(activityForeground.value)
                if (activityForeground.value) {
                    realBackend.flushPendingProbeAcks()
                }
            }
        }
    }

    fun updatePreferences(transform: (UserPreferences) -> UserPreferences) {
        scope.launch(Dispatchers.IO) {
            prefsLock.withLock {
                val current = localStore.preferences
                val next = transform(current)
                if (next.deliveryMode != current.deliveryMode) {
                    // The real engine queues gateway unregister and disables Firebase on FCM exit.
                    realBackend.setDeliveryMode(next.deliveryMode)
                }
                val latest = localStore.preferences
                val merged = if (next.pendingPushUnregisterMacIds == current.pendingPushUnregisterMacIds) {
                    next.copy(pendingPushUnregisterMacIds = latest.pendingPushUnregisterMacIds)
                } else {
                    next
                }
                if (merged != latest) localStore.preferences = merged
                _preferences.value = merged
            }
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

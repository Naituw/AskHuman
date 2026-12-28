package com.naituw.humaninloop.android.ui.request

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.text.format.Formatter
import android.webkit.HttpAuthHandler
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.content.ContextCompat
import androidx.webkit.ProxyConfig
import androidx.webkit.ProxyController
import androidx.webkit.WebViewFeature
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.launchUi
import com.naituw.humaninloop.engine.LocalPreviewChannel
import com.naituw.humaninloop.engine.LocalPreviewException
import com.naituw.humaninloop.engine.LocalPreviewTarget
import com.naituw.humaninloop.engine.LocalWebProxy
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.engine.RemoteBackend
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.ByteArrayInputStream
import java.util.concurrent.ConcurrentHashMap
import kotlin.coroutines.resume

private object PreviewProxyLease {
    @Volatile
    private var activeToken: String? = null

    suspend fun install(context: Context, port: Int, token: String): Boolean {
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)) return false
        val executor = ContextCompat.getMainExecutor(context)
        val builder = ProxyConfig.Builder().addProxyRule("http://127.0.0.1:$port")
        if (WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE_REVERSE_BYPASS)) {
            builder.addBypassRule(LocalPreviewTarget.PROXY_HOST).setReverseBypassEnabled(true)
        } else {
            builder.addBypassRule("appassets.askhuman.invalid")
                .addBypassRule("inline.askhuman.invalid")
                .addBypassRule("sandbox.askhuman.invalid")
        }
        activeToken = token
        return suspendCancellableCoroutine { cont ->
            ProxyController.getInstance().setProxyOverride(builder.build(), executor) {
                if (cont.isActive) cont.resume(true)
            }
        }
    }

    fun release(context: Context, token: String) {
        if (activeToken != token) return
        activeToken = null
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)) return
        ProxyController.getInstance().clearProxyOverride(ContextCompat.getMainExecutor(context)) {}
    }
}

private data class PreviewSessionHandle(
    val port: Int,
    val password: String,
    val token: String,
    val broker: Boolean,
)

private data class PreviewFailure(
    val message: String,
    val offerBroker: Boolean = false,
)

private data class SecondaryPortRequest(
    val port: Int,
    val decision: CompletableDeferred<Boolean>,
)

@Composable
internal fun LocalPreviewDialog(
    target: LocalPreviewTarget,
    mac: MacRuntimeState,
    backend: RemoteBackend,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    var attempt by remember { mutableIntStateOf(0) }
    var useBroker by remember { mutableStateOf(false) }
    var readyHandle by remember { mutableStateOf<PreviewSessionHandle?>(null) }
    var failure by remember { mutableStateOf<PreviewFailure?>(null) }
    var brokerBytes by remember { mutableStateOf<Long?>(null) }
    var currentPort by remember { mutableIntStateOf(target.port) }
    var canGoBack by remember { mutableStateOf(false) }
    var externalLinkPrompt by remember { mutableStateOf<String?>(null) }
    var webViewRef by remember { mutableStateOf<WebView?>(null) }

    val portDecisions = remember { ConcurrentHashMap<Int, Boolean>().apply { put(target.port, true) } }
    val portPromptMutex = remember { Mutex() }
    var activePortPrompt by remember { mutableStateOf<SecondaryPortRequest?>(null) }

    suspend fun authorizePort(port: Int): Boolean {
        portDecisions[port]?.let { return it }
        return portPromptMutex.withLock {
            portDecisions[port]?.let { return@withLock it }
            val deferred = CompletableDeferred<Boolean>()
            withContext(Dispatchers.Main.immediate) {
                activePortPrompt = SecondaryPortRequest(port, deferred)
            }
            try {
                val allowed = deferred.await()
                portDecisions[port] = allowed
                allowed
            } finally {
                withContext(Dispatchers.Main.immediate) {
                    if (activePortPrompt?.decision === deferred) activePortPrompt = null
                }
            }
        }
    }

    LaunchedEffect(attempt, useBroker, mac.macId) {
        readyHandle = null
        failure = null
        brokerBytes = if (useBroker) 0L else null
        currentPort = target.port
        canGoBack = false

        var channel: LocalPreviewChannel? = null
        var proxy: LocalWebProxy? = null
        var proxyToken: String? = null
        try {
            val opened = backend.openLocalPreview(mac.macId, broker = useBroker)
            channel = opened
            for (event in opened.events) {
                when (event) {
                    LocalPreviewChannel.Event.Ready -> {
                        val localProxy = LocalWebProxy(opened, ::authorizePort)
                        proxy = localProxy
                        val boundPort = localProxy.start()
                        val token = localProxy.password
                        proxyToken = token
                        val installed = PreviewProxyLease.install(context, boundPort, token)
                        if (!installed) {
                            failure = PreviewFailure(context.getString(R.string.local_preview_proxy_unsupported))
                            break
                        }
                        readyHandle = PreviewSessionHandle(boundPort, localProxy.password, token, useBroker)
                    }
                    is LocalPreviewChannel.Event.Data -> {
                        proxy?.receive(event.bytes)
                    }
                    is LocalPreviewChannel.Event.Usage -> {
                        brokerBytes = event.bytes
                    }
                }
            }
            if (failure == null) {
                failure = PreviewFailure(context.getString(R.string.local_preview_disconnected))
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: LocalPreviewException.NoDirectPath) {
            failure = PreviewFailure(
                message = context.getString(R.string.local_preview_no_direct),
                offerBroker = !mac.isDirect,
            )
        } catch (_: LocalPreviewException.Unsupported) {
            failure = PreviewFailure(context.getString(R.string.local_preview_unsupported))
        } catch (_: Exception) {
            failure = PreviewFailure(context.getString(R.string.local_preview_cannot_connect))
        } finally {
            readyHandle = null
            proxyToken?.let { PreviewProxyLease.release(context, it) }
            proxy?.stop()
            channel?.let { ch -> runCatching { ch.close() } }
        }
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        BackHandler {
            val wv = webViewRef
            if (wv != null && wv.canGoBack()) wv.goBack() else onDismiss()
        }
        Surface(
            modifier = Modifier.fillMaxSize(),
            color = MaterialTheme.colorScheme.background,
        ) {
            Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
                Row(
                    modifier = Modifier.fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surfaceContainerLow)
                        .padding(horizontal = 4.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconButton(onClick = onDismiss) {
                        Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.action_close))
                    }
                    Column(Modifier.weight(1f), horizontalAlignment = Alignment.CenterHorizontally) {
                        Text(
                            "localhost:$currentPort",
                            style = MaterialTheme.typography.titleSmall,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        val route = when {
                            readyHandle == null -> mac.displayName
                            brokerBytes != null -> {
                                val size = Formatter.formatShortFileSize(context, brokerBytes ?: 0L)
                                "${mac.displayName} · ${stringResource(R.string.local_preview_route_broker, size)}"
                            }
                            else -> "${mac.displayName} · ${stringResource(R.string.local_preview_route_direct)}"
                        }
                        Text(
                            route,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    IconButton(onClick = { webViewRef?.goBack() }, enabled = readyHandle != null && canGoBack) {
                        Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = stringResource(R.string.action_back))
                    }
                    IconButton(onClick = { webViewRef?.reload() }, enabled = readyHandle != null) {
                        Icon(Icons.Rounded.Refresh, contentDescription = stringResource(R.string.action_refresh))
                    }
                }

                Box(Modifier.weight(1f).fillMaxWidth()) {
                    val handle = readyHandle
                    val fail = failure
                    when {
                        fail != null -> {
                            Column(
                                modifier = Modifier.align(Alignment.Center).padding(horizontal = 28.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Icon(
                                    Icons.Rounded.WifiOff,
                                    contentDescription = null,
                                    modifier = Modifier.size(44.dp),
                                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                Text(fail.message, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
                                if (fail.offerBroker) {
                                    Text(
                                        stringResource(R.string.local_preview_broker_note),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        textAlign = TextAlign.Center,
                                    )
                                }
                                Button(
                                    onClick = {
                                        useBroker = false
                                        attempt++
                                    },
                                    shape = CircleShape,
                                ) {
                                    Text(stringResource(R.string.action_try_again))
                                }
                                if (fail.offerBroker) {
                                    TextButton(
                                        onClick = {
                                            useBroker = true
                                            attempt++
                                        },
                                    ) {
                                        Text(stringResource(R.string.local_preview_use_broker))
                                    }
                                }
                            }
                        }
                        handle == null -> {
                            Column(
                                modifier = Modifier.align(Alignment.Center),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                CircularProgressIndicator()
                                Text(
                                    stringResource(R.string.status_connecting),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                        else -> {
                            key(handle.token) {
                                LocalPreviewWebView(
                                    target = target,
                                    password = handle.password,
                                    onWebViewReady = { webViewRef = it },
                                    onPortChanged = { currentPort = it },
                                    onCanGoBackChanged = { canGoBack = it },
                                    onExternalLink = { externalLinkPrompt = it },
                                    onMainFrameError = { msg -> failure = PreviewFailure(msg) },
                                    modifier = Modifier.fillMaxSize(),
                                )
                            }
                        }
                    }
                }
            }
        }

        activePortPrompt?.let { prompt ->
            AlertDialog(
                onDismissRequest = { prompt.decision.complete(false) },
                title = { Text(stringResource(R.string.local_preview_allow_port_title, prompt.port, mac.displayName)) },
                text = { Text(stringResource(R.string.local_preview_allow_port_body)) },
                dismissButton = {
                    TextButton(onClick = { prompt.decision.complete(false) }) {
                        Text(stringResource(R.string.local_preview_dont_allow))
                    }
                },
                confirmButton = {
                    TextButton(onClick = { prompt.decision.complete(true) }) {
                        Text(stringResource(R.string.local_preview_allow))
                    }
                },
            )
        }

        externalLinkPrompt?.let { url ->
            AlertDialog(
                onDismissRequest = { externalLinkPrompt = null },
                title = { Text(stringResource(R.string.attachment_open_browser)) },
                text = { Text(url) },
                dismissButton = {
                    TextButton(onClick = { externalLinkPrompt = null }) {
                        Text(stringResource(R.string.action_cancel))
                    }
                },
                confirmButton = {
                    TextButton(onClick = {
                        externalLinkPrompt = null
                        scope.launchUi(context) {
                            context.startActivity(
                                Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE),
                            )
                        }
                    }) { Text(stringResource(R.string.action_open)) }
                },
            )
        }
    }
}

private fun isBlockedPreviewSubresource(uri: Uri): Boolean {
    val scheme = uri.scheme?.lowercase() ?: return true
    if (scheme == "file" || scheme == "content") return true
    if (scheme == "data" || scheme == "blob" || scheme == "about") return false
    val host = uri.host?.lowercase() ?: return true
    if (host == LocalPreviewTarget.PROXY_HOST) return false
    return host == "localhost" ||
        host.endsWith(".localhost") ||
        host.startsWith("127.") ||
        host == "::1" ||
        host == "[::1]" ||
        host == "0.0.0.0"
}

@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun LocalPreviewWebView(
    target: LocalPreviewTarget,
    password: String,
    onWebViewReady: (WebView?) -> Unit,
    onPortChanged: (Int) -> Unit,
    onCanGoBackChanged: (Boolean) -> Unit,
    onExternalLink: (String) -> Unit,
    onMainFrameError: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val webView = remember(password) {
        var authAttempts = 0
        WebView(context).apply {
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            @Suppress("DEPRECATION")
            settings.databaseEnabled = false
            @Suppress("DEPRECATION")
            settings.saveFormData = false
            webViewClient = object : WebViewClient() {
                override fun onReceivedHttpAuthRequest(
                    view: WebView?,
                    handler: HttpAuthHandler?,
                    host: String?,
                    realm: String?,
                ) {
                    if (host == "127.0.0.1" && realm == "AskHuman" && authAttempts < 3) {
                        authAttempts++
                        handler?.proceed("AskHuman", password)
                    } else {
                        handler?.cancel()
                    }
                }

                override fun shouldInterceptRequest(view: WebView?, request: WebResourceRequest?): WebResourceResponse? {
                    val uri = request?.url ?: return null
                    if (isBlockedPreviewSubresource(uri)) {
                        return WebResourceResponse(
                            "text/plain",
                            "utf-8",
                            403,
                            "Blocked",
                            emptyMap(),
                            ByteArrayInputStream(ByteArray(0)),
                        )
                    }
                    return null
                }

                override fun shouldOverrideUrlLoading(view: WebView?, request: WebResourceRequest?): Boolean {
                    val req = request ?: return false
                    if (!req.isForMainFrame) return false
                    val raw = req.url?.toString() ?: return true
                    val local = LocalPreviewTarget.parse(raw)
                    if (local != null) {
                        if (req.url.host.equals(LocalPreviewTarget.PROXY_HOST, ignoreCase = true)) {
                            return false
                        }
                        view?.loadUrl(local.url)
                        return true
                    }
                    val scheme = req.url.scheme?.lowercase()
                    if ((scheme == "http" || scheme == "https") && req.hasGesture() && !LocalPreviewTarget.isLoopback(raw)) {
                        onExternalLink(raw)
                    }
                    return true
                }

                override fun onPageFinished(view: WebView?, url: String?) {
                    val parsed = url?.let { LocalPreviewTarget.parse(it) }
                    if (parsed != null) onPortChanged(parsed.port)
                    onCanGoBackChanged(view?.canGoBack() == true)
                }

                override fun onReceivedError(view: WebView?, request: WebResourceRequest?, error: WebResourceError?) {
                    if (request?.isForMainFrame == true) {
                        val desc = error?.description?.toString()?.takeIf { it.isNotBlank() }
                            ?: context.getString(R.string.local_preview_cannot_connect)
                        onMainFrameError(desc)
                    }
                }
            }
            loadUrl(target.url)
        }
    }

    DisposableEffect(webView) {
        onWebViewReady(webView)
        onDispose {
            onWebViewReady(null)
            webView.stopLoading()
            webView.clearCache(true)
            webView.clearFormData()
            webView.clearHistory()
            webView.destroy()
        }
    }

    AndroidView(factory = { webView }, modifier = modifier)
}

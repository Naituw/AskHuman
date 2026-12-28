package com.naituw.humaninloop.engine

import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.AssetKey
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.io.IOException

private fun chunkCount(size: Int) = maxOf(1, (size + ASSET_CHUNK_BYTES - 1) / ASSET_CHUNK_BYTES)

internal class Download(val expectedHash: String?) {
    val result = CompletableDeferred<ByteArray>()
    var buffer: ByteArray? = null
    var hash: String? = null
    var start = 0
    val indices = mutableSetOf<Int>()
    var timeout: Job? = null
    var html: HtmlDownload? = null
}

private fun PhoneEngine.assetMeta(mac: String, assetId: String): AssetRef? {
    for (item in current.inbox) {
        if (item.macId != mac) continue
        val view = item.view ?: continue
        val files = view.ask?.message?.files.orEmpty() + view.inlineAssets.mapNotNull { it.asset }
        files.find { it.assetId == assetId }?.let { return it }
    }
    for ((key, exchange) in current.historyExchanges) {
        if (key.macId != mac) continue
        val files = exchange.pictures + exchange.inlineAssets.mapNotNull { it.asset } + exchange.qs.flatMap { it.pictures }
        files.find { it.assetId == assetId }?.let { return it }
    }
    return resolvedAssets[mac to assetId]
}

private fun PhoneEngine.originalHash(mac: String, assetId: String): String? =
    assetMeta(mac, assetId)?.sha256

internal suspend fun PhoneEngine.beginDownload(key: AssetKey): CompletableDeferred<ByteArray> {
    require(key.variant == null || key.variant == "preview")
    val meta = assetMeta(key.macId, key.assetId)
    val hash = meta?.sha256
    val original = key.copy(variant = null)
    store.asset(original, hash)?.let { return CompletableDeferred(it) }
    if (key.variant != null) store.asset(key)?.let { return CompletableDeferred(it) }
    val mac = current.macs.getValue(key.macId)
    val target = if (mac.caps.assetPreview) key else original
    downloads[target]?.let { return it.result }
    check(current.foreground && mac.online) { COMPUTER_OFFLINE }
    val download = Download(hash)
    if (target.variant == null &&
        !isDirectMac(key.macId) &&
        directAccel[key.macId]?.connection == null &&
        capabilities.binary &&
        mac.caps.binary &&
        mac.caps.htmlBlocks &&
        meta != null &&
        meta.mime == "text/html" &&
        meta.size > ASSET_CHUNK_BYTES.toULong()
    ) {
        download.html = HtmlDownload()
    }
    downloads[target] = download
    requestWindow(target, download)
    return download.result
}

private suspend fun PhoneEngine.requestWindow(key: AssetKey, download: Download) {
    val mac = current.macs[key.macId]
    val html = download.html
    val sent = if (html != null && mac != null && mac.caps.htmlBlocks && mac.caps.binary && capabilities.binary) {
        send(key.macId, html.nextRequest(key.assetId))
    } else {
        download.html = null
        val get = AssetGet(key.assetId, download.start.toULong(), MAX_ASSET_CHUNKS_PER_GET.toULong(), key.variant)
        send(key.macId, get)
    }
    if (sent == null) return failDownload(key, COMPUTER_OFFLINE)
    download.timeout?.cancel()
    download.timeout = scope.launch {
        delay(30_000)
        post {
            // A preview can move to the original key while this window is in flight.
            val pending = downloads.entries.firstOrNull { it.value === download } ?: return@post
            failDownload(pending.key, "Download timed out")
        }
    }
}

private suspend fun PhoneEngine.restartHtmlAsOriginal(key: AssetKey, download: Download) {
    download.html = null
    download.buffer = null
    download.hash = null
    download.start = 0
    download.indices.clear()
    download.timeout?.cancel()
    download.timeout = null
    requestWindow(key, download)
}

internal suspend fun PhoneEngine.promoteHtmlDownloadsToDirect(macId: String) {
    val promoted = downloads.entries.filter { (key, dl) -> key.macId == macId && dl.html != null }
    for ((key, dl) in promoted) {
        restartHtmlAsOriginal(key, dl)
    }
}

internal suspend fun PhoneEngine.receiveHtmlChunk(mac: String, chunk: HtmlChunk, blob: ByteArray?) {
    val key = AssetKey(mac, chunk.assetId, null)
    val download = downloads[key] ?: return
    val html = download.html ?: return
    if (html.ticket != chunk.ticket) return
    val data = blob ?: return restartHtmlAsOriginal(key, download)
    val step = try {
        html.receive(chunk, data, mac, store)
    } catch (_: IllegalArgumentException) {
        // The file on the Mac may have changed between the manifest and a range read.
        return restartHtmlAsOriginal(key, download)
    }
    when (step) {
        HtmlDownload.Step.Waiting -> return
        is HtmlDownload.Step.More -> requestWindow(key, download)
        is HtmlDownload.Step.Complete -> {
            val bytes = step.bytes
            val digest = sha256Hex(bytes)
            val required = download.expectedHash
            if ((html.digest == null && required == null) ||
                listOfNotNull(html.digest, required).any { !it.equals(digest, ignoreCase = true) }
            ) return failDownload(key, "Asset checksum mismatch")
            store.saveAsset(key, bytes, digest)
            if (html.map.isNotEmpty()) store.saveHtmlBlockMap(mac, key.assetId, html.map)
            downloads.remove(key)
            download.timeout?.cancel()
            download.result.complete(bytes)
            downloads.remove(key.copy(variant = "preview"))?.let {
                it.timeout?.cancel()
                it.result.complete(bytes)
            }
        }
    }
}

private fun PhoneEngine.failDownload(key: AssetKey, reason: String) {
    val download = downloads.remove(key) ?: return
    download.timeout?.cancel()
    download.result.completeExceptionally(IOException(reason))
}

internal suspend fun PhoneEngine.failAsset(mac: String, error: AssetError) {
    if (error.reason == "changed") {
        val original = AssetKey(mac, error.assetId, null)
        val dl = downloads[original]
        if (dl?.html != null) {
            restartHtmlAsOriginal(original, dl)
            return
        }
    }
    downloads.keys.filter { it.macId == mac && it.assetId == error.assetId }.forEach { failDownload(it, error.reason) }
}

internal fun PhoneEngine.failLinks(mac: String?) {
    for (key in links.keys.filter { mac == null || it.first == mac }) {
        links.remove(key)?.completeExceptionally(IOException(COMPUTER_OFFLINE))
    }
    for (key in exchangeReads.keys.filter { mac == null || it.first == mac }) {
        exchangeReads.remove(key)?.deferred?.completeExceptionally(IOException(COMPUTER_OFFLINE))
    }
}

internal fun PhoneEngine.failTransfers(mac: String?) {
    failLinks(mac)
    for (key in downloads.keys.filter { mac == null || it.macId == mac }) failDownload(key, "Transfer cancelled")
    uploadBytes.keys.removeAll { mac == null || current.uploads[it]?.macId == mac }
}

internal suspend fun PhoneEngine.receiveChunk(mac: String, chunk: AssetChunk, blob: ByteArray?) {
    val key = AssetKey(mac, chunk.assetId, chunk.variant?.takeUnless { it == "original" })
    val preview = key.copy(variant = "preview")
    // A Mac may answer a preview request with the original when downscaling saved no bytes.
    if (key.variant == null && key !in downloads) downloads.remove(preview)?.let { downloads[key] = it }
    val download = downloads[key] ?: return
    val size = chunk.size.toInt()
    val count = chunkCount(size)
    val data = try { blob ?: decodeBase64Url(chunk.data) } catch (_: IllegalArgumentException) {
        return failDownload(key, "Invalid chunk encoding")
    }
    if (chunk.size > MAX_ASSET_BYTES.toULong() || chunk.total != count.toULong() || chunk.index >= chunk.total) {
        return failDownload(key, "Invalid chunk metadata")
    }
    val index = chunk.index.toInt()
    val offset = index * ASSET_CHUNK_BYTES
    val buffer = download.buffer ?: ByteArray(size).also { download.buffer = it }
    if (size != buffer.size || data.size != minOf(ASSET_CHUNK_BYTES, size - offset)) {
        return failDownload(key, "Invalid chunk size")
    }
    val end = minOf(download.start + MAX_ASSET_CHUNKS_PER_GET, count)
    if (index !in download.start until end || !download.indices.add(index)) return
    if (chunk.sha256 != null) download.hash = chunk.sha256
    data.copyInto(buffer, offset)
    if (download.indices.size != end) return
    if (end < count) {
        download.start = end
        return requestWindow(key, download)
    }
    val digest = sha256Hex(buffer)
    val required = download.expectedHash.takeIf { key.variant == null }
    if ((download.hash == null && required == null) ||
        listOfNotNull(download.hash, required).any { !it.equals(digest, ignoreCase = true) }
    ) return failDownload(key, "Asset checksum mismatch")
    store.saveAsset(key, buffer, digest)
    downloads.remove(key)
    download.timeout?.cancel()
    download.result.complete(buffer)
    if (key.variant == null) downloads.remove(preview)?.let {
        it.timeout?.cancel()
        it.result.complete(buffer)
    }
}

internal fun PhoneEngine.beginUpload(
    mac: String, id: String, name: String, mime: String, data: ByteArray, target: UploadScope?,
): ByteArray {
    if ((mac to id) in cancelledUploads) throw CancellationException("Upload cancelled")
    require(mac in current.macs)
    require(data.size <= MAX_ASSET_BYTES)
    val owner = target ?: UploadScope(requestId = checkNotNull(current.activeRequest?.takeIf { it.macId == mac }) {
        "Open the request or specify an upload scope"
    }.requestId)
    require(current.uploads.values.count { it.macId == mac && it.begin.scope == owner && it.status != "error" } < MAX_REPLY_ATTACHMENTS)
    val bytes = data.copyOf()
    val begin = UploadBegin(id, name, mime, bytes.size.toULong(), chunkCount(bytes.size).toULong(), sha256Hex(bytes), owner)
    current = current.copy(uploads = current.uploads + (id to UploadState(mac, begin)))
    return bytes
}

internal suspend fun PhoneEngine.activateUpload(mac: String, id: String, bytes: ByteArray) {
    val state = current.uploads[id] ?: return
    if ((mac to id) in cancelledUploads) return
    uploadBytes[id] = bytes
    startUploadIfReady(state)
}

internal suspend fun PhoneEngine.removeUpload(mac: String, id: String) {
    val state = current.uploads[id] ?: return
    if (state.macId != mac) return
    val active = uploadBytes.remove(id) != null || state.complete
    sessions[mac]?.uploadsStarted?.remove(id)
    current = current.copy(uploads = current.uploads - id)
    if (active) send(mac, UploadCancel(id))
}

internal suspend fun PhoneEngine.uploadAck(mac: String, ack: UploadAck) {
    val id = ack.uploadId
    val old = current.uploads[id] ?: return
    val peer = sessions[mac] ?: return
    if (old.macId != mac || ack.nextIndex > old.begin.chunks || id !in peer.uploadsStarted) return
    val bytes = uploadBytes[id] ?: return
    val updated = old.copy(nextIndex = ack.nextIndex, status = ack.status, reason = ack.reason)
    current = current.copy(uploads = current.uploads + (id to updated))
    if (ack.status == "error" || updated.complete) {
        uploadBytes.remove(id)
        peer.uploadsStarted.remove(id)
        return
    }
    // ACKs are aligned to absolute multiples of four, including after a partial resume.
    val start = ack.nextIndex.toInt()
    val nextBoundary = (start / UPLOAD_ACK_EVERY_CHUNKS + 1) * UPLOAD_ACK_EVERY_CHUNKS
    for (index in start until minOf(nextBoundary, old.begin.chunks.toInt())) {
        if ((mac to id) in cancelledUploads) return
        val offset = index * ASSET_CHUNK_BYTES
        val chunk = bytes.copyOfRange(offset, minOf(offset + ASSET_CHUNK_BYTES, bytes.size))
        if (send(mac, UploadChunk(id, index.toULong()), chunk) == null) break
    }
}

internal suspend fun PhoneEngine.resumeDownloads(id: String) {
    for ((key, download) in downloads.filterKeys { it.macId == id }) requestWindow(key, download)
}

private suspend fun PhoneEngine.startUploadIfReady(state: UploadState) {
    val mac = state.macId
    val id = state.begin.uploadId
    val peer = sessions[mac] ?: return
    if ((mac to id) in cancelledUploads) return
    if (!current.foreground || current.macs[mac]?.fullSynced != true || id in peer.uploadsStarted) return
    if (send(mac, state.begin) != null) peer.uploadsStarted.add(id)
}

internal suspend fun PhoneEngine.resumeUploads(mac: String) {
    for ((id, state) in current.uploads) {
        if (state.macId == mac && id in uploadBytes) startUploadIfReady(state)
    }
}

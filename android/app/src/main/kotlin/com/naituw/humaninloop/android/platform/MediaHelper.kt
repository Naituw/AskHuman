package com.naituw.humaninloop.android.platform

import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.net.Uri
import android.provider.OpenableColumns
import androidx.core.content.FileProvider
import com.naituw.humaninloop.protocol.MAX_ASSET_BYTES
import com.naituw.humaninloop.protocol.MAX_IMAGE_EDGE
import com.naituw.humaninloop.protocol.sha256Hex
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import kotlin.math.roundToInt

class MediaAsset(val name: String, val mime: String, val bytes: ByteArray) {
    init {
        require(bytes.size <= MAX_ASSET_BYTES) { "Attachment exceeds 10 MiB" }
    }
    val sha256 = sha256Hex(bytes)
}

class MediaHelper(context: Context) {
    private val app = context.applicationContext
    private val resolver = app.contentResolver

    suspend fun load(uri: Uri): MediaAsset = withContext(Dispatchers.IO) {
        val columns = arrayOf(OpenableColumns.DISPLAY_NAME)
        val name = resolver.query(uri, columns, null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) else null
        }?.substringAfterLast('/')?.substringAfterLast('\\')?.takeIf { it.isNotBlank() } ?: "attachment"
        val bytes = resolver.openInputStream(uri)?.use { input ->
            val output = ByteArrayOutputStream()
            val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
            while (true) {
                val count = input.read(buffer)
                if (count < 0) break
                require(output.size() + count <= MAX_ASSET_BYTES) { "Attachment exceeds 10 MiB" }
                output.write(buffer, 0, count)
            }
            output.toByteArray()
        } ?: throw IOException("Cannot open attachment")

        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        if (maxOf(bounds.outWidth, bounds.outHeight) > MAX_IMAGE_EDGE) {
            MediaAsset(name.substringBeforeLast('.') + ".jpg", "image/jpeg", resize(bytes))
        } else {
            MediaAsset(name, bounds.outMimeType ?: resolver.getType(uri) ?: "application/octet-stream", bytes)
        }
    }

    private fun resize(data: ByteArray): ByteArray {
        val source = ImageDecoder.createSource(ByteBuffer.wrap(data))
        val bitmap = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
            val size = info.size
            val ratio = MAX_IMAGE_EDGE.toDouble() / maxOf(size.width, size.height)
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            decoder.setTargetSize(
                (size.width * ratio).roundToInt().coerceAtLeast(1),
                (size.height * ratio).roundToInt().coerceAtLeast(1),
            )
        }
        return try {
            val out = ByteArrayOutputStream()
            if (!bitmap.compress(Bitmap.CompressFormat.JPEG, 90, out)) throw IOException("Cannot encode JPEG")
            out.toByteArray()
        } finally {
            bitmap.recycle()
        }
    }

    private fun attachmentUri(asset: MediaAsset): Uri {
        val dir = File(app.cacheDir, "attachments").apply { mkdirs() }
        val file = File.createTempFile("share-", ".${imageExtensionForMime(asset.mime)}", dir)
        file.writeBytes(asset.bytes)
        return FileProvider.getUriForFile(app, "${app.packageName}.fileprovider", file, asset.name)
    }

    suspend fun openIntent(asset: MediaAsset): Intent = withContext(Dispatchers.IO) {
        Intent(Intent.ACTION_VIEW).setDataAndType(attachmentUri(asset), asset.mime)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }

    suspend fun shareIntent(asset: MediaAsset, existingUri: Uri? = null): Intent = withContext(Dispatchers.IO) {
        val uri = existingUri ?: attachmentUri(asset)
        Intent(Intent.ACTION_SEND).apply {
            type = asset.mime
            putExtra(Intent.EXTRA_STREAM, uri)
            clipData = ClipData.newUri(resolver, asset.name, uri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
    }

    fun createDocumentIntent(asset: MediaAsset): Intent = Intent(Intent.ACTION_CREATE_DOCUMENT)
        .addCategory(Intent.CATEGORY_OPENABLE)
        .setType(asset.mime)
        .putExtra(Intent.EXTRA_TITLE, asset.name)

    suspend fun save(asset: MediaAsset, destination: Uri) = withContext(Dispatchers.IO) {
        val output = resolver.openOutputStream(destination, "wt") ?: throw IOException("Cannot save attachment")
        output.use { it.write(asset.bytes) }
    }
}

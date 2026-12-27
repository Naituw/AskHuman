package com.naituw.humaninloop.android.ui.request

import android.Manifest
import android.content.pm.PackageManager
import android.graphics.ImageDecoder
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.launchUi
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.engine.UploadState
import com.naituw.humaninloop.protocol.AttachmentAnnotationTarget
import com.naituw.humaninloop.protocol.MAX_REPLY_ATTACHMENTS
import com.naituw.humaninloop.store.DraftAttachment
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File
import java.nio.ByteBuffer
import kotlin.math.roundToInt

@Composable
internal fun ReplyAttachments(
    index: Int, browser: AttachmentBrowser, state: EngineState, enabled: Boolean,
) {
    val editor = browser.editor
    val context = LocalContext.current
    var menu by remember { mutableStateOf(false) }
    var capture by rememberSaveable { mutableStateOf<String?>(null) }
    fun provider(file: File) = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
    fun attach(uris: List<Uri>) {
        val available = MAX_REPLY_ATTACHMENTS - editor.attachments.size - editor.preparing
        if (uris.size > available) browser.notice(R.string.attachment_limit)
        uris.take(available.coerceAtLeast(0)).forEach { editor.attach(index, it) }
    }
    val files = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments(), ::attach)
    val photos = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(MAX_REPLY_ATTACHMENTS), ::attach)
    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { ok ->
        capture?.let { path ->
            val file = File(path)
            if (ok) editor.attach(index, provider(file)) { file.delete() } else file.delete()
        }
        capture = null
    }
    fun takePhoto() {
        browser.scope.launchUi(context) {
            val dir = File(context.cacheDir, "camera").apply { mkdirs() }
            val file = File.createTempFile("photo-", ".jpg", dir)
            capture = file.path
            camera.launch(provider(file))
        }
    }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
        if (allowed) takePhoto() else browser.notice(R.string.attachment_camera_permission)
    }
    Box {
        TextButton(onClick = { menu = true }, enabled = enabled && editor.hasRoom && editor.preparing == 0,
            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp)) {
            val count = editor.attachments.size
            Icon(Icons.Rounded.AttachFile, null, Modifier.size(18.dp))
            Spacer(Modifier.width(4.dp))
            Text(if (count > 0) stringResource(R.string.request_attach_count, count, MAX_REPLY_ATTACHMENTS)
                else stringResource(R.string.history_attachments), style = MaterialTheme.typography.labelMedium)
        }
        DropdownMenu(menu, { menu = false }) {
            DropdownMenuItem(text = { Text(stringResource(R.string.attachment_camera)) }, leadingIcon = { Icon(Icons.Rounded.PhotoCamera, null) }, onClick = {
                menu = false
                if (context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) takePhoto()
                else permission.launch(Manifest.permission.CAMERA)
            })
            DropdownMenuItem(text = { Text(stringResource(R.string.attachment_photos_videos)) }, leadingIcon = { Icon(Icons.Rounded.PhotoLibrary, null) },
                onClick = {
                    menu = false
                    photos.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
                })
            DropdownMenuItem(text = { Text(stringResource(R.string.attachment_files)) }, leadingIcon = { Icon(Icons.Rounded.Folder, null) },
                onClick = { menu = false; files.launch(arrayOf("*/*")) })
        }
    }
    val attached = editor.draft.answer(index).attachments
    val (imageFiles, otherFiles) = attached.partition { it.isImage }
    val imageDocs = imageFiles.map { file ->
        Document(file.name, AttachmentAnnotationTarget.ReplyImage(index,
            imageId = file.localName, filename = file.name), reply = file)
    }
    @Composable
    fun UploadFailure(file: DraftAttachment, upload: UploadState?) {
        if (editor.preparing > 0 || (upload != null && upload.status != "error")) return
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            val reason = upload?.reason ?: stringResource(R.string.attachment_upload_required)
            Text(if (file.isImage) "${file.name} · $reason" else reason, Modifier.weight(1f),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            TextButton({ editor.retry(index, file) }, enabled = enabled && state.macs[editor.key.macId]?.online == true) {
                Text(stringResource(R.string.action_retry))
            }
        }
    }
    if (imageDocs.isNotEmpty()) {
        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            imageDocs.forEach { doc ->
                val file = requireNotNull(doc.reply)
                key(file.localName) {
                    val thumb by produceState<ImageBitmap?>(null, file.localName) {
                        // Decode a downsampled thumbnail instead of retaining full attachment bytes in Compose state.
                        value = try {
                            val raw = editor.localBytes(file)
                            withContext(Dispatchers.IO) {
                                ImageDecoder.decodeBitmap(ImageDecoder.createSource(ByteBuffer.wrap(raw))) { decoder, info, _ ->
                                    val edge = maxOf(info.size.width, info.size.height)
                                    if (edge > 256) {
                                        val scale = 256f / edge
                                        decoder.setTargetSize(
                                            maxOf(1, (info.size.width * scale).roundToInt()),
                                            maxOf(1, (info.size.height * scale).roundToInt()),
                                        )
                                    }
                                }.asImageBitmap()
                            }
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } catch (_: Exception) {
                            null
                        }
                    }
                    val count = doc.target?.let { editor.group(it)?.count } ?: 0
                    Surface(onClick = { browser.open(doc, imageDocs) },
                        modifier = Modifier.size(88.dp).semantics { contentDescription = file.name },
                        shape = RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.surfaceContainerHigh) {
                        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                            if (thumb != null) {
                                Image(thumb!!, file.name, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
                            } else {
                                Icon(Icons.Rounded.Image, null, Modifier.size(28.dp),
                                    MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f))
                            }
                            AnnotationBadge(count, Modifier.align(Alignment.TopStart))
                            IconButton({ editor.remove(index, file) }, enabled = enabled,
                                modifier = Modifier.align(Alignment.TopEnd).size(36.dp)) {
                                Icon(Icons.Rounded.Close, stringResource(R.string.attachment_remove_upload, file.name),
                                    Modifier.background(Color.Black.copy(alpha = 0.68f), CircleShape).padding(4.dp).size(16.dp),
                                    tint = Color.White)
                            }
                            UploadProgress(state.uploads[file.id], Modifier.align(Alignment.BottomCenter).height(3.dp))
                        }
                    }
                }
            }
        }
        imageFiles.forEach { UploadFailure(it, state.uploads[it.id]) }
    }
    otherFiles.forEach { file ->
        val doc = Document(file.name, reply = file)
        val upload = state.uploads[file.id]
        val failed = upload == null || upload.status == "error"
        val status = when {
            upload?.complete == true -> stringResource(R.string.attachment_uploaded)
            failed && editor.preparing > 0 -> upload?.reason ?: stringResource(R.string.attachment_preparing)
            else -> null
        }
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                RequestAttachmentTile(doc, file.size.toLong(), status, Modifier.weight(1f)) {
                    browser.open(doc)
                }
                IconButton({ editor.remove(index, file) }, enabled = enabled) {
                    Icon(Icons.Rounded.Close, stringResource(R.string.attachment_remove_upload, file.name))
                }
            }
            UploadFailure(file, upload)
            UploadProgress(upload)
        }
    }
}

@Composable
private fun UploadProgress(upload: UploadState?, modifier: Modifier = Modifier) {
    if (upload != null && upload.status != "error" && !upload.complete) {
        LinearProgressIndicator(progress = { upload.nextIndex.toFloat() / upload.begin.chunks.toFloat() },
            modifier = modifier.fillMaxWidth())
    }
}

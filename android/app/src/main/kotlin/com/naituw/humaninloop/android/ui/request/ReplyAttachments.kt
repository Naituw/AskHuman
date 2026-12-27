package com.naituw.humaninloop.android.ui.request

import android.Manifest
import android.content.pm.PackageManager
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import com.naituw.humaninloop.android.ui.common.launchUi
import com.naituw.humaninloop.engine.EngineState
import com.naituw.humaninloop.protocol.AttachmentAnnotationTarget
import com.naituw.humaninloop.protocol.MAX_REPLY_ATTACHMENTS
import java.io.File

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
        if (uris.size > available) browser.notice("Up to five attachments per reply. Extra files were skipped.")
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
        if (allowed) takePhoto() else browser.notice("Camera access is required to take a photo.")
    }
    Box {
        TextButton(onClick = { menu = true }, enabled = enabled && editor.hasRoom && editor.preparing == 0) {
            Icon(Icons.Rounded.AttachFile, null, Modifier.size(17.dp))
            Text("Attach · ${editor.attachments.size}/$MAX_REPLY_ATTACHMENTS")
        }
        DropdownMenu(menu, { menu = false }) {
            DropdownMenuItem(text = { Text("Camera") }, leadingIcon = { Icon(Icons.Rounded.PhotoCamera, null) }, onClick = {
                menu = false
                if (context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) takePhoto()
                else permission.launch(Manifest.permission.CAMERA)
            })
            DropdownMenuItem(text = { Text("Photos and videos") }, leadingIcon = { Icon(Icons.Rounded.PhotoLibrary, null) },
                onClick = {
                    menu = false
                    photos.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
                })
            DropdownMenuItem(text = { Text("Files · up to 10 MiB each") }, leadingIcon = { Icon(Icons.Rounded.Folder, null) },
                onClick = { menu = false; files.launch(arrayOf("*/*")) })
        }
    }
    val attached = editor.draft.answer(index).attachments
    val docs = attached.map { file ->
        Document(file.name, if (file.isImage) AttachmentAnnotationTarget.ReplyImage(index,
            imageId = file.localName, filename = file.name) else null, reply = file)
    }
    attached.forEachIndexed { i, file ->
        val upload = state.uploads[file.id]
        val failed = upload == null || upload.status == "error"
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Icon(if (file.isImage) Icons.Rounded.Image else Icons.Rounded.Description, null, Modifier.size(20.dp))
            Column(Modifier.weight(1f).clickable { browser.open(docs[i], docs) }.padding(8.dp)) {
                FindText(file.name)
                when {
                    upload?.complete == true -> Text("Uploaded", style = MaterialTheme.typography.labelSmall)
                    failed -> Text(upload?.reason ?: if (editor.preparing > 0) "Preparing" else "Upload required",
                        style = MaterialTheme.typography.labelSmall)
                    else -> LinearProgressIndicator(
                        progress = { upload.nextIndex.toFloat() / upload.begin.chunks.toFloat() },
                        modifier = Modifier.fillMaxWidth())
                }
            }
            if (failed && editor.preparing == 0) {
                TextButton({ editor.retry(index, file) }, enabled = enabled && state.macs[editor.key.macId]?.online == true) {
                    Text("Retry")
                }
            }
            IconButton({ editor.remove(index, file) }, enabled = enabled) {
                Icon(Icons.Rounded.Close, "Cancel upload and remove ${file.name}")
            }
        }
    }
}

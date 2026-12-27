package com.naituw.humaninloop.android.ui.request

import android.content.Context
import android.net.Uri
import androidx.compose.runtime.*
import com.naituw.humaninloop.android.AppController
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.platform.MediaHelper
import com.naituw.humaninloop.android.ui.common.launchUi
import com.naituw.humaninloop.android.ui.inbox.isNoteReplyRejection
import com.naituw.humaninloop.android.ui.inbox.submissionFor
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.protocol.*
import com.naituw.humaninloop.store.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

internal val AttachmentAnnotationGroup.count: Int get() = when (this) {
    is AttachmentAnnotationGroup.Image -> marks.size
    is AttachmentAnnotationGroup.Html -> entries.size
    is AttachmentAnnotationGroup.Text -> entries.size
}

internal val Draft.annotationCount get() = annotations.size + attachmentAnnotations.sumOf { it.count }

internal fun Draft.answer(index: Int) = answers.getOrNull(index) ?: DraftAnswer()

internal fun Draft.canFill(index: Int, last: Int) = answer(index).isEmpty && (index != last || todoIds.isEmpty())

internal fun Draft.wireAnswers(ask: AskView, preset: String?): List<AnswerItem> {
    val last = if (ask.isNote) 0 else ask.questions.lastIndex.coerceAtLeast(0)
    return (0..last).mapNotNull { q ->
        val answer = answer(q)
        val text = answer.text.trim().ifEmpty { preset?.takeIf { canFill(q, last) }?.trim().orEmpty() }
        if (answer.isEmpty && text.isEmpty()) return@mapNotNull null
        val (images, files) = answer.attachments.partition { it.isImage }
        AnswerItem(q, if (ask.isNote) emptyList() else answer.selected.sorted(), text.ifEmpty { null },
            images.map { it.id }, files.map { it.id })
    }
}

internal fun Draft.wireGroups() = attachmentAnnotations.map { group ->
    val target = group.target
    if (group is AttachmentAnnotationGroup.Image && target is AttachmentAnnotationTarget.ReplyImage) {
        val images = answer(target.questionIndex).attachments.filter { it.isImage }
        val index = images.indexOfFirst { it.localName == target.imageId }
        group.copy(target = target.copy(imageIndex = index, uploadId = images[index].id, imageId = null))
    } else group
}

internal class RequestEditor(
    val controller: AppController,
    val key: RequestKey,
    val context: Context,
    initial: Draft,
    hasPendingDraft: Boolean = false,
) {
    val backend = controller.backend
    private val store = controller.localStore
    private var dirty = false
    var draftLoaded by mutableStateOf(!hasPendingDraft)
        private set
    var draft by mutableStateOf(initial)
        private set
    var directive by mutableStateOf<AnswerDirective?>(null)
    var submitting by mutableStateOf(false)
        private set
    var preparing by mutableIntStateOf(0)
        private set
    val attachments get() = draft.answers.flatMap { it.attachments }
    val hasRoom get() = attachments.size + preparing < MAX_REPLY_ATTACHMENTS

    fun finishHydration(loaded: Draft?) {
        // Draft timestamps differ even when both drafts are empty.
        if (loaded != null && !dirty && !loaded.isEmpty) draft = loaded
        draftLoaded = true
    }

    fun save(value: Draft) {
        dirty = true
        if (value == draft) return
        val next = value.copy(updatedAtMs = System.currentTimeMillis())
        draft = next
        // The engine serializes these writes. Keep the last edit alive across navigation.
        controller.scope.launchUi(context) { backend.saveDraft(key.macId, key.requestId, next) }
    }

    fun answer(index: Int, value: DraftAnswer, clearTodos: Boolean = false) {
        val answers = List(maxOf(index + 1, draft.answers.size)) { if (it == index) value else draft.answer(it) }
        save(draft.copy(answers = answers, todoIds = if (clearTodos) emptyList() else draft.todoIds))
    }

    fun group(target: AttachmentAnnotationTarget) = draft.attachmentAnnotations.find { it.target == target }

    fun update(group: AttachmentAnnotationGroup) {
        val remaining = draft.attachmentAnnotations.filterNot { it.target == group.target }
        save(draft.copy(attachmentAnnotations = if (group.count > 0) remaining + group else remaining))
    }

    // A cached note with a saved reply must not offer an empty acknowledgement during hydration.
    fun ready(state: EngineState) = preparing == 0 && !submitting &&
        (!draft.isEmpty || state.request(key.macId, key.requestId)?.hasDraft != true) &&
        attachments.all { state.uploads[it.id]?.complete == true }

    fun submit(action: suspend RemoteBackend.() -> Unit) {
        if (submitting) return
        submitting = true
        controller.scope.launchUi(context) {
            try {
                check(backend.state.value.macs[key.macId]?.online == true) { context.getString(R.string.mac_offline_banner) }
                backend.action()
            } finally {
                submitting = false
            }
        }
    }

    fun send(ask: AskView, preset: String? = null, wake: Boolean = false) {
        val value = draft
        submit {
            submitAnswer(key.macId, key.requestId, value.wireAnswers(ask, preset),
                todoIds = value.todoIds, directive = directive,
                annotations = value.annotations.sortedBy { it.start }.map { AnnotationItem(it.quote, it.note) },
                attachmentAnnotations = value.wireGroups(), wake = wake)
        }
    }

    suspend fun localBytes(file: DraftAttachment) = withContext(Dispatchers.IO) {
        checkNotNull(store.draftAttachment(key.macId, key.requestId, file.localName)) { context.getString(R.string.attachment_unavailable) }
    }

    fun attach(index: Int, uri: Uri, cleanup: () -> Unit = {}) {
        if (!hasRoom) return
        preparing++
        controller.scope.launchUi(context) {
            try {
                val asset = MediaHelper(context).load(uri)
                val name = randomMsgId()
                val file = DraftAttachment("", asset.name, asset.mime, asset.bytes.size,
                    asset.mime.startsWith("image/"), name)
                withContext(Dispatchers.IO) {
                    store.saveDraftAttachment(key.macId, key.requestId, name, asset.bytes)
                }
                val old = draft.answer(index)
                answer(index, old.copy(attachments = old.attachments + file))
                if (backend.state.value.macs[key.macId]?.online == true) stage(index, file, asset.bytes)
            } finally {
                preparing--
                cleanup()
            }
        }
    }

    fun retry(index: Int, file: DraftAttachment) {
        preparing++
        controller.scope.launchUi(context) {
            try {
                if (file.id.isNotEmpty()) backend.cancelUpload(key.macId, file.id)
                stage(index, file, localBytes(file))
            } finally {
                preparing--
            }
        }
    }

    private suspend fun stage(index: Int, file: DraftAttachment, bytes: ByteArray) {
        val id = backend.stageUpload(key.macId, file.name, file.mime, bytes, UploadScope(requestId = key.requestId))
        val current = draft.answer(index)
        if (file !in current.attachments) {
            backend.cancelUpload(key.macId, id)
            return
        }
        answer(index, current.copy(attachments = current.attachments.map { if (it == file) file.copy(id = id) else it }))
    }

    fun clearDraft() {
        val files = attachments
        val rejected = backend.state.value.submissionFor(key)?.takeIf { it.isNoteReplyRejection }
        save(Draft())
        controller.scope.launchUi(context) {
            if (rejected != null) backend.discardSubmission(rejected.clientMsgId)
            files.filter { it.id.isNotEmpty() }.forEach { backend.cancelUpload(key.macId, it.id) }
        }
    }

    fun remove(index: Int, file: DraftAttachment) {
        val old = draft.answer(index)
        val answers = draft.answers.toMutableList()
        answers[index] = old.copy(attachments = old.attachments - file)
        save(draft.copy(answers = answers, attachmentAnnotations = draft.attachmentAnnotations.filterNot {
            (it.target as? AttachmentAnnotationTarget.ReplyImage)?.imageId == file.localName
        }))
        controller.scope.launchUi(context) {
            if (file.id.isNotEmpty()) backend.cancelUpload(key.macId, file.id)
            withContext(Dispatchers.IO) { store.removeDraftAttachment(key.macId, key.requestId, file.localName) }
        }
    }
}

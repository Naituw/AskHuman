package com.naituw.humaninloop.android.ui.request

import android.text.format.DateUtils
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.GroupedListCard
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.protocol.ConfirmChoiceView
import com.naituw.humaninloop.protocol.ConfirmView
import com.naituw.humaninloop.store.DraftAnswer
import kotlinx.coroutines.delay
import java.text.DateFormat
import java.util.Date

private val ConfirmChoiceView.isDanger get() = role == "deny" || role == "danger" || role == "destructive"

private fun ConfirmView.selectedChoice(answer: DraftAnswer) =
    choices.firstOrNull { it.wireIndex == answer.selected.firstOrNull() }

private fun ConfirmView.visibleInput(selected: Int?) = input?.takeIf { field ->
    val indices = field.visibleWhenIndices
    if (!indices.isNullOrEmpty()) selected in indices
    else field.visibleWhenIndex == null || field.visibleWhenIndex == selected
}

@Composable
internal fun RecommendedStar() {
    Icon(Icons.Rounded.Star, stringResource(R.string.request_recommended), Modifier.size(18.dp),
        tint = AskHumanColors.attentionForeground(isSystemInDarkTheme()))
}

@Composable
private fun ExpiryLabel(expiresAt: Long) {
    val remaining by produceState(expiresAt - System.currentTimeMillis(), expiresAt) {
        while (value > 0) {
            delay((value - 1) % 1000 + 1)
            value = expiresAt - System.currentTimeMillis()
        }
    }
    val expired = remaining <= 0
    Text(
        if (expired) stringResource(R.string.confirm_expired)
        else stringResource(R.string.confirm_expires_in, DateUtils.formatElapsedTime((remaining + 999) / 1000)),
        style = MaterialTheme.typography.labelLarge,
        color = if (expired) MaterialTheme.colorScheme.error else AskHumanColors.attentionForeground(isSystemInDarkTheme()),
    )
}

@Composable
internal fun ConfirmDismissDialog(confirm: ConfirmView, editor: RequestEditor, enabled: Boolean, close: () -> Unit) {
    val index = confirm.dismissIndex ?: return
    val dismiss = stringResource(R.string.action_dismiss)
    // The Mac can omit variants, so the wire index can differ from the displayed position.
    val label = confirm.choices.find { it.wireIndex == index }?.label?.ifBlank { dismiss } ?: dismiss
    AlertDialog(
        onDismissRequest = close,
        title = { Text(stringResource(R.string.confirm_dismiss_title)) },
        text = { Text(stringResource(R.string.confirm_dismiss_body, label)) },
        dismissButton = { TextButton(close) { Text(stringResource(R.string.request_keep)) } },
        confirmButton = {
            TextButton(onClick = {
                close()
                editor.submit { submitConfirm(editor.key.macId, editor.key.requestId, dismiss = true) }
            }, enabled = enabled) { Text(dismiss, color = MaterialTheme.colorScheme.error) }
        },
    )
}

@Composable
internal fun ConfirmationView(
    confirm: ConfirmView, browser: AttachmentBrowser, mac: MacRuntimeState, enabled: Boolean,
) {
    val editor = browser.editor
    val answer = editor.draft.answer(0)
    val selected = confirm.selectedChoice(answer)?.wireIndex
    val field = confirm.visibleInput(selected)
    RequestMessageSurface {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(if (browser.request.popupKind == "stop") Icons.Rounded.StopCircle else Icons.Rounded.Shield,
                null, tint = MaterialTheme.colorScheme.primary)
            FindText(confirm.title, style = MaterialTheme.typography.titleLarge)
        }
        confirm.context.forEach { item ->
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                FindText(item.label, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (item.kind == "code") {
                    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(14.dp),
                        color = MaterialTheme.colorScheme.surfaceContainerHigh) {
                        FindText(item.value, Modifier.padding(14.dp),
                            style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace))
                    }
                } else {
                    val timestamp = if (item.kind == "timestamp") item.value.toLongOrNull() else null
                    FindText(timestamp?.let { DateFormat.getDateTimeInstance().format(Date(it)) } ?: item.value)
                }
            }
        }
        val summary = confirm.detail.distinctSummary
        val body = confirm.detail.trimmedBody
        if (summary != null || body.isNotEmpty()) {
            if (confirm.context.isNotEmpty()) SoftDivider()
            if (summary != null) {
                Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        stringResource(R.string.confirm_reason_label),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    SelectionContainer {
                        InlineMarkdownText(
                            source = summary,
                            browser = browser,
                            mac = mac,
                            inlineAssets = browser.request.inlineAssets,
                            refs = browser.request.refs,
                            readOnly = true,
                            style = MaterialTheme.typography.bodyLarge,
                        )
                    }
                }
            }
            if (body.isNotEmpty()) {
                RequestMarkdown(body, browser, mac, inlineAssets = browser.request.inlineAssets,
                    refs = browser.request.refs, readOnly = true)
            }
        }
        if (confirm.expiresAt > 0) ExpiryLabel(confirm.expiresAt)
    }
    GroupedListCard(Modifier.padding(start = 12.dp, end = 12.dp, top = 12.dp)) {
        Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            confirm.choices.forEachIndexed { index, choice ->
                val checked = choice.wireIndex == selected
                ChoiceRow(checked, enabled, single = true, danger = choice.isDanger, allowDeselect = false,
                    onChoose = { editor.answer(0, answer.copy(selected = listOf(choice.wireIndex))) }) {
                    RadioButton(checked, null, enabled = enabled, colors = RadioButtonDefaults.colors(
                        selectedColor = if (choice.isDanger) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary))
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        FindText("${index + 1}. ${choice.label}", style = MaterialTheme.typography.titleMedium)
                        if (choice.description.isNotBlank()) FindText(choice.description,
                            color = LocalContentColor.current.copy(alpha = 0.8f))
                    }
                    if (choice.recommended) RecommendedStar()
                }
            }
            if (field != null) ReplyInput(answer.text, field.placeholder, enabled,
                onValue = {
                    if (it.codePointCount(0, it.length) <= field.maxChars) editor.answer(0, answer.copy(text = it))
                }, label = field.label + if (field.required) " *" else "")
        }
    }
}

@Composable
internal fun ConfirmActionBar(
    confirm: ConfirmView, browser: AttachmentBrowser, mac: MacRuntimeState, enabled: Boolean, onDismiss: () -> Unit,
) {
    val editor = browser.editor
    val answer = editor.draft.answer(0)
    val selectedChoice = confirm.selectedChoice(answer)
    val selected = selectedChoice?.wireIndex
    val field = confirm.visibleInput(selected)
    val input = if (field == null) null else answer.text.trim().ifEmpty { null }
    val key = editor.key
    val haptics = LocalHapticFeedback.current
    Surface(color = MaterialTheme.colorScheme.surfaceContainerLow, contentColor = MaterialTheme.colorScheme.onSurface) {
        Column(Modifier.windowInsetsPadding(WindowInsets.navigationBars.exclude(WindowInsets.ime))) {
            SoftDivider()
            Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                if (confirm.dismissIndex != null) {
                    TextButton(onClick = onDismiss,
                        shape = CircleShape, enabled = enabled && mac.online) { Text(stringResource(R.string.action_dismiss)) }
                }
                Button(onClick = {
                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    editor.submit { submitConfirm(key.macId, key.requestId, selected, input = input) }
                }, modifier = Modifier.weight(1f).heightIn(min = 44.dp), shape = CircleShape,
                    colors = if (selectedChoice?.isDanger == true) ButtonDefaults.filledTonalButtonColors(
                        containerColor = MaterialTheme.colorScheme.errorContainer,
                        contentColor = MaterialTheme.colorScheme.onErrorContainer,
                    ) else ButtonDefaults.buttonColors(),
                    enabled = enabled && mac.online && selected != null && (field?.required != true || input != null)) {
                    Text(confirm.submitLabel.ifBlank { stringResource(R.string.action_confirm) }, fontWeight = FontWeight.Bold)
                }
            }
        }
    }
}

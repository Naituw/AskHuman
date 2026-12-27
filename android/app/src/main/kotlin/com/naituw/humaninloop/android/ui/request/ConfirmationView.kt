package com.naituw.humaninloop.android.ui.request

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.protocol.ConfirmView

@Composable
internal fun RecommendedStar() {
    Icon(Icons.Rounded.Star, "Recommended", Modifier.size(18.dp), tint = AskHumanColors.AttentionOrange)
}

@Composable
internal fun ConfirmationView(
    confirm: ConfirmView, browser: AttachmentBrowser, mac: MacRuntimeState, enabled: Boolean,
) {
    val editor = browser.editor
    val answer = editor.draft.answer(0)
    val selected = answer.selected.firstOrNull()?.takeIf { index -> confirm.choices.any { it.wireIndex == index } }
    val field = confirm.input?.takeIf { input ->
        val indices = input.visibleWhenIndices
        if (!indices.isNullOrEmpty()) selected in indices
        else input.visibleWhenIndex == null || input.visibleWhenIndex == selected
    }
    val input = if (field == null) null else answer.text.trim().ifEmpty { null }
    val key = editor.key
    OutlinedCard(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(if (browser.request.popupKind == "stop") Icons.Rounded.StopCircle else Icons.Rounded.Shield,
                    null, tint = MaterialTheme.colorScheme.primary)
                FindText(confirm.title, style = MaterialTheme.typography.titleLarge)
            }
            confirm.context.forEach { item ->
                FindText(item.label, style = MaterialTheme.typography.labelMedium)
                FindText(item.value, style = MaterialTheme.typography.bodyMedium.copy(
                    fontFamily = if (item.kind == "code") FontFamily.Monospace else FontFamily.Default))
            }
            if (confirm.detail.summary.isNotBlank()) FindText(confirm.detail.summary)
            if (confirm.detail.bodyMd.isNotBlank()) RequestMarkdown(confirm.detail.bodyMd, browser, mac, readOnly = true)
            HorizontalDivider()
            confirm.choices.forEachIndexed { index, choice ->
                val checked = choice.wireIndex == selected
                Row(Modifier.fillMaxWidth().selectable(checked, enabled, Role.RadioButton) {
                    editor.answer(0, answer.copy(selected = listOf(choice.wireIndex)))
                }.padding(vertical = 9.dp), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    RadioButton(checked, null, enabled = enabled)
                    Column(Modifier.weight(1f)) {
                        FindText("${index + 1}. ${choice.label}", style = MaterialTheme.typography.titleMedium)
                        if (choice.description.isNotBlank()) FindText(choice.description,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    if (choice.recommended) RecommendedStar()
                }
            }
            if (field != null) ReplyInput(answer.text, field.label + if (field.required) " *" else "", enabled,
                onValue = {
                    if (it.codePointCount(0, it.length) <= field.maxChars) editor.answer(0, answer.copy(text = it))
                }, placeholder = field.placeholder)
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                if (confirm.dismissIndex != null) {
                    TextButton(onClick = { editor.submit { submitConfirm(key.macId, key.requestId, dismiss = true) } },
                        enabled = enabled && mac.online) { Text("Dismiss") }
                }
                Button(onClick = { editor.submit { submitConfirm(key.macId, key.requestId, selected, input = input) } },
                    enabled = enabled && mac.online && selected != null && (field?.required != true || input != null)) {
                    Text(confirm.submitLabel.ifBlank { "Confirm" })
                }
            }
        }
    }
}

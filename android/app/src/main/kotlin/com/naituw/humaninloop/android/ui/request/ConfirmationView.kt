package com.naituw.humaninloop.android.ui.request

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.android.ui.theme.AskHumanColors
import com.naituw.humaninloop.engine.MacRuntimeState
import com.naituw.humaninloop.protocol.ConfirmChoiceView
import com.naituw.humaninloop.protocol.ConfirmView

private val ConfirmChoiceView.isDanger get() = role == "deny" || role == "danger" || role == "destructive"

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
    val selectedChoice = confirm.choices.firstOrNull { it.wireIndex == answer.selected.firstOrNull() }
    val selected = selectedChoice?.wireIndex
    val field = confirm.input?.takeIf { input ->
        val indices = input.visibleWhenIndices
        if (!indices.isNullOrEmpty()) selected in indices
        else input.visibleWhenIndex == null || input.visibleWhenIndex == selected
    }
    val input = if (field == null) null else answer.text.trim().ifEmpty { null }
    val key = editor.key
    TonalCard {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(if (browser.request.popupKind == "stop") Icons.Rounded.StopCircle else Icons.Rounded.Shield,
                    null, tint = MaterialTheme.colorScheme.primary)
                FindText(confirm.title, style = MaterialTheme.typography.titleLarge)
            }
            confirm.context.forEach { item ->
                FindText(item.label, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (item.kind == "code") {
                    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(14.dp),
                        color = MaterialTheme.colorScheme.surfaceContainerHigh) {
                        FindText(item.value, Modifier.padding(14.dp),
                            style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace))
                    }
                } else FindText(item.value)
            }
            if (confirm.detail.summary.isNotBlank()) FindText(confirm.detail.summary)
            if (confirm.detail.bodyMd.isNotBlank()) RequestMarkdown(confirm.detail.bodyMd, browser, mac, readOnly = true)
            SoftDivider()
            confirm.choices.forEachIndexed { index, choice ->
                val checked = choice.wireIndex == selected
                ChoiceRow(checked, Modifier.selectable(checked, enabled, Role.RadioButton) {
                    editor.answer(0, answer.copy(selected = listOf(choice.wireIndex)))
                }, danger = choice.isDanger) {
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
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                if (confirm.dismissIndex != null) {
                    FilledTonalButton(onClick = { editor.submit { submitConfirm(key.macId, key.requestId, dismiss = true) } },
                        shape = CircleShape, enabled = enabled && mac.online) { Text("Dismiss") }
                }
                Button(onClick = { editor.submit { submitConfirm(key.macId, key.requestId, selected, input = input) } },
                    shape = CircleShape,
                    colors = if (selectedChoice?.isDanger == true) ButtonDefaults.filledTonalButtonColors(
                        containerColor = MaterialTheme.colorScheme.errorContainer,
                        contentColor = MaterialTheme.colorScheme.onErrorContainer,
                    ) else ButtonDefaults.buttonColors(),
                    enabled = enabled && mac.online && selected != null && (field?.required != true || input != null)) {
                    Text(confirm.submitLabel.ifBlank { "Confirm" }, fontWeight = FontWeight.Bold)
                }
            }
        }
    }
}

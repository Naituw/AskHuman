@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)

package com.naituw.humaninloop.android.ui.request

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.protocol.*
import kotlinx.coroutines.launch

internal class QuestionProgress(count: Int) {
    val anchors = List(count) { BringIntoViewRequester() }
    var reached by mutableIntStateOf(-1)
        private set
    fun seen(index: Int) { reached = maxOf(reached, index) }
}

@Composable
internal fun ChoiceRow(
    checked: Boolean, modifier: Modifier, danger: Boolean = false, content: @Composable RowScope.() -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = when {
            !checked -> colors.surfaceContainerLow
            danger -> colors.errorContainer
            else -> colors.primaryContainer.copy(alpha = 0.45f)
        },
        contentColor = when {
            !checked -> colors.onSurface
            danger -> colors.onErrorContainer
            else -> colors.onPrimaryContainer
        },
    ) {
        Row(
            modifier.fillMaxWidth().heightIn(min = 52.dp).padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            content = content,
        )
    }
}

@Composable
internal fun QuestionForm(
    ask: AskView, browser: AttachmentBrowser, state: EngineState, mac: MacRuntimeState, enabled: Boolean,
    progress: QuestionProgress, settled: Boolean,
) {
    val editor = browser.editor
    val draft = editor.draft
    val headingHeight = with(LocalDensity.current) { 36.dp.toPx() }
    val questions = ask.questions.ifEmpty { listOf(QuestionView("Your answer", emptyList())) }
    questions.forEachIndexed { index, question ->
        val answer = draft.answer(index)
        val queue = (ask.whatsNext || ask.todoQueue) && index == 0
        val last = question.options.lastIndex
        val end = last.takeIf { queue && question.options.lastOrNull()?.todo == false }
        TonalCard {
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (!ask.isDirectAsk) {
                    Row(Modifier.fillMaxWidth().bringIntoViewRequester(progress.anchors[index]).onGloballyPositioned {
                        // The initial WebView placeholder can expose the last question before the message is laid out.
                        if (settled && it.boundsInWindow().height >= minOf(headingHeight, 0.8f * it.size.height)) {
                            progress.seen(index)
                        }
                    }, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        if (questions.size > 1) {
                            Text("${index + 1} / ${questions.size}", style = MaterialTheme.typography.labelLarge,
                                color = MaterialTheme.colorScheme.primary)
                        }
                        FindText(question.text.ifBlank { "Your answer" }, Modifier.weight(1f),
                            style = MaterialTheme.typography.titleMedium)
                    }
                } else {
                    Box(Modifier.fillMaxWidth().bringIntoViewRequester(progress.anchors[index]).onGloballyPositioned {
                        if (settled) progress.seen(index)
                    })
                }
                if (question.options.isNotEmpty()) Text(
                    (if (ask.single) "Choose one" else "Select all that apply") + if (ask.selectOnly) " · Required" else "",
                    style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                question.options.forEachIndexed { optionIndex, option ->
                    val checked = optionIndex in answer.selected
                    ChoiceRow(checked, Modifier.toggleable(checked, enabled,
                        if (ask.single) Role.RadioButton else Role.Checkbox) {
                        val picks = when {
                            checked -> answer.selected - optionIndex
                            ask.single || optionIndex == end -> listOf(optionIndex)
                            else -> answer.selected.filterNot { it == end } + optionIndex
                        }
                        val clearTodos = queue && !checked && (ask.single || end == optionIndex)
                        editor.answer(index, answer.copy(selected = picks), clearTodos)
                        progress.seen(index)
                    }) {
                        if (ask.single) RadioButton(checked, null, enabled = enabled)
                        else Checkbox(checked, null, enabled = enabled)
                        FindText(option.displayText(queue), Modifier.weight(1f))
                        if (option.recommended) RecommendedStar()
                    }
                }
                if (!ask.selectOnly) {
                    ReplyInput(answer.text, if (question.options.isEmpty()) "Your answer" else "Additional details",
                        enabled, onValue = { value ->
                            if (value.codePointCount(0, value.length) <= MAX_ANSWER_TEXT_CHARS) {
                                editor.answer(index, answer.copy(text = value))
                                progress.seen(index)
                            }
                        })
                    ReplyAttachments(index, browser, state, enabled)
                }
            }
        }
    }
    RequestTodos(editor, browser.request, state, mac, enabled)
}

@Composable
internal fun AnswerBar(
    ask: AskView, browser: AttachmentBrowser, state: EngineState, mac: MacRuntimeState, enabled: Boolean,
    progress: QuestionProgress, settled: Boolean, onAnnotations: () -> Unit,
) {
    val editor = browser.editor
    val scope = rememberCoroutineScope()
    val draft = editor.draft
    val last = progress.anchors.lastIndex
    val missing = if (ask.selectOnly) ask.questions.indices.firstOrNull { draft.answer(it).selected.isEmpty() } else null
    val reached = last == 0 || progress.reached >= last || !draft.canFill(last, last)
    val ready = enabled && mac.online && editor.ready(state)
    val presets = ask.quickReplies.takeUnless { ask.selectOnly || ask.whatsNext }.orEmpty()
    val canFill = (0..last).any { draft.canFill(it, last) }
    val directives = mac.caps.away && !ask.selectOnly
    var menu by remember { mutableStateOf(false) }
    Surface(color = MaterialTheme.colorScheme.surfaceContainerLow, contentColor = MaterialTheme.colorScheme.onSurface) {
        Column(Modifier.fillMaxWidth()) {
            SoftDivider()
            editor.directive?.let { directive ->
                InputChip(
                    selected = true, onClick = { editor.directive = null }, shape = CircleShape, border = null,
                    modifier = Modifier.padding(horizontal = 12.dp),
                    label = {
                        Text(when {
                            directive.kind == "mute" -> "Stop using AskHuman · this session"
                            directive.scope == "session" -> "Away mode · this session"
                            else -> "Away mode · ${mac.displayName}"
                        })
                    },
                    trailingIcon = { Icon(Icons.Rounded.Close, "Remove directive", Modifier.size(16.dp)) },
                )
            }
            if (reached && missing != null) TextButton(onClick = {
                scope.launch { progress.anchors[missing].bringIntoView() }
            }) { Text("Choose an option for question ${missing + 1}") }
            Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End)) {
                if (browser.canAnnotate) {
                    FilledTonalButton(onClick = onAnnotations, enabled = enabled, modifier = Modifier.weight(1f, fill = false),
                        shape = CircleShape, contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp)) {
                        Text("Annotations (${draft.annotationCount})", textAlign = TextAlign.Center)
                    }
                }
                if (!browser.canAnnotate) Spacer(Modifier.weight(1f))
                if (presets.isNotEmpty() || directives) {
                    Box {
                        FilledTonalIconButton(onClick = { menu = true }, enabled = enabled) {
                            Icon(Icons.Rounded.Bolt, "Quick replies")
                        }
                        DropdownMenu(menu, { menu = false }) {
                            if (directives) {
                                DropdownMenuItem(text = { Text("Away mode · this Mac") }, onClick = {
                                    editor.directive = AnswerDirective("away", "global")
                                    menu = false
                                })
                                if (browser.request.agentKey != null) {
                                    DropdownMenuItem(text = { Text("Away mode · this session") }, onClick = {
                                        editor.directive = AnswerDirective("away", "session")
                                        menu = false
                                    })
                                    DropdownMenuItem(text = { Text("Stop using AskHuman") }, onClick = {
                                        editor.directive = AnswerDirective("mute", "session")
                                        menu = false
                                    })
                                }
                            }
                            if (presets.isNotEmpty()) {
                                if (directives) SoftDivider()
                                Text("Send for unanswered questions", Modifier.padding(12.dp),
                                    style = MaterialTheme.typography.labelSmall)
                                presets.forEach { reply ->
                                    DropdownMenuItem(text = { Text(reply) }, enabled = reached && ready && canFill,
                                        onClick = { menu = false; editor.send(ask, preset = reply) })
                                }
                            }
                        }
                    }
                }
                if (!reached) {
                    Button(onClick = {
                        val next = (progress.reached + 1).coerceAtMost(last)
                        scope.launch {
                            progress.anchors[next].bringIntoView()
                            progress.seen(next)
                        }
                    }, enabled = settled, shape = CircleShape,
                        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp)) {
                        Text("Next question", fontWeight = FontWeight.Bold)
                    }
                } else {
                    Button(onClick = { editor.send(ask) }, enabled = ready && missing == null, shape = CircleShape,
                        contentPadding = PaddingValues(horizontal = 24.dp, vertical = 12.dp)) {
                        Text("Send", fontWeight = FontWeight.Bold)
                    }
                }
            }
        }
    }
}

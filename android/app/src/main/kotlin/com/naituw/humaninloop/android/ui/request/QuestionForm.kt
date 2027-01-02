@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)

package com.naituw.humaninloop.android.ui.request

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.AskHumanMotion
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalCard
import com.naituw.humaninloop.engine.*
import com.naituw.humaninloop.protocol.*
import kotlinx.coroutines.launch

internal class QuestionProgress(count: Int) {
    val anchors = List(count) { BringIntoViewRequester() }
    val lastEnd = BringIntoViewRequester()
    var reviewedLast by mutableStateOf(false)
    var reached by mutableIntStateOf(-1)
        private set
    fun seen(index: Int) { reached = maxOf(reached, index) }
}

@Composable
internal fun ChoiceRow(
    checked: Boolean, enabled: Boolean, single: Boolean, danger: Boolean = false, allowDeselect: Boolean = true,
    onChoose: () -> Unit, content: @Composable RowScope.() -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val interactions = remember { MutableInteractionSource() }
    val pressed by interactions.collectIsPressedAsState()
    val reduceMotion = AskHumanMotion.reduceMotion()
    val scale by animateFloatAsState(if (pressed && !reduceMotion) 0.985f else 1f,
        animationSpec = tween(80), label = "choicePress")
    val haptics = LocalHapticFeedback.current
    fun choose() {
        if (checked && !allowDeselect) return
        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
        onChoose()
    }
    val modifier = if (single) {
        Modifier.selectable(checked, interactions, LocalIndication.current, enabled, Role.RadioButton, ::choose)
    } else {
        Modifier.toggleable(checked, interactions, LocalIndication.current, enabled, Role.Checkbox) { choose() }
    }
    Surface(
        modifier = Modifier.graphicsLayer {
            scaleX = scale
            scaleY = scale
        },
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
    progress: QuestionProgress, preserveTodoSource: Boolean = false,
) {
    val editor = browser.editor
    val draft = editor.draft
    val headingHeight = with(LocalDensity.current) { 36.dp.toPx() }
    val questions = ask.questions.ifEmpty { listOf(QuestionView(stringResource(R.string.request_your_answer), emptyList())) }
    questions.forEachIndexed { index, question ->
        val answer = draft.answer(index)
        val queue = (ask.whatsNext || ask.todoQueue) && index == 0
        val last = question.options.lastIndex
        val end = last.takeIf { queue && question.options.lastOrNull()?.todo == false }
        TonalCard {
            Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (!ask.isDirectAsk) {
                    Row(Modifier.fillMaxWidth().bringIntoViewRequester(progress.anchors[index]).onGloballyPositioned {
                        if (it.boundsInWindow().height >= minOf(headingHeight, 0.8f * it.size.height)) {
                            progress.seen(index)
                        }
                    }, verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        if (questions.size > 1) {
                            Text(
                                "${index + 1} / ${questions.size}",
                                Modifier.padding(top = 2.dp),
                                style = MaterialTheme.typography.labelLarge,
                                color = MaterialTheme.colorScheme.primary,
                            )
                        }
                        if (ask.isMarkdown && question.text.isNotBlank()) {
                            InlineMarkdownText(
                                source = question.text,
                                browser = browser,
                                mac = mac,
                                inlineAssets = browser.request.inlineAssets,
                                refs = browser.request.refs,
                                modifier = Modifier.weight(1f),
                                style = MaterialTheme.typography.titleMedium,
                            )
                        } else {
                            FindText(question.text.ifBlank { stringResource(R.string.request_your_answer) }, Modifier.weight(1f),
                                style = MaterialTheme.typography.titleMedium)
                        }
                    }
                } else {
                    Box(Modifier.fillMaxWidth().bringIntoViewRequester(progress.anchors[index]).onGloballyPositioned {
                        progress.seen(index)
                    })
                }
                if (question.options.isNotEmpty()) Text(
                    stringResource(if (ask.single) R.string.request_choose_one else R.string.request_select_all) +
                        if (ask.selectOnly) stringResource(R.string.request_required_suffix) else "",
                    style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                question.options.forEachIndexed { optionIndex, option ->
                    val checked = optionIndex in answer.selected
                    ChoiceRow(checked, enabled, single = ask.single, onChoose = {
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
                    ReplyInput(answer.text, stringResource(if (question.options.isEmpty()) R.string.request_your_answer
                        else R.string.request_additional_details),
                        enabled, onValue = { value ->
                            if (value.codePointCount(0, value.length) <= MAX_ANSWER_TEXT_CHARS) {
                                editor.answer(index, answer.copy(text = value))
                                progress.seen(index)
                            }
                        })
                    ReplyAttachments(index, browser, state, enabled)
                }
                if (questions.size > 1 && index == questions.lastIndex) {
                    // A long final card needs a second destination after its heading.
                    Spacer(Modifier.fillMaxWidth().height(8.dp).bringIntoViewRequester(progress.lastEnd)
                        .onGloballyPositioned {
                            if (it.boundsInWindow().height >= it.size.height) {
                                progress.reviewedLast = true
                            }
                        })
                }
            }
        }
    }
    RequestTodos(editor, browser.request, state, mac, enabled, preserveTodoSource = preserveTodoSource)
}

@Composable
internal fun RowScope.AnnotationButton(browser: AttachmentBrowser, onAnnotations: () -> Unit) {
    val draft = browser.editor.draft
    AnimatedVisibility(visible = browser.canAnnotate && draft.annotationCount > 0) {
        if (draft.annotationCount > 0) {
            val label = stringResource(R.string.request_annotations_count, draft.annotationCount)
            FilledTonalButton(onClick = onAnnotations, contentPadding = PaddingValues(horizontal = 12.dp)) {
                Icon(Icons.Rounded.EditNote, null, Modifier.size(20.dp))
                Spacer(Modifier.width(4.dp))
                Text(draft.annotationCount.toString(), Modifier.clearAndSetSemantics { contentDescription = label })
            }
        }
    }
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
    val reached = last == 0 || progress.reviewedLast || !draft.answer(last).isEmpty
    val ready = enabled && mac.online && editor.ready(state)
    val presets = ask.quickReplies.takeUnless { ask.selectOnly || ask.whatsNext }.orEmpty()
    val canFill = (0..last).any { draft.canFill(it, last) }
    val directives = mac.caps.away && !ask.selectOnly
    var menu by remember { mutableStateOf(false) }
    Surface(color = MaterialTheme.colorScheme.surfaceContainerLow, contentColor = MaterialTheme.colorScheme.onSurface) {
        Column(Modifier.fillMaxWidth().windowInsetsPadding(WindowInsets.navigationBars.exclude(WindowInsets.ime))) {
            SoftDivider()
            editor.directive?.let { directive ->
                InputChip(
                    selected = true, onClick = { editor.directive = null }, shape = CircleShape, border = null,
                    modifier = Modifier.padding(horizontal = 12.dp),
                    label = {
                        Text(when {
                            directive.kind == "mute" -> stringResource(R.string.request_directive_mute_chip)
                            directive.scope == "session" -> stringResource(R.string.request_directive_away_session)
                            else -> stringResource(R.string.request_directive_away_mac_chip, mac.displayName)
                        })
                    },
                    trailingIcon = { Icon(Icons.Rounded.Close, stringResource(R.string.request_remove_directive), Modifier.size(16.dp)) },
                )
            }
            if (reached && missing != null) TextButton(
                onClick = { scope.launch { progress.anchors[missing].bringIntoView() } },
                modifier = Modifier.padding(horizontal = 12.dp),
                enabled = settled,
            ) { Text(stringResource(R.string.request_choose_option_prompt, missing + 1)) }
            Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End)) {
                if (ask.questions.size > 1) {
                    val answered = ask.questions.indices.count { !draft.canFill(it, last) }
                    Text(stringResource(R.string.request_answered_progress, answered, ask.questions.size), Modifier.weight(1f),
                        style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                } else Spacer(Modifier.weight(1f))
                AnnotationButton(browser, onAnnotations)
                if (presets.isNotEmpty() || directives) {
                    Box {
                        FilledTonalIconButton(onClick = { menu = true }, enabled = enabled) {
                            Icon(Icons.Rounded.Bolt, stringResource(R.string.request_quick_replies))
                        }
                        DropdownMenu(menu, { menu = false }) {
                            if (directives) {
                                DropdownMenuItem(text = { Text(stringResource(R.string.request_directive_away_mac)) }, onClick = {
                                    editor.directive = AnswerDirective("away", "global")
                                    menu = false
                                })
                                if (browser.request.agentKey != null) {
                                    DropdownMenuItem(text = { Text(stringResource(R.string.request_directive_away_session)) }, onClick = {
                                        editor.directive = AnswerDirective("away", "session")
                                        menu = false
                                    })
                                    DropdownMenuItem(text = { Text(stringResource(R.string.request_directive_mute_session)) }, onClick = {
                                        editor.directive = AnswerDirective("mute", "session")
                                        menu = false
                                    })
                                }
                            }
                            if (presets.isNotEmpty()) {
                                if (directives) SoftDivider()
                                Text(stringResource(R.string.request_send_unanswered), Modifier.padding(12.dp),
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
                        val next = progress.anchors.getOrNull(progress.reached + 1) ?: progress.lastEnd
                        scope.launch { next.bringIntoView() }
                    }, enabled = settled, shape = CircleShape,
                        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp)) {
                        Text(stringResource(R.string.action_next_question), fontWeight = FontWeight.Bold)
                    }
                } else {
                    Button(onClick = { editor.send(ask) }, enabled = ready && missing == null, shape = CircleShape,
                        contentPadding = PaddingValues(horizontal = 24.dp, vertical = 12.dp)) {
                        Text(stringResource(R.string.action_send), fontWeight = FontWeight.Bold)
                    }
                }
            }
        }
    }
}

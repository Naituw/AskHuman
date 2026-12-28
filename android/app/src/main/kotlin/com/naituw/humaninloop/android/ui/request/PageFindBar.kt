@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)

package com.naituw.humaninloop.android.ui.request

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.*
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.SoftDivider
import com.naituw.humaninloop.android.ui.common.TonalTextField
import com.naituw.humaninloop.android.webview.PageFindController
import com.naituw.humaninloop.android.webview.int
import com.naituw.humaninloop.markdown.FindMatcher
import kotlinx.coroutines.launch
import kotlinx.serialization.json.*

internal class FindSection {
    var count by mutableIntStateOf(0)
    val bring = BringIntoViewRequester()
}

internal class PageSearch {
    var visible by mutableStateOf(false)
    var query by mutableStateOf("")
        private set
    var matchCase by mutableStateOf(false)
        private set
    private var index by mutableIntStateOf(0)
    val parts = mutableStateListOf<FindSection>()
    val total get() = parts.sumOf { it.count }
    val current get() = index.coerceAtMost((total - 1).coerceAtLeast(0))

    fun search(text: String, caseSensitive: Boolean = matchCase) {
        query = text
        matchCase = caseSensitive
        index = 0
    }

    fun step(delta: Int) {
        if (total > 0) index = (current + delta + total) % total
    }

    fun active(part: FindSection): Int {
        if (query.isEmpty() || part.count == 0) return -1
        val local = current - parts.takeWhile { it !== part }.sumOf { it.count }
        return if (local in 0 until part.count) local else -1
    }

    fun close() {
        search("")
        visible = false
    }
}

internal val LocalPageSearch = compositionLocalOf<PageSearch?> { null }

@Composable
internal fun rememberFindSection(search: PageSearch?): FindSection {
    val section = remember { FindSection() }
    DisposableEffect(section, search) {
        search?.parts?.add(section)
        onDispose { search?.parts?.remove(section) }
    }
    return section
}

internal fun highlightMatches(value: AnnotatedString, hits: List<IntRange>, active: Int) = buildAnnotatedString {
    append(value)
    hits.forEachIndexed { i, range ->
        addStyle(SpanStyle(background = if (i == active) Color(0xFFFFAB40) else Color(0xFFFFE082),
            color = Color.Black), range.first, range.last + 1)
    }
}

@Composable
internal fun nativeMatches(text: String): Triple<FindSection, List<IntRange>, Int> {
    val search = LocalPageSearch.current
    val section = rememberFindSection(search)
    val hits = remember(text, search?.query, search?.matchCase) {
        FindMatcher.ranges(search?.query.orEmpty(), text, search?.matchCase == true)
    }
    SideEffect { section.count = hits.size }
    return Triple(section, hits, search?.active(section) ?: -1)
}

@Composable
internal fun FindText(
    text: String, modifier: Modifier = Modifier,
    style: TextStyle = MaterialTheme.typography.bodyMedium, color: Color = Color.Unspecified,
) {
    val (part, hits, active) = nativeMatches(text)
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    LaunchedEffect(active, hits, layout) {
        val offset = hits.getOrNull(active)?.first ?: return@LaunchedEffect
        val result = layout?.takeIf { it.layoutInput.text.text == text } ?: return@LaunchedEffect
        part.bring.bringIntoView(result.getBoundingBox(offset))
    }
    Text(highlightMatches(AnnotatedString(text), hits, active), modifier.bringIntoViewRequester(part.bring),
        style = style, color = color, onTextLayout = { layout = it })
}

@Composable
internal fun ReplyInput(
    value: String, placeholder: String, enabled: Boolean, onValue: (String) -> Unit, label: String? = null,
) {
    val (part, hits, active) = nativeMatches(value)
    LaunchedEffect(active, hits) {
        if (active in hits.indices) part.bring.bringIntoView()
    }
    val transform = remember(hits, active) {
        VisualTransformation { TransformedText(highlightMatches(it, hits, active), OffsetMapping.Identity) }
    }
    TonalTextField(value, onValue, Modifier.bringIntoViewRequester(part.bring), enabled = enabled,
        minLines = 2, label = label, placeholder = placeholder, visualTransformation = transform)
}

internal class WebSearch(val controller: PageFindController, val modifier: Modifier, val onResult: (JsonObject) -> Unit)

@Composable
internal fun rememberWebSearch(): WebSearch {
    val search = LocalPageSearch.current
    val part = rememberFindSection(search)
    val controller = remember { PageFindController() }
    val query = search?.query.orEmpty()
    val matchCase = search?.matchCase == true
    val density = LocalDensity.current.density
    val scope = rememberCoroutineScope()
    var pending by remember { mutableStateOf(false) }
    LaunchedEffect(query, matchCase) {
        part.count = 0
        pending = query.isNotEmpty()
        if (pending) controller.findInPage(query, matchCase) else controller.clearFind()
    }
    val active = search?.active(part) ?: -1
    LaunchedEffect(active, pending) {
        if (!pending && part.count > 0) controller.selectMatch(active)
    }
    return WebSearch(controller, Modifier.bringIntoViewRequester(part.bring)) { result ->
        val total = result["total"].int()
        if (total != null && query.isNotEmpty()) {
            part.count = total
            pending = false
            val rect = result["rect"] as? JsonObject
            val top = (rect?.get("top") as? JsonPrimitive)?.floatOrNull
            if (top != null && active >= 0 && result["current"].int() == active) {
                scope.launch { part.bring.bringIntoView(Rect(0f, top * density, 1f, (top + 30) * density)) }
            }
        }
    }
}

@Composable
internal fun PageFindBar(search: PageSearch) {
    AnimatedVisibility(
        visible = search.visible,
        enter = expandVertically(expandFrom = Alignment.Top) + fadeIn(),
        exit = shrinkVertically(shrinkTowards = Alignment.Top) + fadeOut(),
    ) {
        val focus = remember { FocusRequester() }
        val colors = MaterialTheme.colorScheme
        LaunchedEffect(search.visible) { if (search.visible) focus.requestFocus() }
        Surface(color = colors.surfaceContainerLow, contentColor = colors.onSurface) {
            Column(Modifier.fillMaxWidth()) {
                Row(
                    Modifier.fillMaxWidth().padding(start = 10.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Surface(
                        Modifier.weight(1f).heightIn(min = 40.dp),
                        shape = CircleShape,
                        color = colors.surfaceContainerHigh,
                    ) {
                        Row(
                            Modifier.fillMaxWidth().padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                                if (search.query.isEmpty()) {
                                    Text(
                                        stringResource(R.string.find_placeholder),
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = colors.onSurfaceVariant,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                                BasicTextField(
                                    value = search.query,
                                    onValueChange = { search.search(it) },
                                    modifier = Modifier.fillMaxWidth().focusRequester(focus),
                                    singleLine = true,
                                    textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.onSurface),
                                    cursorBrush = SolidColor(colors.primary),
                                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                                    keyboardActions = KeyboardActions(onSearch = { search.step(1) }),
                                )
                            }
                            if (search.query.isNotEmpty()) {
                                val countText = if (search.total == 0) "0/0" else "${search.current + 1}/${search.total}"
                                val countDesc = if (search.total == 0) stringResource(R.string.find_no_matches) else countText
                                Text(
                                    countText,
                                    Modifier.semantics { contentDescription = countDesc },
                                    style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                                    color = if (search.total == 0) colors.error else colors.onSurfaceVariant,
                                    maxLines = 1,
                                )
                                IconButton(onClick = { search.search("") }, modifier = Modifier.size(28.dp)) {
                                    Icon(
                                        Icons.Rounded.Cancel,
                                        stringResource(R.string.action_clear_search),
                                        Modifier.size(16.dp),
                                        tint = colors.onSurfaceVariant,
                                    )
                                }
                            }
                        }
                    }
                    IconToggleButton(
                        checked = search.matchCase,
                        onCheckedChange = { search.search(search.query, it) },
                        modifier = Modifier.size(40.dp),
                        colors = IconButtonDefaults.iconToggleButtonColors(
                            checkedContainerColor = colors.primaryContainer,
                            checkedContentColor = colors.onPrimaryContainer,
                        ),
                    ) {
                        Icon(Icons.Rounded.TextFields, stringResource(R.string.find_match_case), Modifier.size(20.dp))
                    }
                    IconButton({ search.step(-1) }, Modifier.size(40.dp), enabled = search.total > 0) {
                        Icon(Icons.Rounded.KeyboardArrowUp, stringResource(R.string.find_previous))
                    }
                    IconButton({ search.step(1) }, Modifier.size(40.dp), enabled = search.total > 0) {
                        Icon(Icons.Rounded.KeyboardArrowDown, stringResource(R.string.find_next))
                    }
                    IconButton(search::close, Modifier.size(40.dp)) {
                        Icon(Icons.Rounded.Close, stringResource(R.string.action_close), Modifier.size(20.dp))
                    }
                }
                SoftDivider()
            }
        }
    }
}

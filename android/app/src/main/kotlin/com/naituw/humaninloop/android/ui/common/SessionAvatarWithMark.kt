package com.naituw.humaninloop.android.ui.common

import androidx.annotation.DrawableRes
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.theme.LocalAskHumanDarkTheme
import com.naituw.humaninloop.engine.SessionMarkVocab
import com.naituw.humaninloop.protocol.MarkEntry

fun markIconResource(glyph: String): Int? = when (glyph) {
    "i:circle" -> R.drawable.ic_mark_circle
    "i:square" -> R.drawable.ic_mark_square
    "i:triangle" -> R.drawable.ic_mark_triangle
    "i:diamond" -> R.drawable.ic_mark_diamond
    "i:star" -> R.drawable.ic_mark_star
    "i:heart" -> R.drawable.ic_mark_heart
    "i:bolt" -> R.drawable.ic_mark_bolt
    "i:flag" -> R.drawable.ic_mark_flag
    "i:bookmark" -> R.drawable.ic_mark_bookmark
    "i:bug" -> R.drawable.ic_mark_bug
    "i:wrench" -> R.drawable.ic_mark_wrench
    "i:code" -> R.drawable.ic_mark_code
    "i:terminal" -> R.drawable.ic_mark_terminal
    "i:rocket" -> R.drawable.ic_mark_rocket
    "i:flask" -> R.drawable.ic_mark_flask
    "i:book" -> R.drawable.ic_mark_book
    "i:chat" -> R.drawable.ic_mark_chat
    "i:shield" -> R.drawable.ic_mark_shield
    "i:gear" -> R.drawable.ic_mark_gear
    "i:globe" -> R.drawable.ic_mark_globe
    "i:phone" -> R.drawable.ic_mark_phone
    "i:chart" -> R.drawable.ic_mark_chart
    "i:fire" -> R.drawable.ic_mark_fire
    "i:moon" -> R.drawable.ic_mark_moon
    else -> null
}

fun markColor(color: String): Color =
    SessionMarkVocab.colorHex[color]?.let { Color(0xFF000000.toInt() or it) } ?: Color(0xFF64748B)

private data class AgentVisualStyle(
    @DrawableRes val logoRes: Int,
    val tileBrush: Brush,
    val hairline: Color,
    val tintWhite: Boolean,
    val markScale: Float,
)

private val NightTileBrush = Brush.verticalGradient(
    listOf(Color(0xFF3B3B40), Color(0xFF17171A)),
)

private val ClaudeTileBrush = Brush.verticalGradient(
    listOf(Color(0xFFDC8465), Color(0xFFD97857)),
)

private val DeepSeekTileBrush = Brush.verticalGradient(
    listOf(Color(0xFF6F88FF), Color(0xFF4D6BFE)),
)

private val GrokTileBrush = Brush.verticalGradient(
    listOf(Color(0xFF1C1C1E), Color(0xFF08080A)),
)

private val WhiteTileBrush = Brush.verticalGradient(
    listOf(Color(0xFFFFFFFF), Color(0xFFF8FAFE)),
)

private val PorcelainTileBrush = Brush.linearGradient(
    colorStops = arrayOf(
        0.10f to Color(0xFFFFFFFF),
        0.47f to Color(0xFFF8FBFF),
        1.00f to Color(0xFFEAF1FB),
    ),
    start = Offset.Zero,
    end = Offset(Float.POSITIVE_INFINITY, Float.POSITIVE_INFINITY),
)

private fun resolveAgentStyle(agentKind: String): AgentVisualStyle {
    val normalized = agentKind.trim().lowercase()
    return when {
        normalized == "claude" || normalized.startsWith("claude-") || normalized.startsWith("claude_") ->
            AgentVisualStyle(
                logoRes = R.drawable.ic_agent_claude,
                tileBrush = ClaudeTileBrush,
                hairline = Color.White.copy(alpha = 0.16f),
                tintWhite = true,
                markScale = 0.58f,
            )
        normalized == "cursor" || normalized.startsWith("cursor-") || normalized.startsWith("cursor_") ->
            AgentVisualStyle(
                logoRes = R.drawable.ic_agent_cursor,
                tileBrush = NightTileBrush,
                hairline = Color.White.copy(alpha = 0.16f),
                tintWhite = true,
                markScale = 0.54f,
            )
        normalized == "codex" || normalized.startsWith("codex-") || normalized.startsWith("codex_") ->
            AgentVisualStyle(
                logoRes = R.drawable.ic_agent_codex,
                tileBrush = WhiteTileBrush,
                hairline = Color.Black.copy(alpha = 0.10f),
                tintWhite = false,
                markScale = 0.68f,
            )
        normalized == "grok" || normalized.startsWith("grok-") ->
            AgentVisualStyle(
                logoRes = R.drawable.ic_agent_grok,
                tileBrush = GrokTileBrush,
                hairline = Color.White.copy(alpha = 0.16f),
                tintWhite = true,
                markScale = 0.54f,
            )
        normalized == "pi" ->
            AgentVisualStyle(
                logoRes = R.drawable.ic_agent_pi,
                tileBrush = NightTileBrush,
                hairline = Color.White.copy(alpha = 0.16f),
                tintWhite = false,
                markScale = 0.50f,
            )
        normalized == "dsh" || normalized.startsWith("deepseek") ->
            AgentVisualStyle(
                logoRes = R.drawable.ic_agent_dsh,
                tileBrush = DeepSeekTileBrush,
                hairline = Color.White.copy(alpha = 0.16f),
                tintWhite = true,
                markScale = 0.60f,
            )
        normalized == "antigravity" || normalized == "agy" || normalized == "gemini" ->
            AgentVisualStyle(
                logoRes = R.drawable.ic_agent_antigravity,
                tileBrush = WhiteTileBrush,
                hairline = Color.Black.copy(alpha = 0.10f),
                tintWhite = false,
                markScale = 0.62f,
            )
        else ->
            AgentVisualStyle(
                logoRes = R.drawable.ic_agent_askhuman,
                tileBrush = PorcelainTileBrush,
                hairline = Color(0xFF547296).copy(alpha = 0.22f),
                tintWhite = false,
                markScale = 0.66f,
            )
    }
}

@Composable
private fun AgentBadgeTile(
    agentKind: String,
    size: Dp,
    modifier: Modifier = Modifier,
    contentDescription: String? = agentKind,
) {
    val style = resolveAgentStyle(agentKind)
    val tileShape = RoundedCornerShape(size * 0.28f)
    val minHairline = if (size < 24.dp) 0.5f else 0.75f
    val hairlineWidth = (size.value / 72f).coerceAtLeast(minHairline).dp

    Box(
        modifier
            .size(size)
            .clip(tileShape)
            .background(style.tileBrush)
            .border(hairlineWidth, style.hairline, tileShape),
        contentAlignment = Alignment.Center,
    ) {
        Image(
            painter = painterResource(style.logoRes),
            contentDescription = contentDescription,
            modifier = Modifier.size(size * style.markScale),
            contentScale = ContentScale.Fit,
            colorFilter = if (style.tintWhite) ColorFilter.tint(Color.White) else null,
        )
    }
}

/**
 * Compact overlapping stack of mini Agent badges for folded tree disclosure rows (matching iOS
 * `AgentBadgeStack`). Carves each cutout ring with [BlendMode.DstOut] inside an offscreen layer so
 * the ring transparently reveals the card or pressed-ripple surface in both Light and Dark themes.
 */
@Composable
fun AgentBadgeStack(
    agentKinds: List<String>,
    modifier: Modifier = Modifier,
    size: Dp = 18.dp,
    overlap: Dp = 4.dp,
    cutout: Dp = 1.5.dp,
) {
    if (agentKinds.isEmpty()) return
    val step = size - overlap
    val totalWidth = size + step * (agentKinds.size - 1)
    val cornerRadius = size * 0.28f

    Box(
        modifier = modifier
            .width(totalWidth)
            .height(size)
            .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
            .clearAndSetSemantics {},
        contentAlignment = Alignment.CenterStart,
    ) {
        for (index in agentKinds.indices.reversed()) {
            val xOffset = step * index
            if (index < agentKinds.lastIndex) {
                Box(
                    Modifier
                        .offset(x = xOffset - cutout)
                        .requiredSize(size + cutout * 2)
                        .drawBehind {
                            val radiusPx = (cornerRadius + cutout).toPx()
                            drawRoundRect(
                                color = Color.Black,
                                cornerRadius = CornerRadius(radiusPx, radiusPx),
                                blendMode = BlendMode.DstOut,
                            )
                        },
                )
            }
            AgentBadgeTile(
                agentKind = agentKinds[index],
                size = size,
                modifier = Modifier.offset(x = xOffset),
                contentDescription = null,
            )
        }
    }
}

/**
 * Canonical AskHuman Agent brand squircle badge (matching desktop and iOS `AgentBadge.swift`)
 * with an optional session-mark overlay chip at the bottom-right corner.
 */
@Composable
fun SessionAvatarWithMark(
    agentKind: String,
    mark: MarkEntry? = null,
    modifier: Modifier = Modifier,
    size: Dp = 42.dp,
    showLabel: Boolean = true,
    cutoutColor: Color = MaterialTheme.colorScheme.surfaceContainerLowest,
    statusDotColor: Color? = null,
) {
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Box(Modifier.size(size)) {
            AgentBadgeTile(agentKind = agentKind, size = size)
            if (statusDotColor != null) {
                Box(
                    Modifier
                        .align(Alignment.TopEnd)
                        .offset(x = 3.dp, y = (-3).dp)
                        .size(12.dp)
                        .background(cutoutColor, CircleShape)
                        .padding(1.5.dp)
                        .background(statusDotColor, CircleShape),
                )
            }
            if (mark != null) {
                val badgeSize = (size * 0.50f).coerceAtLeast(18.dp)
                Box(
                    Modifier
                        .align(Alignment.BottomEnd)
                        .offset(x = 4.dp, y = 4.dp)
                        .size(badgeSize)
                        .background(markColor(mark.color), CircleShape)
                        .border(1.75.dp, cutoutColor, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    val iconId = markIconResource(mark.glyph)
                    if (iconId != null) {
                        Icon(
                            painter = painterResource(iconId),
                            contentDescription = mark.glyph.removePrefix("i:"),
                            modifier = Modifier.size(badgeSize * 0.58f),
                            tint = Color.White,
                        )
                    } else {
                        Text(
                            text = mark.glyph,
                            color = Color.White,
                            fontSize = (badgeSize.value * 0.50f).sp,
                            fontWeight = FontWeight.Bold,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
        if (showLabel) SessionMarkLabel(mark)
    }
}

@Composable
fun SessionMarkLabel(mark: MarkEntry?, modifier: Modifier = Modifier) {
    if (mark == null || mark.label.isBlank()) return
    val base = markColor(mark.color)
    val dark = LocalAskHumanDarkTheme.current
    val container = if (dark) lerp(base, Color.White, 0.25f).copy(alpha = 0.22f) else base.copy(alpha = 0.14f)
    val textColor = if (dark) lerp(base, Color.White, 0.58f) else base
    Surface(
        modifier = modifier,
        shape = CircleShape,
        color = container,
    ) {
        Text(
            text = mark.label,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            color = textColor,
            style = MaterialTheme.typography.labelMedium,
            fontWeight = FontWeight.SemiBold,
        )
    }
}

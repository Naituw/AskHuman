package com.naituw.humaninloop.android.ui.common

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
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

fun markColor(color: String) = Color(0xFF000000.toInt() or SessionMarkVocab.colorHex.getValue(color))

@Composable
fun SessionAvatarWithMark(
    agentKind: String,
    mark: MarkEntry? = null,
    modifier: Modifier = Modifier,
    size: Dp = 40.dp,
    showLabel: Boolean = true,
) {
    val icon = when (agentKind.lowercase()) {
        "codex", "codex-desktop" -> Icons.Rounded.Terminal
        "claude", "claude-code" -> Icons.Rounded.AutoAwesome
        "cursor", "cursor-desktop" -> Icons.Rounded.NearMe
        "gemini" -> Icons.Rounded.Diamond
        else -> Icons.Rounded.SmartToy
    }
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.size(size).background(MaterialTheme.colorScheme.secondaryContainer, CircleShape)) {
            Icon(icon, agentKind, Modifier.align(Alignment.Center).size(size * 0.55f),
                tint = MaterialTheme.colorScheme.onSecondaryContainer)
            if (mark != null) {
                Box(
                    Modifier.align(Alignment.BottomEnd).offset(3.dp, 2.dp).size(size * 0.53f)
                        .background(markColor(mark.color), CircleShape)
                        .border(1.dp, MaterialTheme.colorScheme.surface, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    val id = markIconResource(mark.glyph)
                    if (id != null) {
                        Icon(painterResource(id), mark.glyph.removePrefix("i:"), Modifier.size(size * 0.32f), Color.White)
                    } else {
                        Text(mark.glyph, color = Color.White, style = MaterialTheme.typography.labelSmall,
                            fontWeight = FontWeight.Bold)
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
    val color = markColor(mark.color)
    Surface(modifier, shape = CircleShape, color = color.copy(alpha = 0.14f)) {
        Text(mark.label, Modifier.padding(horizontal = 7.dp, vertical = 2.dp), maxLines = 1,
            style = MaterialTheme.typography.labelMedium)
    }
}

package com.naituw.humaninloop.android.ui.agents

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
import com.naituw.humaninloop.android.ui.common.AgentBadgeStack

/**
 * Draws full-height continuous tree connector lines across the entire row container (spanning
 * behind the top divider seam) so consecutive parent, child, and fold rows connect with 0dp gaps.
 */
internal fun Modifier.agentTreeGuides(
    depth: Int,
    ancestorGuides: List<Boolean>,
    isLastSibling: Boolean,
    isAdopted: Boolean,
    hasVisibleChildren: Boolean,
    railColor: Color,
    elbowY: Dp? = null,
    stemStartY: Dp? = null,
): Modifier {
    val drawsChildStem = AgentTreeMetrics.drawsChildStem(depth, hasVisibleChildren)
    if (depth <= 0 && !drawsChildStem) return this

    return drawBehind {
        val strokePx = 1.dp.toPx()
        val halfStrokePx = strokePx / 2f
        val isRtl = layoutDirection == LayoutDirection.Rtl
        fun gx(x: Float): Float = if (isRtl) size.width - x else x

        if (depth > 0) {
            val visibleAncestors = ancestorGuides.take(AGENT_TREE_MAX_VISUAL_DEPTH - 1)
            visibleAncestors.forEachIndexed { index, show ->
                if (show) {
                    val x = gx(AgentTreeMetrics.railXDp(index).dp.toPx())
                    drawLine(
                        color = railColor,
                        start = Offset(x, 0f),
                        end = Offset(x, size.height),
                        strokeWidth = strokePx,
                        cap = StrokeCap.Butt,
                    )
                }
            }

            val x = AgentTreeMetrics.ownRailXDp(depth).dp.toPx()
            val y = (elbowY?.toPx() ?: (size.height / 2f)).coerceIn(0f, size.height)
            val tickEndX = AgentTreeMetrics.contentStartXDp(depth).dp.toPx()
            val continuesDown = AgentTreeMetrics.continuesDown(
                depth = depth,
                ancestorGuides = ancestorGuides,
                isLastSibling = isLastSibling,
                hasVisibleChildren = hasVisibleChildren,
            )
            val dashPx = 3.dp.toPx()
            val gapPx = 2.dp.toPx()
            val periodPx = dashPx + gapPx

            if (continuesDown) {
                val stroke = Stroke(
                    width = strokePx,
                    cap = StrokeCap.Butt,
                    join = StrokeJoin.Miter,
                    pathEffect = if (isAdopted) PathEffect.dashPathEffect(floatArrayOf(dashPx, gapPx), 0f) else null,
                )
                val vertical = Path().apply {
                    moveTo(gx(x), 0f)
                    lineTo(gx(x), size.height)
                }
                drawPath(vertical, color = railColor, style = stroke)

                // Start horizontal ticks past the vertical rail stroke to avoid double-blended junction dots.
                val tickStartX = x + halfStrokePx
                val horizontal = Path().apply {
                    moveTo(gx(tickStartX), y)
                    lineTo(gx(tickEndX), y)
                }
                drawPath(horizontal, color = railColor, style = stroke)
            } else {
                // Align adopted corner dashes so the elbow sits centered on a dash rather than inside a gap.
                val cornerPhase = if (isAdopted) {
                    (((dashPx / 2f - y) % periodPx) + periodPx) % periodPx
                } else {
                    0f
                }
                val cornerStroke = Stroke(
                    width = strokePx,
                    cap = StrokeCap.Butt,
                    join = StrokeJoin.Miter,
                    pathEffect = if (isAdopted) PathEffect.dashPathEffect(floatArrayOf(dashPx, gapPx), cornerPhase) else null,
                )
                val corner = Path().apply {
                    moveTo(gx(x), 0f)
                    lineTo(gx(x), y)
                    lineTo(gx(tickEndX), y)
                }
                drawPath(corner, color = railColor, style = cornerStroke)
            }
        }

        if (drawsChildStem && stemStartY != null) {
            val startYPx = stemStartY.toPx()
            if (startYPx < size.height) {
                val stemX = gx(AgentTreeMetrics.parentStemXDp(depth).dp.toPx())
                drawLine(
                    color = railColor,
                    start = Offset(stemX, startYPx),
                    end = Offset(stemX, size.height),
                    strokeWidth = strokePx,
                    cap = StrokeCap.Butt,
                )
            }
        }
    }
}

@Composable
internal fun AgentFoldDisclosureRow(
    row: AgentFoldRow,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val summary = foldSummaryText(row)
    val actionLabel = stringResource(if (row.isExpanded) R.string.action_collapse else R.string.action_expand)
    val colors = MaterialTheme.colorScheme

    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = 44.dp)
            .testTag("agent-fold-${row.parentId}")
            .clickable(
                role = Role.Button,
                onClickLabel = actionLabel,
                onClick = onToggle,
            )
            .padding(
                start = AgentTreeMetrics.contentStartXDp(row.depth).dp,
                end = AgentTreeMetrics.ROW_START_DP.dp,
                top = 10.dp,
                bottom = 10.dp,
            ),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(
            imageVector = if (row.isExpanded) Icons.Rounded.KeyboardArrowDown else Icons.AutoMirrored.Rounded.KeyboardArrowRight,
            contentDescription = null,
            modifier = Modifier.size(16.dp),
            tint = colors.onSurfaceVariant.copy(alpha = 0.72f),
        )
        if (row.previewAgents.isNotEmpty()) {
            AgentBadgeStack(agentKinds = row.previewAgents)
        }
        Text(
            text = summary,
            style = MaterialTheme.typography.bodySmall,
            fontWeight = FontWeight.Medium,
            color = colors.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
internal fun foldSummaryText(row: AgentFoldRow): String = when (row.summaryKind) {
    AgentFoldSummaryKind.GENERIC -> pluralStringResource(
        R.plurals.agents_fold_sub_sessions,
        row.totalCount,
        row.totalCount,
    )
    AgentFoldSummaryKind.IDLE_ONLY -> pluralStringResource(
        R.plurals.agents_fold_idle_sub_sessions,
        row.idleCount,
        row.idleCount,
    )
    AgentFoldSummaryKind.ENDED_ONLY -> pluralStringResource(
        R.plurals.agents_fold_ended_sub_sessions,
        row.endedCount,
        row.endedCount,
    )
    AgentFoldSummaryKind.MIXED -> stringResource(
        R.string.agents_fold_mixed_sub_sessions,
        row.totalCount,
        row.idleCount,
        row.endedCount,
    )
}

package com.naituw.humaninloop.android.ui.common

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.naituw.humaninloop.android.R
import kotlinx.coroutines.delay

/**
 * Calm inline top navigation bar matching iOS inline navigation bar proportions (56dp height,
 * clean title typography, restrained leading/trailing slots, subtle bottom hairline).
 */
@Composable
fun CalmTopBar(
    title: @Composable () -> Unit,
    modifier: Modifier = Modifier,
    navigationIcon: (@Composable () -> Unit)? = null,
    actions: (@Composable RowScope.() -> Unit)? = null,
    containerColor: Color = MaterialTheme.colorScheme.background,
    showDivider: Boolean = false,
) {
    Surface(
        modifier = modifier.fillMaxWidth(),
        color = containerColor,
        contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Column(Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 54.dp)
                    .padding(horizontal = 4.dp, vertical = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (navigationIcon != null) {
                    navigationIcon()
                } else {
                    Spacer(Modifier.width(12.dp))
                }
                Box(
                    modifier = Modifier.weight(1f).padding(horizontal = 4.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    title()
                }
                if (actions != null) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(2.dp),
                        content = actions,
                    )
                } else {
                    Spacer(Modifier.width(8.dp))
                }
            }
            if (showDivider) SoftDivider()
        }
    }
}

/**
 * Quiet list title matching iOS `SyncTitle` (`ListChrome.swift`): shows the plain tab title
 * normally and only crossfades to "Updating..." or "Connecting..." after a 600ms debounce so
 * brief refreshes never flicker or add permanent status pill noise.
 */
@Composable
fun SyncTitle(
    title: String,
    syncing: Boolean,
    reconnecting: Boolean,
    modifier: Modifier = Modifier,
) {
    val busy = syncing || reconnecting
    var showBusy by remember { mutableStateOf(false) }
    LaunchedEffect(busy) {
        if (!busy) {
            showBusy = false
        } else {
            delay(600)
            showBusy = true
        }
    }
    val reduceMotion = AskHumanMotion.reduceMotion()
    AnimatedContent(
        targetState = showBusy && busy,
        modifier = modifier,
        transitionSpec = {
            if (reduceMotion) fadeIn(tween(0)) togetherWith fadeOut(tween(0))
            else fadeIn(tween(260)) togetherWith fadeOut(tween(220))
        },
        label = "syncTitle",
    ) { showingStatus ->
        if (showingStatus) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                CircularProgressIndicator(
                    modifier = Modifier.size(15.dp),
                    strokeWidth = 2.dp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    text = stringResource(if (reconnecting) R.string.sync_connecting else R.string.sync_updating),
                    style = MaterialTheme.typography.titleMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        } else {
            Text(
                text = title,
                style = MaterialTheme.typography.titleLarge,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/**
 * Shown only when a list filter is active (0dp height when unfiltered), matching iOS `FilterNote`.
 */
@Composable
fun FilterActiveRow(
    label: String,
    onClear: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLowest,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 14.dp, end = 6.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                Icons.Rounded.FilterList,
                contentDescription = null,
                modifier = Modifier.size(16.dp),
                tint = MaterialTheme.colorScheme.primary,
            )
            Text(
                text = stringResource(R.string.filter_active_label, label),
                modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.bodyMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            TextButton(onClick = onClear) {
                Text(stringResource(R.string.filter_clear), fontWeight = FontWeight.SemiBold)
            }
        }
    }
}

private val GroupedCardRadius = 16.dp
private val GroupedSingleShape = RoundedCornerShape(GroupedCardRadius)
private val GroupedTopShape = RoundedCornerShape(topStart = GroupedCardRadius, topEnd = GroupedCardRadius)
private val GroupedBottomShape = RoundedCornerShape(bottomStart = GroupedCardRadius, bottomEnd = GroupedCardRadius)

/** Per-row shape for flat [LazyColumn] items rendered with iOS `.insetGrouped` appearance. */
fun groupedListRowShape(index: Int, count: Int): Shape = when {
    count <= 1 -> GroupedSingleShape
    index == 0 -> GroupedTopShape
    index == count - 1 -> GroupedBottomShape
    else -> RectangleShape
}

/**
 * Single lazy row styled seamlessly as part of an iOS `.insetGrouped` section so `LazyColumn`
 * composes and recycles only visible rows instead of eagerly building every row in one item.
 *
 * [rowBackgroundModifier] is applied to the full-height container spanning behind both the top
 * divider seam and row content so continuous tree connector rails join across adjacent rows with
 * zero vertical gap.
 */
@Composable
fun GroupedLazyRow(
    index: Int,
    count: Int,
    modifier: Modifier = Modifier,
    containerColor: Color = MaterialTheme.colorScheme.surfaceContainerLowest,
    dividerLeadingInset: Dp = 16.dp,
    showTopDivider: Boolean = index > 0,
    overlayTopDivider: Boolean = false,
    rowBackgroundModifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = groupedListRowShape(index, count),
        color = containerColor,
        contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Box(modifier = Modifier.fillMaxWidth().then(rowBackgroundModifier)) {
            Column(modifier = Modifier.fillMaxWidth()) {
                if (showTopDivider && !overlayTopDivider) {
                    GroupedListDivider(leadingInset = dividerLeadingInset)
                }
                content()
            }
            if (showTopDivider && overlayTopDivider) {
                GroupedListDivider(
                    leadingInset = dividerLeadingInset,
                    modifier = Modifier.align(Alignment.TopStart),
                )
            }
        }
    }
}

/**
 * Clean iOS `.insetGrouped`-style grouped container for list sections and settings groups.
 * Holds multiple rows separated by [GroupedListDivider] without stacked double card padding.
 */
@Composable
fun GroupedListCard(
    modifier: Modifier = Modifier,
    containerColor: Color = MaterialTheme.colorScheme.surfaceContainerLowest,
    content: @Composable ColumnScope.() -> Unit,
) {
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = GroupedSingleShape,
        color = containerColor,
        contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Column(modifier = Modifier.fillMaxWidth(), content = content)
    }
}

@Composable
fun GroupedListDivider(leadingInset: Dp = 16.dp, modifier: Modifier = Modifier) {
    HorizontalDivider(
        modifier = modifier.padding(start = leadingInset),
        thickness = 0.5.dp,
        color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.65f),
    )
}

/**
 * Quiet section title above a [GroupedListCard] matching iOS grouped list section headers.
 */
@Composable
fun CalmSectionTitle(
    title: String,
    modifier: Modifier = Modifier,
    leadingIcon: ImageVector? = null,
    statusDotColor: Color? = null,
    trailing: String? = null,
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 6.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (statusDotColor != null) {
            Box(Modifier.size(7.dp).background(statusDotColor, CircleShape))
        }
        if (leadingIcon != null) {
            Icon(
                leadingIcon,
                contentDescription = null,
                modifier = Modifier.size(14.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Text(
            text = title,
            style = MaterialTheme.typography.labelLarge,
            fontWeight = FontWeight.SemiBold,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        if (!trailing.isNullOrBlank()) {
            Text(
                text = trailing,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.75f),
                maxLines = 1,
            )
        }
    }
}

/**
 * Calm neutral notice row where only the icon carries color (matching iOS `NoticeRow`).
 */
@Composable
fun CalmNoticeRow(
    icon: ImageVector,
    iconTint: Color,
    text: String,
    modifier: Modifier = Modifier,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
    onClose: (() -> Unit)? = null,
) {
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLowest,
        contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .then(if (onAction != null && actionLabel == null) Modifier.clickable(onClick = onAction) else Modifier)
                .padding(start = 14.dp, end = if (onClose != null || actionLabel != null) 4.dp else 14.dp, top = 10.dp, bottom = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(18.dp), tint = iconTint)
            Text(
                text = text,
                modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurface,
            )
            if (actionLabel != null && onAction != null) {
                TextButton(onClick = onAction, contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)) {
                    Text(actionLabel, style = MaterialTheme.typography.labelLarge)
                }
            }
            if (onClose != null) {
                IconButton(onClick = onClose, modifier = Modifier.size(36.dp)) {
                    Icon(
                        Icons.Rounded.Close,
                        contentDescription = stringResource(R.string.action_close),
                        modifier = Modifier.size(16.dp),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}

/**
 * Centered icon-led empty state matching iOS `ContentUnavailableView`.
 */
@Composable
fun CalmEmptyState(
    icon: ImageVector,
    title: String,
    modifier: Modifier = Modifier,
    body: String? = null,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
) {
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 32.dp, vertical = 48.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            modifier = Modifier.size(40.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.55f),
        )
        Spacer(Modifier.height(4.dp))
        Text(
            text = title,
            style = MaterialTheme.typography.titleMedium,
            textAlign = TextAlign.Center,
            color = MaterialTheme.colorScheme.onSurface,
        )
        if (!body.isNullOrBlank()) {
            Text(
                text = body,
                style = MaterialTheme.typography.bodyMedium,
                textAlign = TextAlign.Center,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (actionLabel != null && onAction != null) {
            Spacer(Modifier.height(6.dp))
            FilledTonalButton(onClick = onAction, shape = CircleShape) {
                Text(actionLabel)
            }
        }
    }
}

/**
 * Gentle breathing skeleton rows while waiting for the first Mac snapshot (matching iOS `SkeletonRows`).
 */
@Composable
fun SkeletonListPlaceholder(
    rows: Int = 3,
    modifier: Modifier = Modifier,
) {
    val reduceMotion = AskHumanMotion.reduceMotion()
    val alpha = if (reduceMotion) {
        0.65f
    } else {
        val transition = rememberInfiniteTransition(label = "skeleton")
        transition.animateFloat(
            initialValue = 1.0f,
            targetValue = 0.42f,
            animationSpec = infiniteRepeatable(
                animation = tween(900, easing = FastOutSlowInEasing),
                repeatMode = RepeatMode.Reverse,
            ),
            label = "skeletonAlpha",
        ).value
    }
    val barColor = MaterialTheme.colorScheme.surfaceContainerHighest
    Column(
        modifier = modifier.fillMaxWidth().alpha(alpha),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Box(
            Modifier
                .padding(horizontal = 6.dp, vertical = 4.dp)
                .width(116.dp)
                .height(11.dp)
                .clip(RoundedCornerShape(4.dp))
                .background(barColor),
        )
        GroupedListCard {
            repeat(rows) { idx ->
                if (idx > 0) GroupedListDivider(leadingInset = 64.dp)
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 14.dp),
                    verticalAlignment = Alignment.Top,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Box(
                        Modifier
                            .size(38.dp)
                            .clip(RoundedCornerShape(10.dp))
                            .background(barColor),
                    )
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Box(
                            Modifier
                                .width((96 + (idx % 2) * 36).dp)
                                .height(12.dp)
                                .clip(RoundedCornerShape(4.dp))
                                .background(barColor),
                        )
                        Box(
                            Modifier
                                .fillMaxWidth(0.92f)
                                .height(10.dp)
                                .clip(RoundedCornerShape(4.dp))
                                .background(barColor),
                        )
                        Box(
                            Modifier
                                .fillMaxWidth(0.58f)
                                .height(10.dp)
                                .clip(RoundedCornerShape(4.dp))
                                .background(barColor),
                        )
                    }
                }
            }
        }
    }
}

/**
 * Brief iOS-style receipt overlay shown smoothly after sending/cancelling before advancing.
 */
@Composable
fun SentReceiptOverlay(
    icon: ImageVector,
    iconTint: Color,
    title: String,
    subtitle: String? = null,
    modifier: Modifier = Modifier,
) {
    val reduceMotion = AskHumanMotion.reduceMotion()
    var shown by remember { mutableStateOf(reduceMotion) }
    LaunchedEffect(Unit) { shown = true }
    val scale by animateFloatAsState(
        targetValue = if (shown) 1f else 0.55f,
        animationSpec = if (reduceMotion) tween(0) else spring(dampingRatio = 0.62f, stiffness = 360f),
        label = "receiptScale",
    )
    val alpha by animateFloatAsState(
        targetValue = if (shown) 1f else 0f,
        animationSpec = tween(if (reduceMotion) 0 else 180),
        label = "receiptAlpha",
    )
    Box(
        modifier = modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background.copy(alpha = 0.96f * alpha)),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 32.dp).alpha(alpha),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                modifier = Modifier.size(68.dp).scale(scale),
                tint = iconTint,
            )
            Text(title, style = MaterialTheme.typography.titleLarge)
            if (!subtitle.isNullOrBlank()) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

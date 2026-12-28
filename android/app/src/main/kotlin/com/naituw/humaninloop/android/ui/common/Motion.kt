package com.naituw.humaninloop.android.ui.common

import android.animation.ValueAnimator
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerInputEventHandler
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.clearAndSetSemantics
import kotlin.math.roundToInt

/**
 * Shared AskHuman motion tokens: opaque iOS-caliber push-pop transitions without layout-phase
 * relayout jitter or root-screen destruction, honoring system reduced-motion settings cleanly.
 */
object AskHumanMotion {
    val EmphasizedDecelerate = CubicBezierEasing(0.05f, 0.7f, 0.1f, 1.0f)

    const val PushDurationMs = 260
    const val PopDurationMs = 240
    const val PeerSwitchDurationMs = 220
    const val ReduceMotionFadeMs = 120
    const val TabFadeDurationMs = 130
    const val WebRevealFadeMs = 120

    @Composable
    fun reduceMotion(): Boolean = remember { !ValueAnimator.areAnimatorsEnabled() }

    /** Quick, calm crossfade for top-level tab switches without container size animation. */
    fun tabTransition(reduceMotion: Boolean): ContentTransform {
        if (reduceMotion) return ContentTransform(EnterTransition.None, ExitTransition.None, sizeTransform = null)
        return ContentTransform(
            targetContentEnter = fadeIn(tween(TabFadeDurationMs, easing = FastOutSlowInEasing)),
            initialContentExit = fadeOut(tween(TabFadeDurationMs - 20, easing = FastOutSlowInEasing)),
            sizeTransform = null,
        )
    }
}

/** True while an enclosing [PushPopHost] is actively animating a push, pop, or peer slide. */
val LocalPushTransitionRunning = compositionLocalOf { false }

// Hoist constant modifiers outside @Composable so conditional application inside PushPopHost
// never creates slot-table lambda collisions under Kotlin 2.1 Compose lambda memoization.
private val TouchBlockerModifier: Modifier = Modifier.pointerInput(Unit, PointerInputEventHandler { })
private val ObscuredLayerModifier: Modifier = Modifier
    .focusProperties { canFocus = false }
    .clearAndSetSemantics {}

private enum class StackTransitionKind { Push, Pop, Peer }

@Stable
private class StackTransition<K : Any>(
    val kind: StackTransitionKind,
    val underKey: K,
    val overKey: K,
    val mountedKeys: List<K>,
    val peerSign: Int,
    val reduceMotion: Boolean,
    initialProgress: Float,
    val targetProgress: Float,
    val durationMs: Int,
) {
    val anim = Animatable(initialProgress)
    var finished by mutableStateOf(false)
}

private class PushPopTracker<K : Any>(initialStack: List<K>) {
    var lastStack: List<K> = initialStack
    var inFlight: StackTransition<K>? = null
}

private fun <K : Any> createTransition(
    from: List<K>,
    to: List<K>,
    inFlight: StackTransition<K>?,
    peerDirection: Int,
    reduceMotion: Boolean,
): StackTransition<K>? {
    if (from.isEmpty() || to.isEmpty()) return null
    val fromTop = from.last()
    val toTop = to.last()
    if (fromTop == toTop) return null

    return when {
        to.size > from.size -> {
            val under = to[to.lastIndex - 1]
            val resuming = inFlight?.takeIf { it.kind == StackTransitionKind.Pop && it.overKey == toTop && it.underKey == under }
            val start = resuming?.anim?.value ?: 0f
            val baseDuration = if (reduceMotion) AskHumanMotion.ReduceMotionFadeMs else AskHumanMotion.PushDurationMs
            val duration = if (resuming != null) (baseDuration * (1f - start)).roundToInt().coerceAtLeast(60) else baseDuration
            StackTransition(
                kind = StackTransitionKind.Push,
                underKey = under,
                overKey = toTop,
                mountedKeys = to.distinct(),
                peerSign = 1,
                reduceMotion = reduceMotion,
                initialProgress = start,
                targetProgress = 1f,
                durationMs = duration,
            )
        }
        to.size < from.size -> {
            val resuming = inFlight?.takeIf { it.kind == StackTransitionKind.Push && it.overKey == fromTop && it.underKey == toTop }
            val start = resuming?.anim?.value ?: 1f
            val baseDuration = if (reduceMotion) AskHumanMotion.ReduceMotionFadeMs else AskHumanMotion.PopDurationMs
            val duration = if (resuming != null) (baseDuration * start).roundToInt().coerceAtLeast(60) else baseDuration
            val mounted = (if (fromTop in to) to else to + fromTop).distinct()
            StackTransition(
                kind = StackTransitionKind.Pop,
                underKey = toTop,
                overKey = fromTop,
                mountedKeys = mounted,
                peerSign = 1,
                reduceMotion = reduceMotion,
                initialProgress = start,
                targetProgress = 0f,
                durationMs = duration,
            )
        }
        else -> {
            // Peer switch at the same stack depth (e.g. next/previous request in Inbox).
            val sign = if (peerDirection < 0) -1 else 1
            val useFade = reduceMotion || peerDirection == 0
            val mounted = (to.dropLast(1) + fromTop + toTop).distinct()
            StackTransition(
                kind = StackTransitionKind.Peer,
                underKey = fromTop,
                overKey = toTop,
                mountedKeys = mounted,
                peerSign = sign,
                reduceMotion = useFade,
                initialProgress = 0f,
                targetProgress = 1f,
                durationMs = if (useFade) AskHumanMotion.ReduceMotionFadeMs else AskHumanMotion.PeerSwitchDurationMs,
            )
        }
    }
}

/**
 * Retained-root, RenderThread-driven navigation stack host.
 *
 * - Keeps lower stack entries (such as tab roots) mounted so pushing and popping never destroy or
 *   re-compose heavy lists on Frame 0.
 * - Animates horizontal slides strictly inside [Modifier.graphicsLayer] (draw/layer phase) so
 *   animations incur zero recomposition, zero layout/placement passes, and zero `onGloballyPositioned`
 *   churn on 90Hz/120Hz displays.
 * - Clears semantics, focus, and overdraw on obscured layers so accessibility, keyboard traversal,
 *   and UI tests observe only the active foreground page.
 */
@Composable
fun <K : Any> PushPopHost(
    stack: List<K>,
    modifier: Modifier = Modifier,
    peerDirection: Int = 0,
    reduceMotion: Boolean = AskHumanMotion.reduceMotion(),
    content: @Composable (key: K, active: Boolean) -> Unit,
) {
    require(stack.isNotEmpty()) { "PushPopHost requires a non-empty stack" }
    val focusManager = LocalFocusManager.current
    val tracker = remember { PushPopTracker(stack) }
    val transition = remember(stack) {
        createTransition(
            from = tracker.lastStack,
            to = stack,
            inFlight = tracker.inFlight,
            peerDirection = peerDirection,
            reduceMotion = reduceMotion,
        )
    }
    val activeTransition = transition?.takeUnless { it.finished }
    SideEffect {
        tracker.lastStack = stack
        tracker.inFlight = activeTransition
    }

    LaunchedEffect(transition) {
        if (transition == null) return@LaunchedEffect
        if (transition.kind == StackTransitionKind.Push || transition.kind == StackTransitionKind.Peer) {
            focusManager.clearFocus(force = true)
        }
        try {
            // Let Frame 0 finish composing and uploading the incoming screen's RenderNode off-screen
            // before starting the slide clock so the glide always begins cleanly from the right edge.
            if (transition.kind == StackTransitionKind.Push || transition.kind == StackTransitionKind.Peer) {
                withFrameNanos { }
            }
            transition.anim.animateTo(
                targetValue = transition.targetProgress,
                animationSpec = tween(
                    durationMillis = transition.durationMs,
                    easing = if (transition.reduceMotion) FastOutSlowInEasing else AskHumanMotion.EmphasizedDecelerate,
                ),
            )
        } finally {
            transition.finished = true
            if (tracker.inFlight === transition) {
                tracker.inFlight = null
            }
        }
    }

    val topKey = stack.last()
    val mountedKeys = activeTransition?.mountedKeys ?: stack

    CompositionLocalProvider(LocalPushTransitionRunning provides (activeTransition != null)) {
        Box(modifier.fillMaxSize().clipToBounds()) {
            mountedKeys.forEach { layerKey ->
                val isOver = activeTransition != null && layerKey == activeTransition.overKey
                if (isOver && !activeTransition.reduceMotion && activeTransition.kind != StackTransitionKind.Peer) {
                    // Align the scrim's right edge with the sliding sheet's left edge so it never
                    // overdraws pixels already covered by the opaque incoming sheet.
                    Box(
                        Modifier
                            .fillMaxSize()
                            .graphicsLayer {
                                val p = activeTransition.anim.value
                                translationX = -size.width * p
                                alpha = 0.06f * p
                            }
                            .background(Color.Black),
                    )
                }
                key(layerKey) {
                    val isLogicalTop = layerKey == topKey
                    val isUnder = activeTransition != null && layerKey == activeTransition.underKey
                    val isVisible = if (activeTransition == null) isLogicalTop else (isUnder || isOver)

                    val layerModifier = Modifier
                        .fillMaxSize()
                        .graphicsLayer {
                            // Cache static sliding sheets in offscreen GPU textures during transitions:
                            // the under-page is always static, and the over-page is static while
                            // popping out. Keep the incoming Push/Peer over-page in Auto mode so live
                            // WebView paints or blinking cursors never trigger full-screen FBO re-copies.
                            val useOffscreen = activeTransition != null && (
                                isUnder || (isOver && activeTransition.kind == StackTransitionKind.Pop)
                            )
                            compositingStrategy = if (useOffscreen) {
                                CompositingStrategy.Offscreen
                            } else {
                                CompositingStrategy.Auto
                            }
                            if (!isVisible) {
                                alpha = 0f
                                translationX = 0f
                            } else if (activeTransition == null) {
                                alpha = 1f
                                translationX = 0f
                            } else {
                                val p = activeTransition.anim.value
                                if (activeTransition.reduceMotion) {
                                    translationX = 0f
                                    alpha = if (isOver) p else 1f
                                } else {
                                    alpha = 1f
                                    translationX = when (activeTransition.kind) {
                                        StackTransitionKind.Push, StackTransitionKind.Pop -> when {
                                            isOver -> size.width * (1f - p)
                                            isUnder -> -size.width * 0.24f * p
                                            else -> 0f
                                        }
                                        StackTransitionKind.Peer -> {
                                            val sign = activeTransition.peerSign
                                            when {
                                                isOver -> sign * size.width * (1f - p)
                                                isUnder -> -sign * size.width * 0.26f * p
                                                else -> 0f
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        .then(if (isLogicalTop && mountedKeys.size > 1) TouchBlockerModifier else Modifier)
                        .then(if (!isLogicalTop) ObscuredLayerModifier else Modifier)

                    Box(layerModifier) {
                        content(layerKey, isLogicalTop)
                    }
                }
            }
        }
    }
}

package com.naituw.humaninloop.android.ui.common

import android.animation.ValueAnimator
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.unit.IntOffset

/**
 * Shared AskHuman motion tokens: opaque iOS-caliber push-pop transitions without size-transform
 * jitter or semi-transparent ghosting, honoring system reduced-motion settings cleanly.
 */
object AskHumanMotion {
    val EmphasizedDecelerate = CubicBezierEasing(0.05f, 0.7f, 0.1f, 1.0f)

    const val PushDurationMs = 260
    const val PopDurationMs = 240
    const val PeerSwitchDurationMs = 220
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

    /**
     * Solid-sheet push/pop horizontal slide matching iOS UINavigationController:
     * - No opacity fade on the incoming opaque sheet (zero ghosting/bleed-through).
     * - No SizeTransform (zero vertical jump).
     * - Explicit depth z-index so the deeper screen is always stacked on top during push and pop.
     */
    fun pushPopTransition(forward: Boolean, reduceMotion: Boolean, targetDepth: Int = if (forward) 1 else 0): ContentTransform {
        if (reduceMotion) {
            return ContentTransform(fadeIn(tween(120)), fadeOut(tween(100)), sizeTransform = null)
        }
        return if (forward) {
            val slideSpec = tween<IntOffset>(PushDurationMs, easing = EmphasizedDecelerate)
            ContentTransform(
                targetContentEnter = slideInHorizontally(slideSpec) { it },
                initialContentExit = slideOutHorizontally(slideSpec) { -(it * 0.24f).toInt() },
                targetContentZIndex = maxOf(1f, targetDepth.toFloat()),
                sizeTransform = null,
            )
        } else {
            val slideSpec = tween<IntOffset>(PopDurationMs, easing = EmphasizedDecelerate)
            ContentTransform(
                targetContentEnter = slideInHorizontally(slideSpec) { -(it * 0.24f).toInt() },
                initialContentExit = slideOutHorizontally(slideSpec) { it },
                targetContentZIndex = if (targetDepth <= 0) -1f else targetDepth.toFloat(),
                sizeTransform = null,
            )
        }
    }

    /** Directional opaque slide for switching between peer requests (direction > 0 = next, < 0 = prev). */
    fun peerSwitchTransition(direction: Int, reduceMotion: Boolean): ContentTransform {
        if (reduceMotion || direction == 0) {
            return ContentTransform(fadeIn(tween(140)), fadeOut(tween(100)), sizeTransform = null)
        }
        val sign = if (direction > 0) 1 else -1
        val slideSpec = tween<IntOffset>(PeerSwitchDurationMs, easing = EmphasizedDecelerate)
        return ContentTransform(
            targetContentEnter = slideInHorizontally(slideSpec) { sign * it },
            initialContentExit = slideOutHorizontally(slideSpec) { -sign * (it * 0.26f).toInt() },
            targetContentZIndex = 1f,
            sizeTransform = null,
        )
    }
}

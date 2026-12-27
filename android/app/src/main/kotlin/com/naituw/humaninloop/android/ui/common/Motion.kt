package com.naituw.humaninloop.android.ui.common

import android.animation.ValueAnimator
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize

/**
 * Shared AskHuman motion tokens: silky Material 3 Emphasized / iOS-inspired push-pop transitions
 * that honor system reduced-motion settings cleanly.
 */
object AskHumanMotion {
    val EmphasizedDecelerate = CubicBezierEasing(0.05f, 0.7f, 0.1f, 1.0f)
    val EmphasizedAccelerate = CubicBezierEasing(0.3f, 0.0f, 0.8f, 0.15f)
    val StandardEasing = CubicBezierEasing(0.2f, 0.0f, 0.0f, 1.0f)

    const val PushDurationMs = 300
    const val PopDurationMs = 260
    const val PeerSwitchDurationMs = 240
    const val TabFadeDurationMs = 150
    const val BarDurationMs = 220
    const val WebRevealFadeMs = 120

    @Composable
    fun reduceMotion(): Boolean = remember { !ValueAnimator.areAnimatorsEnabled() }

    /** Quick, calm crossfade for top-level tab switches. */
    fun tabTransition(reduceMotion: Boolean): ContentTransform {
        if (reduceMotion) return EnterTransition.None togetherWith ExitTransition.None
        return fadeIn(tween(TabFadeDurationMs, easing = FastOutSlowInEasing)) togetherWith
            fadeOut(tween(TabFadeDurationMs - 30, easing = FastOutSlowInEasing))
    }

    /**
     * Native-feeling push/pop horizontal slide with subtle outgoing parallax (-22%),
     * matching iOS NavigationStack and Material 3 predictive back depth.
     */
    fun pushPopTransition(forward: Boolean, reduceMotion: Boolean): ContentTransform {
        if (reduceMotion) {
            return fadeIn(tween(140)) togetherWith fadeOut(tween(120))
        }
        return if (forward) {
            val slideSpec = tween<IntOffset>(PushDurationMs, easing = EmphasizedDecelerate)
            (slideInHorizontally(slideSpec) { it } + fadeIn(tween(180, easing = FastOutSlowInEasing)))
                .togetherWith(
                    slideOutHorizontally(slideSpec) { -(it * 0.22f).toInt() } +
                        fadeOut(tween(200, easing = FastOutSlowInEasing)),
                ).apply { targetContentZIndex = 1f }
        } else {
            val slideSpec = tween<IntOffset>(PopDurationMs, easing = EmphasizedDecelerate)
            (slideInHorizontally(slideSpec) { -(it * 0.22f).toInt() } +
                fadeIn(tween(180, easing = FastOutSlowInEasing)))
                .togetherWith(
                    slideOutHorizontally(slideSpec) { it } +
                        fadeOut(tween(180, easing = FastOutSlowInEasing)),
                ).apply { targetContentZIndex = 0f }
        }
    }

    /** Directional slide for switching between peer requests (direction > 0 = next, < 0 = prev). */
    fun peerSwitchTransition(direction: Int, reduceMotion: Boolean): ContentTransform {
        if (reduceMotion || direction == 0) {
            return fadeIn(tween(160)) togetherWith fadeOut(tween(120))
        }
        val sign = if (direction > 0) 1 else -1
        val slideSpec = tween<IntOffset>(PeerSwitchDurationMs, easing = EmphasizedDecelerate)
        return (slideInHorizontally(slideSpec) { sign * it } + fadeIn(tween(160)))
            .togetherWith(
                slideOutHorizontally(slideSpec) { -sign * (it * 0.28f).toInt() } + fadeOut(tween(160)),
            )
    }

    fun bottomBarEnter(reduceMotion: Boolean): EnterTransition {
        if (reduceMotion) return fadeIn(tween(120))
        return slideInVertically(tween<IntOffset>(BarDurationMs, easing = EmphasizedDecelerate)) { it } +
            expandVertically(tween<IntSize>(BarDurationMs, easing = EmphasizedDecelerate)) +
            fadeIn(tween(160))
    }

    fun bottomBarExit(reduceMotion: Boolean): ExitTransition {
        if (reduceMotion) return fadeOut(tween(100))
        return slideOutVertically(tween<IntOffset>(BarDurationMs - 30, easing = EmphasizedAccelerate)) { it } +
            shrinkVertically(tween<IntSize>(BarDurationMs - 30, easing = EmphasizedAccelerate)) +
            fadeOut(tween(120))
    }
}

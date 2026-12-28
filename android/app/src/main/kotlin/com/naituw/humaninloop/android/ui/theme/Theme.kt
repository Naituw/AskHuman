package com.naituw.humaninloop.android.ui.theme

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.colorspace.ColorSpaces
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt

// Semantic status and brand colors harmonized for Material 3 Expressive light and dark surfaces (>= 4.5:1 text contrast).
object AskHumanColors {
    val AttentionOrange = Color(0xFFB45309)
    val AttentionOrangeDark = Color(0xFFFBBF24)
    val SuccessGreen = Color(0xFF166534)
    val SuccessGreenDark = Color(0xFF4ADE80)
    val DangerRed = Color(0xFFC81E2B)
    val AccentBlue = Color(0xFF1D68D8)
    val AwayIndigo = Color(0xFF5B5FC7)
    val MutedSlate = Color(0xFF525E70)

    // Cross-platform note (teal) and away-report (amber) theme colors aligned with Desktop & iOS.
    val NoteTintLight = Color(0xFF2FA8BF)
    val NoteTintDark = Color(0xFF4CC3D9)
    val NoteInkLight = Color(0xFF146375)
    val NoteInkDark = Color(0xFF6FD2E4)

    val AwayTintLight = Color(0xFFE8912D)
    val AwayTintDark = Color(0xFFF2A74A)
    val AwayInkLight = Color(0xFF9E5306)
    val AwayInkDark = Color(0xFFF7C27A)

    fun attentionForeground(dark: Boolean): Color = if (dark) AttentionOrangeDark else AttentionOrange
    fun successForeground(dark: Boolean): Color = if (dark) SuccessGreenDark else SuccessGreen

    fun notePalette(awayReport: Boolean, dark: Boolean): NotePalette = when {
        awayReport && dark -> NotePalette(AwayTintDark, AwayInkDark, dark = true, awayReport = true)
        awayReport -> NotePalette(AwayTintLight, AwayInkLight, dark = false, awayReport = true)
        dark -> NotePalette(NoteTintDark, NoteInkDark, dark = true, awayReport = false)
        else -> NotePalette(NoteTintLight, NoteInkLight, dark = false, awayReport = false)
    }

    @Composable
    fun notePalette(awayReport: Boolean): NotePalette = notePalette(awayReport, LocalAskHumanDarkTheme.current)
}

@Immutable
data class NotePalette(
    val tint: Color,
    val ink: Color,
    val dark: Boolean,
    val awayReport: Boolean,
) {
    // Away reports carry a slightly stronger wash than progress notes so they stand out in a group.
    val cardFillAlpha: Float get() = when {
        awayReport && dark -> 0.12f
        awayReport -> 0.10f
        dark -> 0.10f
        else -> 0.09f
    }
    val cardBorderAlpha: Float get() = when {
        awayReport && dark -> 0.38f
        awayReport -> 0.36f
        dark -> 0.32f
        else -> 0.28f
    }
    val badgeFillAlpha: Float get() = if (dark) 0.16f else 0.13f
    val badgeBorderAlpha: Float get() = 0.38f
    val buttonFillAlpha: Float get() = if (dark) 0.18f else 0.15f
    val buttonBorderAlpha: Float get() = 0.40f
    val swipeFillAlpha: Float get() = if (dark) 0.24f else 0.18f

    fun cardBackground(base: Color): Color = tint.copy(alpha = cardFillAlpha).compositeOver(base)
    fun cardBorder(): Color = tint.copy(alpha = cardBorderAlpha)
    fun badgeBackground(): Color = tint.copy(alpha = badgeFillAlpha)
    fun badgeSurface(base: Color): Color = tint.copy(alpha = badgeFillAlpha).compositeOver(base)
    fun badgeBorder(): Color = tint.copy(alpha = badgeBorderAlpha)
    fun buttonBackground(base: Color): Color = tint.copy(alpha = buttonFillAlpha).compositeOver(base)
    fun buttonBorder(): Color = tint.copy(alpha = buttonBorderAlpha)
    fun swipeBackground(base: Color): Color = tint.copy(alpha = swipeFillAlpha).compositeOver(base)
}

internal val LocalAskHumanDarkTheme = staticCompositionLocalOf { false }

/** Backing card color under transparent WebMarkdownView so sticky tables and HTML sandboxes blend cleanly. */
internal val LocalMessageSurfaceColor = compositionLocalOf<Color?> { null }

internal fun Color.toCssRgb(): String {
    val srgb = convert(ColorSpaces.Srgb)
    val r = (srgb.red * 255f).roundToInt().coerceIn(0, 255)
    val g = (srgb.green * 255f).roundToInt().coerceIn(0, 255)
    val b = (srgb.blue * 255f).roundToInt().coerceIn(0, 255)
    return "rgb($r, $g, $b)"
}

// Calm grouped surface hierarchy aligned with iOS light/dark contrast and OLED readability.
private val LightColorScheme = lightColorScheme(
    primary = Color(0xFF0A66D6),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFDCEAFF),
    onPrimaryContainer = Color(0xFF072B61),
    secondary = Color(0xFF526071),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFE5EAF2),
    onSecondaryContainer = Color(0xFF14243A),
    tertiary = Color(0xFF5B5FC7),
    onTertiary = Color(0xFFFFFFFF),
    tertiaryContainer = Color(0xFFE6E7FF),
    onTertiaryContainer = Color(0xFF1B1E6E),
    background = Color(0xFFF2F2F7),
    onBackground = Color(0xFF111318),
    surface = Color(0xFFF2F2F7),
    onSurface = Color(0xFF111318),
    surfaceVariant = Color(0xFFE5E5EA),
    onSurfaceVariant = Color(0xFF636366),
    surfaceContainerLowest = Color(0xFFFFFFFF),
    surfaceContainerLow = Color(0xFFF7F7FA),
    surfaceContainer = Color(0xFFECECF1),
    surfaceContainerHigh = Color(0xFFE5E5EA),
    surfaceContainerHighest = Color(0xFFDCDCE2),
    outline = Color(0xFFC5C5CA),
    outlineVariant = Color(0xFFD8D8DD),
    error = Color(0xFFD92D3A),
    onError = Color(0xFFFFFFFF),
    errorContainer = Color(0xFFFFE4E6),
    onErrorContainer = Color(0xFF7A0D18),
)

private val DarkColorScheme = darkColorScheme(
    primary = Color(0xFF66A6FF),
    onPrimary = Color(0xFF002A5C),
    primaryContainer = Color(0xFF143566),
    onPrimaryContainer = Color(0xFFDCEAFF),
    secondary = Color(0xFFB3C0D1),
    onSecondary = Color(0xFF1F2B3B),
    secondaryContainer = Color(0xFF242830),
    onSecondaryContainer = Color(0xFFE2E8F2),
    tertiary = Color(0xFFC1C3FF),
    onTertiary = Color(0xFF22257A),
    tertiaryContainer = Color(0xFF2B2E68),
    onTertiaryContainer = Color(0xFFE6E7FF),
    background = Color(0xFF090A0D),
    onBackground = Color(0xFFF2F2F7),
    surface = Color(0xFF090A0D),
    onSurface = Color(0xFFF2F2F7),
    surfaceVariant = Color(0xFF24252B),
    onSurfaceVariant = Color(0xFF98989F),
    surfaceContainerLowest = Color(0xFF16171C),
    surfaceContainerLow = Color(0xFF111216),
    surfaceContainer = Color(0xFF1C1D23),
    surfaceContainerHigh = Color(0xFF25262E),
    surfaceContainerHighest = Color(0xFF30323C),
    outline = Color(0xFF454652),
    outlineVariant = Color(0xFF2C2D36),
    error = Color(0xFFFF6B73),
    onError = Color(0xFF680010),
    errorContainer = Color(0xFF5A1620),
    onErrorContainer = Color(0xFFFFDAD9),
)

private val AskHumanShapes = Shapes(
    extraSmall = RoundedCornerShape(8.dp),
    small = RoundedCornerShape(12.dp),
    medium = RoundedCornerShape(16.dp),
    large = RoundedCornerShape(20.dp),
    extraLarge = RoundedCornerShape(28.dp),
)

private val AskHumanTypography = Typography(
    headlineSmall = TextStyle(
        fontSize = 26.sp,
        lineHeight = 32.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.3).sp,
    ),
    titleLarge = TextStyle(
        fontSize = 20.sp,
        lineHeight = 26.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.15).sp,
    ),
    titleMedium = TextStyle(
        fontSize = 16.sp,
        lineHeight = 22.sp,
        fontWeight = FontWeight.SemiBold,
    ),
    titleSmall = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.SemiBold,
    ),
    bodyLarge = TextStyle(
        fontSize = 15.sp,
        lineHeight = 22.sp,
        fontWeight = FontWeight.Normal,
    ),
    bodyMedium = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.Normal,
    ),
    bodySmall = TextStyle(
        fontSize = 12.sp,
        lineHeight = 17.sp,
        fontWeight = FontWeight.Normal,
    ),
    labelLarge = TextStyle(
        fontSize = 14.sp,
        lineHeight = 18.sp,
        fontWeight = FontWeight.Medium,
    ),
    labelMedium = TextStyle(
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Medium,
    ),
    labelSmall = TextStyle(
        fontSize = 11.sp,
        lineHeight = 14.sp,
        fontWeight = FontWeight.Medium,
        fontFamily = FontFamily.Default,
    ),
)

@Composable
fun AskHumanTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    dynamicColor: Boolean = false,
    content: @Composable () -> Unit,
) {
    val colorScheme = when {
        dynamicColor && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S -> {
            val context = LocalContext.current
            if (darkTheme) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
        }
        darkTheme -> DarkColorScheme
        else -> LightColorScheme
    }

    CompositionLocalProvider(LocalAskHumanDarkTheme provides darkTheme) {
        MaterialTheme(
            colorScheme = colorScheme,
            typography = AskHumanTypography,
            shapes = AskHumanShapes,
            content = content,
        )
    }
}

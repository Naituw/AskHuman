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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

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

    fun attentionForeground(dark: Boolean): Color = if (dark) AttentionOrangeDark else AttentionOrange
    fun successForeground(dark: Boolean): Color = if (dark) SuccessGreenDark else SuccessGreen
}

// Curated Material 3 Expressive tonal hierarchy: soft tinted canvas + borderless elevated container tiers.
private val LightColorScheme = lightColorScheme(
    primary = Color(0xFF1D68D8),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFDCEAFF),
    onPrimaryContainer = Color(0xFF072B61),
    secondary = Color(0xFF4A5D78),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFE1E8F4),
    onSecondaryContainer = Color(0xFF14243A),
    tertiary = Color(0xFF5B5FC7),
    onTertiary = Color(0xFFFFFFFF),
    tertiaryContainer = Color(0xFFE6E7FF),
    onTertiaryContainer = Color(0xFF1B1E6E),
    background = Color(0xFFF2F4F8),
    onBackground = Color(0xFF131820),
    surface = Color(0xFFF2F4F8),
    onSurface = Color(0xFF131820),
    surfaceVariant = Color(0xFFE5EAF2),
    onSurfaceVariant = Color(0xFF525E70),
    surfaceContainerLowest = Color(0xFFFFFFFF),
    surfaceContainerLow = Color(0xFFF7F9FC),
    surfaceContainer = Color(0xFFECEFF6),
    surfaceContainerHigh = Color(0xFFE4E9F2),
    surfaceContainerHighest = Color(0xFFDCE2EE),
    outline = Color(0xFFB8C2D2),
    outlineVariant = Color(0xFFD9E0EB),
    error = Color(0xFFD92D3A),
    onError = Color(0xFFFFFFFF),
    errorContainer = Color(0xFFFFE4E6),
    onErrorContainer = Color(0xFF7A0D18),
)

private val DarkColorScheme = darkColorScheme(
    primary = Color(0xFF8AB8FF),
    onPrimary = Color(0xFF002E69),
    primaryContainer = Color(0xFF153B74),
    onPrimaryContainer = Color(0xFFDCEAFF),
    secondary = Color(0xFFB6C6DD),
    onSecondary = Color(0xFF203044),
    secondaryContainer = Color(0xFF233044),
    onSecondaryContainer = Color(0xFFDCE6F7),
    tertiary = Color(0xFFC1C3FF),
    onTertiary = Color(0xFF22257A),
    tertiaryContainer = Color(0xFF2D317A),
    onTertiaryContainer = Color(0xFFE6E7FF),
    background = Color(0xFF0E1117),
    onBackground = Color(0xFFE8EDF5),
    surface = Color(0xFF0E1117),
    onSurface = Color(0xFFE8EDF5),
    surfaceVariant = Color(0xFF1E2531),
    onSurfaceVariant = Color(0xFF9BA7BA),
    surfaceContainerLowest = Color(0xFF161B24),
    surfaceContainerLow = Color(0xFF131820),
    surfaceContainer = Color(0xFF1B212C),
    surfaceContainerHigh = Color(0xFF232B38),
    surfaceContainerHighest = Color(0xFF2C3545),
    outline = Color(0xFF424E63),
    outlineVariant = Color(0xFF273040),
    error = Color(0xFFFF8A90),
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

    MaterialTheme(
        colorScheme = colorScheme,
        typography = AskHumanTypography,
        shapes = AskHumanShapes,
        content = content,
    )
}

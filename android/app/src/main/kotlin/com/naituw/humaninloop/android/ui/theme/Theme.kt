package com.naituw.humaninloop.android.ui.theme

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.unit.sp

// Semantic colors aligned with AskHuman desktop and iOS attention/status hierarchy.
object AskHumanColors {
    val AttentionOrange = Color(0xFFD97706)
    val SuccessGreen = Color(0xFF2A8549)
    val DangerRed = Color(0xFFDD313D)
    val AccentBlue = Color(0xFF1E75D8)
    val AwayIndigo = Color(0xFF5B5FC7)
    val MutedSlate = Color(0xFF6A7787)
}

private val LightColorScheme = lightColorScheme(
    primary = Color(0xFF1E75D8),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFD9E9FF),
    onPrimaryContainer = Color(0xFF002045),
    secondary = Color(0xFF4E5E73),
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFD8E4F3),
    onSecondaryContainer = Color(0xFF132234),
    tertiary = Color(0xFF5B5FC7),
    onTertiary = Color.White,
    background = Color(0xFFF7F8FA),
    onBackground = Color(0xFF181C22),
    surface = Color(0xFFFFFFFF),
    onSurface = Color(0xFF181C22),
    surfaceVariant = Color(0xFFECEFF4),
    onSurfaceVariant = Color(0xFF4A5564),
    outline = Color(0xFFD0D7E2),
    error = Color(0xFFDD313D),
    onError = Color.White,
)

private val DarkColorScheme = darkColorScheme(
    primary = Color(0xFF8EC0FF),
    onPrimary = Color(0xFF003166),
    primaryContainer = Color(0xFF0C488D),
    onPrimaryContainer = Color(0xFFD9E9FF),
    secondary = Color(0xFFB7C7DC),
    onSecondary = Color(0xFF233245),
    secondaryContainer = Color(0xFF39485C),
    onSecondaryContainer = Color(0xFFD8E4F3),
    tertiary = Color(0xFFBDC0FF),
    onTertiary = Color(0xFF21247A),
    background = Color(0xFF111418),
    onBackground = Color(0xFFE6EBF2),
    surface = Color(0xFF181C22),
    onSurface = Color(0xFFE6EBF2),
    surfaceVariant = Color(0xFF232933),
    onSurfaceVariant = Color(0xFFA7B2C2),
    outline = Color(0xFF374150),
    error = Color(0xFFFF898E),
    onError = Color(0xFF680010),
)

private val AskHumanTypography = Typography(
    titleLarge = TextStyle(fontSize = 20.sp, lineHeight = 26.sp, fontWeight = FontWeight.SemiBold),
    titleMedium = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.SemiBold),
    titleSmall = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium),
    bodyLarge = TextStyle(fontSize = 15.sp, lineHeight = 22.sp, fontWeight = FontWeight.Normal),
    bodyMedium = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Normal),
    bodySmall = TextStyle(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Normal),
    labelLarge = TextStyle(fontSize = 14.sp, lineHeight = 18.sp, fontWeight = FontWeight.Medium),
    labelMedium = TextStyle(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium),
    labelSmall = TextStyle(fontSize = 11.sp, lineHeight = 14.sp, fontWeight = FontWeight.Medium, fontFamily = FontFamily.Default),
)

@Composable
fun AskHumanTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    dynamicColor: Boolean = true,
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
        content = content,
    )
}

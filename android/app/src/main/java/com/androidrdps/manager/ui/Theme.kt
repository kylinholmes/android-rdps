package com.androidrdps.manager.ui

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext

private val FallbackLightColors = lightColorScheme(
    primary = Color(0xFF2B5CE6),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFDCE4FF),
    onPrimaryContainer = Color(0xFF001849),
    secondary = Color(0xFF535E78),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFD7E2FF),
    onSecondaryContainer = Color(0xFF101B32),
    tertiary = Color(0xFF0F766E),
    onTertiary = Color(0xFFFFFFFF),
    tertiaryContainer = Color(0xFFCCFBF1),
    onTertiaryContainer = Color(0xFF042F2E),
    error = Color(0xFFBA1A1A),
    onError = Color(0xFFFFFFFF),
    errorContainer = Color(0xFFFFDAD6),
    onErrorContainer = Color(0xFF410002),
    background = Color(0xFFF3F5FA),
    onBackground = Color(0xFF181C23),
    surface = Color(0xFFF3F5FA),
    onSurface = Color(0xFF181C23),
    surfaceBright = Color(0xFFFFFFFF),
    surfaceContainer = Color(0xFFF0F2F8),
    surfaceContainerLow = Color(0xFFF6F8FC),
    surfaceContainerHigh = Color(0xFFE7EAF2),
    surfaceVariant = Color(0xFFE1E5F0),
    onSurfaceVariant = Color(0xFF454C5C),
    outline = Color(0xFF757C8D),
    outlineVariant = Color(0xFFC8CDD9),
)

private val FallbackDarkColors = darkColorScheme(
    primary = Color(0xFFB4C5FF),
    onPrimary = Color(0xFF002A78),
    primaryContainer = Color(0xFF1340B8),
    onPrimaryContainer = Color(0xFFDCE4FF),
    secondary = Color(0xFFBBC6E4),
    onSecondary = Color(0xFF253048),
    secondaryContainer = Color(0xFF3B465F),
    onSecondaryContainer = Color(0xFFD7E2FF),
    tertiary = Color(0xFF5EEAD4),
    onTertiary = Color(0xFF003733),
    tertiaryContainer = Color(0xFF0F524C),
    onTertiaryContainer = Color(0xFFCCFBF1),
    error = Color(0xFFFFB4AB),
    onError = Color(0xFF690005),
    errorContainer = Color(0xFF93000A),
    onErrorContainer = Color(0xFFFFDAD6),
    background = Color(0xFF10131A),
    onBackground = Color(0xFFE3E7F0),
    surface = Color(0xFF10131A),
    onSurface = Color(0xFFE3E7F0),
    surfaceBright = Color(0xFF1C2029),
    surfaceContainer = Color(0xFF12151D),
    surfaceContainerLow = Color(0xFF161A23),
    surfaceContainerHigh = Color(0xFF232834),
    surfaceVariant = Color(0xFF2B313F),
    onSurfaceVariant = Color(0xFFC2C7D6),
    outline = Color(0xFF8C91A1),
    outlineVariant = Color(0xFF3E4454),
)

@Composable
fun RdpsExpressiveTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    val context = LocalContext.current
    val scheme = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        if (darkTheme) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
    } else {
        if (darkTheme) FallbackDarkColors else FallbackLightColors
    }
    MaterialTheme(
        colorScheme = scheme,
        content = content,
    )
}

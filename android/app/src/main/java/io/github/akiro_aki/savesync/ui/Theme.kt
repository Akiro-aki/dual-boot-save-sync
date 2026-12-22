package io.github.akiro_aki.savesync.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

/** The desktop app's calm dark theme (crates/gui/src/theme.rs), as Material colours. */
object Palette {
    val Bg = Color(0xFF121418)
    val Panel = Color(0xFF171A20)
    val Card = Color(0xFF1E222A)
    val CardHi = Color(0xFF242933)
    val Stroke = Color(0xFF2B313C)
    val Text = Color(0xFFD9DFEA)
    val Weak = Color(0xFF8B94A7)
    val Accent = Color(0xFF6EA8FE)
    val Ok = Color(0xFF5CC98A)
    val Warn = Color(0xFFE6B450)
    val Err = Color(0xFFF2777A)
}

private val scheme = darkColorScheme(
    primary = Palette.Accent,
    onPrimary = Color(0xFF0B1730),
    primaryContainer = Color(0xFF26344F),
    onPrimaryContainer = Palette.Text,
    secondary = Palette.Ok,
    onSecondary = Color(0xFF0B2416),
    background = Palette.Bg,
    onBackground = Palette.Text,
    surface = Palette.Bg,
    onSurface = Palette.Text,
    surfaceVariant = Palette.Card,
    onSurfaceVariant = Palette.Weak,
    surfaceContainer = Palette.Card,
    surfaceContainerHigh = Palette.CardHi,
    surfaceContainerHighest = Palette.CardHi,
    surfaceContainerLow = Palette.Panel,
    outline = Palette.Stroke,
    outlineVariant = Palette.Stroke,
    error = Palette.Err,
    onError = Color(0xFF3A0B0C),
)

@Composable
fun SaveSyncTheme(content: @Composable () -> Unit) = MaterialTheme(colorScheme = scheme, content = content)

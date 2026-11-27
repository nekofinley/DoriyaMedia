package com.doriyamedia.feature.library.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.Typography
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

object Palette {
  val Bg0 = Color(0xFF07080B)
  val Bg1 = Color(0xFF0C0E12)
  val Bg2 = Color(0xFF12151B)
  val Bg3 = Color(0xFF191D24)
  val Line1 = Color(0x12FFFFFF)
  val Line2 = Color(0x1FFFFFFF)
  val Text1 = Color(0xFFF4F6F8)
  val Text2 = Color(0xFFC3C9D4)
  val Text3 = Color(0xFF8B93A1)
  val Brand = Color(0xFFF0A92E)
  val BrandInk = Color(0xFF1A1204)
  val Danger = Color(0xFFFF6B6B)
  val Ok = Color(0xFF4ADE80)
  val Warn = Color(0xFFFBBF24)
}

private val DarkColors = darkColorScheme(
  primary = Palette.Brand,
  onPrimary = Palette.BrandInk,
  primaryContainer = Palette.Brand,
  onPrimaryContainer = Palette.BrandInk,
  secondary = Palette.Text2,
  background = Palette.Bg0,
  onBackground = Palette.Text1,
  surface = Palette.Bg1,
  onSurface = Palette.Text1,
  surfaceVariant = Palette.Bg2,
  onSurfaceVariant = Palette.Text2,
  outline = Palette.Line2,
  error = Palette.Danger,
)

private val AppTypography = Typography(
  displaySmall = TextStyle(
    fontSize = 28.sp,
    lineHeight = 34.sp,
    fontWeight = FontWeight.SemiBold,
    letterSpacing = (-0.4).sp,
  ),
  headlineSmall = TextStyle(
    fontSize = 22.sp,
    lineHeight = 28.sp,
    fontWeight = FontWeight.SemiBold,
    letterSpacing = (-0.2).sp,
  ),
  titleMedium = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.Medium),
  bodyMedium = TextStyle(fontSize = 14.sp, lineHeight = 20.sp),
  bodySmall = TextStyle(fontSize = 12.sp, lineHeight = 16.sp),
  labelMedium = TextStyle(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium),
)

@Composable
fun DoriyaTheme(content: @Composable () -> Unit) {
  // The native client is intentionally dark in both system modes: it is a
  // cinema surface, and mixed-theme screenshots are not part of the contract.
  @Suppress("UNUSED_EXPRESSION")
  isSystemInDarkTheme()
  MaterialTheme(colorScheme = DarkColors, typography = AppTypography, content = content)
}

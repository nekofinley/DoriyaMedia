package com.doriyamedia.app

import android.Manifest
import android.app.PictureInPictureParams
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Rect
import android.os.Build
import android.os.Bundle
import android.util.Rational
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.mutableStateOf
import androidx.core.content.ContextCompat
import com.doriyamedia.feature.library.ui.DoriyaTheme

class MainActivity : ComponentActivity() {
  private val pictureInPictureMode = mutableStateOf(false)

  private val notificationPermission =
    registerForActivityResult(ActivityResultContracts.RequestPermission()) {}

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    requestNotificationPermission()
    enableEdgeToEdge()
    val app = application as DoriyaApp
    setContent {
      DoriyaTheme {
        DoriyaNavHost(
          app = app,
          openBrowser = { url -> CustomTabLauncher.open(this, url) },
          onEnterPictureInPicture =
            if (supportsPictureInPicture()) ::enterPlaybackPictureInPicture else null,
          pictureInPicture = pictureInPictureMode.value,
          finish = { finish() },
        )
      }
    }
  }

  override fun onPictureInPictureModeChanged(
    isInPictureInPictureMode: Boolean,
    newConfig: Configuration,
  ) {
    super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig)
    pictureInPictureMode.value = isInPictureInPictureMode
  }

  private fun requestNotificationPermission() {
    if (
      Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
        ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) !=
          PackageManager.PERMISSION_GRANTED
    ) {
      notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
    }
  }

  private fun supportsPictureInPicture(): Boolean =
    packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)

  private fun enterPlaybackPictureInPicture(): Boolean {
    if (!supportsPictureInPicture()) return false
    val sourceRect = Rect()
    window.decorView.getGlobalVisibleRect(sourceRect)
    val builder =
      PictureInPictureParams.Builder()
        .setAspectRatio(Rational(16, 9))
        .setSourceRectHint(sourceRect)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
      builder.setAutoEnterEnabled(false)
    }
    val params = builder.build()
    setPictureInPictureParams(params)
    return enterPictureInPictureMode(params)
  }
}


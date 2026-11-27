package com.doriyamedia.app

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import com.doriyamedia.feature.library.ui.DoriyaTheme

class MainActivity : ComponentActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    enableEdgeToEdge()
    val app = application as DoriyaApp
    setContent {
      DoriyaTheme {
        DoriyaNavHost(
          app = app,
          openBrowser = { url -> CustomTabLauncher.open(this, url) },
          finish = { finish() },
        )
      }
    }
  }
}


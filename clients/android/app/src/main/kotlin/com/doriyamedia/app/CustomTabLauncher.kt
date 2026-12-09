package com.doriyamedia.app

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import androidx.browser.customtabs.CustomTabsIntent
import androidx.core.net.toUri

/**
 * Opens the device-authorization page in a Chrome Custom Tab. Only http/https
 * URLs with a host and no credentials are accepted; the caller has already
 * validated that the URL matches the short user code.
 */
object CustomTabLauncher {
  fun open(context: Context, rawUrl: String) {
    if (!isAllowed(rawUrl)) return
    val uri = rawUrl.toUri()
    try {
      CustomTabsIntent.Builder()
        .setShowTitle(true)
        .build()
        .launchUrl(context, uri)
    } catch (error: ActivityNotFoundException) {
      // No Custom Tabs provider: fall back to the system browser, still with
      // the already-validated URL only.
      context.startActivity(
        Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
      )
    }
  }

  fun isAllowed(rawUrl: String): Boolean {
    val uri = runCatching { rawUrl.toUri() }.getOrNull() ?: return false
    val scheme = uri.scheme?.lowercase() ?: return false
    if (scheme != "https" && scheme != "http") return false
    if (uri.host.isNullOrEmpty()) return false
    if (uri.userInfo != null || uri.fragment != null) return false
    return true
  }
}

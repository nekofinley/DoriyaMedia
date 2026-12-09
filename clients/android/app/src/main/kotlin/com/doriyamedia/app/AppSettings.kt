package com.doriyamedia.app

import android.content.Context
import android.content.SharedPreferences
import androidx.core.content.edit

/**
 * Non-secret preferences only: the server base URL and whether the user has
 * completed onboarding. Tokens live in the encrypted session file.
 */
class AppSettings(context: Context) {
  private val prefs: SharedPreferences =
    context.getSharedPreferences("doriya.settings", Context.MODE_PRIVATE)

  var serverBaseUrl: String?
    get() = prefs.getString(KEY_SERVER, null)
    set(value) {
      prefs.edit {
        if (value == null) remove(KEY_SERVER) else putString(KEY_SERVER, value)
      }
    }

  var lastServerProbeOk: Boolean
    get() = prefs.getBoolean(KEY_PROBE_OK, false)
    set(value) {
      prefs.edit { putBoolean(KEY_PROBE_OK, value) }
    }

  private companion object {
    const val KEY_SERVER = "server_base_url"
    const val KEY_PROBE_OK = "server_probe_ok"
  }
}

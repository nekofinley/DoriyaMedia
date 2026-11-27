package com.doriyamedia.feature.player

/**
 * PlaybackService is exported so Bluetooth, Android Auto and the system media
 * UI can control playback. MediaSession callbacks still reject unrelated
 * third-party controllers instead of exposing transport controls to every
 * installed app.
 */
object MediaControllerPolicy {
  private val SYSTEM_CONTROLLER_PACKAGES =
    setOf(
      "com.android.systemui",
      "com.android.bluetooth",
      "com.google.android.projection.gearhead",
    )

  fun allows(
    packageName: String?,
    uid: Int,
    ownUid: Int,
    ownPackageName: String,
    isTrusted: Boolean,
  ): Boolean {
    if (uid == ownUid) return true
    if (packageName == ownPackageName) return true
    if (isTrusted) return true
    return packageName in SYSTEM_CONTROLLER_PACKAGES
  }
}

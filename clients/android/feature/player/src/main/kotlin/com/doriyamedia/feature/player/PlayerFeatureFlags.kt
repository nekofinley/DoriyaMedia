package com.doriyamedia.feature.player

import com.doriyamedia.core.network.PlaybackTransportKind

/**
 * Server-controlled playback switches. A missing flag is treated as enabled so
 * historical servers that predate the Android native player do not silently
 * break playback. An explicit false is always fail-closed.
 */
data class PlayerFeatureFlags(
  val nativePlayerEnabled: Boolean = true,
  val directHttpEnabled: Boolean = true,
  val serverProxyEnabled: Boolean = true,
  val serverHlsEnabled: Boolean = true,
) {
  fun allows(kind: PlaybackTransportKind): Boolean =
    when (kind) {
      PlaybackTransportKind.DIRECT_HTTP -> nativePlayerEnabled && directHttpEnabled
      PlaybackTransportKind.SERVER_PROXY -> nativePlayerEnabled && serverProxyEnabled
      PlaybackTransportKind.SERVER_HLS -> nativePlayerEnabled && serverHlsEnabled
      PlaybackTransportKind.DIRECT_DASH -> false
    }

  fun allowedTransports(): List<PlaybackTransportKind> =
    PlaybackTransportKind.SUPPORTED.filter(::allows)

  companion object {
    fun from(features: Map<String, Boolean>): PlayerFeatureFlags =
      PlayerFeatureFlags(
        nativePlayerEnabled = features["native_player_enabled"] ?: true,
        directHttpEnabled = features["direct_http_enabled"] ?: true,
        serverProxyEnabled = features["server_proxy_v1_enabled"] ?: true,
        serverHlsEnabled = features["server_hls_v1_enabled"] ?: true,
      )
  }
}

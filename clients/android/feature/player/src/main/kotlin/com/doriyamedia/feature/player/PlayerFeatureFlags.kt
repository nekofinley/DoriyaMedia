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
  val directDashEnabled: Boolean = false,
  val serverProxyEnabled: Boolean = true,
  val serverHlsEnabled: Boolean = true,
  val libMpvFallbackEnabled: Boolean = false,
) {
  fun allows(kind: PlaybackTransportKind): Boolean =
    when (kind) {
      PlaybackTransportKind.DIRECT_HTTP -> nativePlayerEnabled && directHttpEnabled
      PlaybackTransportKind.DIRECT_DASH -> nativePlayerEnabled && directDashEnabled
      PlaybackTransportKind.SERVER_PROXY -> nativePlayerEnabled && serverProxyEnabled
      PlaybackTransportKind.SERVER_HLS -> nativePlayerEnabled && serverHlsEnabled
    }

  fun allowedTransports(): List<PlaybackTransportKind> =
    PlaybackTransportKind.ORDERED_WITH_DASH_MERGE.filter(::allows)

  fun supportsDashMerge(): Boolean = allows(PlaybackTransportKind.DIRECT_DASH)

  /**
   * No libmpv runtime is bundled in A3. Enabling the flag must not change the
   * active engine: the switch is wired for a later isolated integration and
   * always fails closed to Media3 today.
   */
  fun effectiveEngine(libMpvRuntimeAvailable: Boolean = false): PlaybackEngineDecision =
    PlaybackEngineDecision(
      engine = PlaybackEngine.MEDIA3,
      requestedLibMpv = libMpvFallbackEnabled,
      fallbackReason =
        when {
          !libMpvFallbackEnabled -> null
          !libMpvRuntimeAvailable -> "libmpv_unavailable"
          else -> "libmpv_not_integrated"
        },
    )

  companion object {
    fun from(features: Map<String, Boolean>): PlayerFeatureFlags =
      PlayerFeatureFlags(
        nativePlayerEnabled = features["native_player_enabled"] ?: true,
        directHttpEnabled = features["direct_http_enabled"] ?: true,
        directDashEnabled = features["direct_dash_enabled"] ?: false,
        serverProxyEnabled = features["server_proxy_v1_enabled"] ?: true,
        serverHlsEnabled = features["server_hls_v1_enabled"] ?: true,
        libMpvFallbackEnabled = features["libmpv_fallback_enabled"] ?: false,
      )
  }
}

enum class PlaybackEngine {
  MEDIA3,
  LIBMPV,
}

data class PlaybackEngineDecision(
  val engine: PlaybackEngine,
  val requestedLibMpv: Boolean,
  val fallbackReason: String?,
)

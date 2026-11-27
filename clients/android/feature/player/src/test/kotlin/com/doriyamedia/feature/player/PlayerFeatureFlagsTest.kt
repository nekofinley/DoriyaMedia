package com.doriyamedia.feature.player

import com.doriyamedia.core.network.PlaybackTransportKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PlayerFeatureFlagsTest {
  @Test
  fun missingServerFlagsKeepTheNativePlayerAvailable() {
    val flags = PlayerFeatureFlags.from(emptyMap())

    assertTrue(flags.nativePlayerEnabled)
    assertEquals(PlaybackTransportKind.SUPPORTED, flags.allowedTransports())
  }

  @Test
  fun nativePlayerCanBeStoppedRemotely() {
    val flags =
      PlayerFeatureFlags.from(
        mapOf(
          "native_player_enabled" to false,
          "direct_http_enabled" to true,
        ),
      )

    assertFalse(flags.nativePlayerEnabled)
    assertTrue(flags.allowedTransports().isEmpty())
    assertFalse(flags.allows(PlaybackTransportKind.DIRECT_HTTP))
  }

  @Test
  fun transportFlagsFilterTheAdvertisedPreferenceOrder() {
    val flags =
      PlayerFeatureFlags.from(
        mapOf(
          "native_player_enabled" to true,
          "direct_http_enabled" to false,
          "server_proxy_v1_enabled" to true,
          "server_hls_v1_enabled" to false,
        ),
      )

    assertEquals(listOf(PlaybackTransportKind.SERVER_PROXY), flags.allowedTransports())
    assertFalse(flags.allows(PlaybackTransportKind.SERVER_HLS))
    assertFalse(flags.allows(PlaybackTransportKind.DIRECT_DASH))
  }

  @Test
  fun directDashRequiresExplicitOptInAndPreservesFallbackOrder() {
    val disabled = PlayerFeatureFlags.from(emptyMap())
    assertFalse(disabled.supportsDashMerge())
    assertEquals(
      listOf(
        PlaybackTransportKind.DIRECT_HTTP,
        PlaybackTransportKind.SERVER_PROXY,
        PlaybackTransportKind.SERVER_HLS,
      ),
      disabled.allowedTransports(),
    )

    val enabled =
      PlayerFeatureFlags.from(
        mapOf(
          "direct_dash_enabled" to true,
          "server_hls_v1_enabled" to true,
        ),
      )
    assertTrue(enabled.supportsDashMerge())
    assertEquals(
      listOf(
        PlaybackTransportKind.DIRECT_HTTP,
        PlaybackTransportKind.DIRECT_DASH,
        PlaybackTransportKind.SERVER_PROXY,
        PlaybackTransportKind.SERVER_HLS,
      ),
      enabled.allowedTransports(),
    )
  }

  @Test
  fun libMpvSwitchFailsClosedToMedia3() {
    val disabled = PlayerFeatureFlags.from(emptyMap())
    assertEquals(PlaybackEngine.MEDIA3, disabled.effectiveEngine().engine)
    assertEquals(null, disabled.effectiveEngine().fallbackReason)

    val enabled =
      PlayerFeatureFlags.from(mapOf("libmpv_fallback_enabled" to true))
    val missingRuntime = enabled.effectiveEngine()
    assertEquals(PlaybackEngine.MEDIA3, missingRuntime.engine)
    assertTrue(missingRuntime.requestedLibMpv)
    assertEquals("libmpv_unavailable", missingRuntime.fallbackReason)

    val decision = enabled.effectiveEngine(libMpvRuntimeAvailable = true)
    assertEquals(PlaybackEngine.MEDIA3, decision.engine)
    assertTrue(decision.requestedLibMpv)
    assertEquals("libmpv_not_integrated", decision.fallbackReason)
  }
}

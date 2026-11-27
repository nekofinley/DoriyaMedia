package com.doriyamedia.core.player

import com.doriyamedia.core.network.PlaybackTransportKind

/**
 * The v1 fallback graph. direct-dash has exactly one downstream transport:
 * server-hls. It must never fall back to server-proxy.
 */
object PlaybackTransportPolicy {
  fun expectedFallback(
    issued: PlaybackTransportKind,
    remaining: List<PlaybackTransportKind>,
    allowed: List<PlaybackTransportKind>,
    serverHlsEnabled: Boolean,
  ): PlaybackTransportKind? =
    remaining.firstOrNull { candidate ->
      candidate in allowed &&
        isAllowedFallback(issued, candidate) &&
        (candidate != PlaybackTransportKind.SERVER_HLS || serverHlsEnabled)
    }

  fun isAllowedFallback(
    issued: PlaybackTransportKind,
    next: PlaybackTransportKind,
  ): Boolean =
    when (issued) {
      PlaybackTransportKind.DIRECT_HTTP ->
        next == PlaybackTransportKind.SERVER_PROXY ||
          next == PlaybackTransportKind.SERVER_HLS
      PlaybackTransportKind.DIRECT_DASH,
      PlaybackTransportKind.SERVER_PROXY,
      -> next == PlaybackTransportKind.SERVER_HLS
      PlaybackTransportKind.SERVER_HLS -> false
    }
}

package com.doriyamedia.core.player

import com.doriyamedia.core.network.PlaybackTransportKind

/**
 * Narrow boundary implemented by the ticket layer. The refresher must be
 * single-flight; this class only guarantees one attempt per transport.
 */
fun interface TicketRefresher {
  suspend fun refresh(): PlaybackTransportSpec
}

/**
 * Pure recovery policy:
 * - 403/410 asks for one fresh ticket and retries at the saved position.
 * - A different transport may be tried once after a failed direct stream.
 * - Decode/format failures never refresh the same direct bytes. Both direct
 *   transports may use server-HLS because server transcode can change the
 *   codec; they skip server-proxy because it serves the same bytes.
 * - Repeating the same transport, or falling back in a loop, is suppressed.
 */
class PlaybackRecovery(
  private val refresher: TicketRefresher,
  private val allowedTransports: List<PlaybackTransportKind> =
    PlaybackTransportKind.ORDERED_WITH_DASH_MERGE,
  private val serverHlsEnabled: Boolean = true,
) {
  private val visitedTransports = mutableSetOf<PlaybackTransportKind>()
  private val retriedTransports = mutableSetOf<PlaybackTransportKind>()
  private var terminal = false

  suspend fun onHttpFailure(
    error: Throwable?,
    positionMs: Long,
    current: PlaybackTransportSpec,
    statusCode: Int? = null,
  ): PlaybackRecoveryResult =
    onHttpStatusFailure(
      // Prefer a response code extracted from the real cause chain. A code
      // passed by the caller is only a fallback for a swallowed exception.
      statusCode = PlaybackErrorInspector.httpStatusCode(error) ?: statusCode,
      positionMs = positionMs,
      current = current,
      cause = error,
    )

  suspend fun onHttpStatusFailure(
    statusCode: Int?,
    positionMs: Long,
    current: PlaybackTransportSpec,
    cause: Throwable? = null,
  ): PlaybackRecoveryResult {
    if (terminal) {
      return PlaybackRecoveryResult.Failed(PlaybackFailureCode.RETRY_SUPPRESSED)
    }
    if (statusCode == 416) {
      terminal = true
      return PlaybackRecoveryResult.Failed(
        PlaybackFailureCode.SOURCE_SETUP_FAILED,
        cause,
      )
    }
    return when {
      statusCode in RECOVERABLE_STATUSES ->
        recover(
          positionMs = positionMs,
          current = current,
          allowSameTransport = current.kind !in retriedTransports,
        )
      statusCode != null && current.kind == PlaybackTransportKind.DIRECT_DASH ->
        recover(
          positionMs = positionMs,
          current = current,
          allowSameTransport = false,
        )
      statusCode == null && current.kind == PlaybackTransportKind.DIRECT_HTTP ->
        recover(positionMs = positionMs, current = current, allowSameTransport = false)
      else ->
        PlaybackRecoveryResult.Failed(PlaybackFailureCode.RECOVERY_EXHAUSTED, cause)
    }
  }

  suspend fun onPlaybackError(
    errorCode: Int,
    positionMs: Long,
    current: PlaybackTransportSpec,
    remainingTransports: List<PlaybackTransportKind>? = null,
  ): PlaybackRecoveryResult {
    if (terminal) {
      return PlaybackRecoveryResult.Failed(PlaybackFailureCode.RETRY_SUPPRESSED)
    }
    if (isDecodeError(errorCode)) {
      return onDecodeFailure(
        positionMs = positionMs,
        current = current,
        remainingTransports = remainingTransports,
      )
    }
    // Media3's ERROR_CODE_IO_NO_PERMISSION is not guaranteed to be HTTP 403,
    // and FILE_NOT_FOUND is not guaranteed to be HTTP 410. Callers that have
    // the underlying exception should use onHttpFailure so the exact
    // InvalidResponseCodeException.responseCode is authoritative.
    return when {
      current.kind == PlaybackTransportKind.DIRECT_HTTP &&
        current.kind !in retriedTransports &&
        isDirectTransportError(errorCode) ->
        recover(positionMs = positionMs, current = current, allowSameTransport = true)
      // A merged pair can fail while opening either stream or while
      // initialising its decoder. Windows treats any such failure as a
      // direct-dash failure; the single allowed next step is server-HLS.
      current.kind == PlaybackTransportKind.DIRECT_DASH ->
        recover(positionMs = positionMs, current = current, allowSameTransport = false)
      else -> PlaybackRecoveryResult.Failed(PlaybackFailureCode.RECOVERY_EXHAUSTED)
    }
  }

  suspend fun fallbackAfterDirectFailure(
    positionMs: Long,
    current: PlaybackTransportSpec,
  ): PlaybackRecoveryResult {
    if (terminal) {
      return PlaybackRecoveryResult.Failed(PlaybackFailureCode.RETRY_SUPPRESSED)
    }
    if (
      current.kind != PlaybackTransportKind.DIRECT_HTTP &&
        current.kind != PlaybackTransportKind.DIRECT_DASH
    ) {
      return PlaybackRecoveryResult.Failed(PlaybackFailureCode.RECOVERY_EXHAUSTED)
    }
    return recover(positionMs = positionMs, current = current, allowSameTransport = false)
  }

  /**
   * A decode/container failure proves that the bytes are unplayable by this
   * device. Refreshing a direct transport only replaces the URL, not the
   * codec, so it is skipped. Both direct transports keep only their
   * server-HLS transcode path, and never use the same-byte-stream
   * server-proxy.
   */
  suspend fun onDecodeFailure(
    positionMs: Long,
    current: PlaybackTransportSpec,
    cause: Throwable? = null,
    remainingTransports: List<PlaybackTransportKind>? = null,
  ): PlaybackRecoveryResult {
    if (terminal) {
      return PlaybackRecoveryResult.Failed(PlaybackFailureCode.RETRY_SUPPRESSED)
    }
    return when (current.kind) {
      PlaybackTransportKind.DIRECT_HTTP,
      PlaybackTransportKind.DIRECT_DASH,
      -> recoverForDecode(
        positionMs = positionMs,
        current = current,
        cause = cause,
        remainingTransports = remainingTransports,
      )
      else ->
        PlaybackRecoveryResult.Failed(
          PlaybackFailureCode.RECOVERY_EXHAUSTED,
          cause,
        )
    }
  }

  fun reset() {
    visitedTransports.clear()
    retriedTransports.clear()
    terminal = false
  }

  private suspend fun recover(
    positionMs: Long,
    current: PlaybackTransportSpec,
    allowSameTransport: Boolean,
  ): PlaybackRecoveryResult {
    if (current.kind in retriedTransports) {
      // The same transport has already consumed its one refresh. Falling back
      // again would either loop or silently evade the retry budget.
      terminal = true
      return PlaybackRecoveryResult.Failed(PlaybackFailureCode.RETRY_SUPPRESSED)
    }
    visitedTransports += current.kind

    val expectedFallback =
      PlaybackTransportPolicy.expectedFallback(
        issued = current.kind,
        remaining = remainingFor(current),
        allowed = allowedTransports,
        serverHlsEnabled = serverHlsEnabled,
      )
    val mayRetrySame =
      allowSameTransport &&
        current.kind != PlaybackTransportKind.DIRECT_DASH &&
        current.kind !in retriedTransports
    if (expectedFallback == null && !mayRetrySame) {
      terminal = true
      return PlaybackRecoveryResult.Failed(PlaybackFailureCode.FALLBACK_UNAVAILABLE)
    }

    val refreshed =
      try {
        refresher.refresh()
      } catch (failure: PlaybackException) {
        terminal = true
        return PlaybackRecoveryResult.Failed(
          PlaybackFailureCode.TICKET_REFRESH_FAILED,
          failure,
          reauthRequired = failure.reauthRequired,
          requestNewTicket = failure.requestNewTicket,
        )
      } catch (failure: Throwable) {
        terminal = true
        return PlaybackRecoveryResult.Failed(
          PlaybackFailureCode.TICKET_REFRESH_FAILED,
          failure,
        )
      }

    if (refreshed.kind == current.kind) {
      if (!mayRetrySame) {
        terminal = true
        return PlaybackRecoveryResult.Failed(PlaybackFailureCode.RETRY_SUPPRESSED)
      }
      retriedTransports += current.kind
    } else {
      if (
        expectedFallback == null ||
          refreshed.kind != expectedFallback ||
          !PlaybackTransportPolicy.isAllowedFallback(current.kind, refreshed.kind)
      ) {
        terminal = true
        return PlaybackRecoveryResult.Failed(PlaybackFailureCode.RECOVERY_EXHAUSTED)
      }
      if (refreshed.kind in visitedTransports && refreshed.kind !in retriedTransports) {
        terminal = true
        return PlaybackRecoveryResult.Failed(PlaybackFailureCode.RETRY_SUPPRESSED)
      }
      visitedTransports += refreshed.kind
    }

    try {
      refreshed.validatedForPlayer()
    } catch (_: IllegalArgumentException) {
      terminal = true
      return PlaybackRecoveryResult.Failed(PlaybackFailureCode.INVALID_SOURCE)
    }
    return PlaybackRecoveryResult.Retrying(
      transport = refreshed,
      positionMs = positionMs.coerceAtLeast(0),
      usedFallback = refreshed.kind != current.kind,
    )
  }

  private suspend fun recoverForDecode(
    positionMs: Long,
    current: PlaybackTransportSpec,
    cause: Throwable?,
    remainingTransports: List<PlaybackTransportKind>?,
  ): PlaybackRecoveryResult {
    val expectedFallback =
      decodeFallbackFor(
        current = current,
        serverHlsEnabled = serverHlsEnabled,
        remainingTransports = remainingTransports,
      )
    if (expectedFallback == null) {
      terminal = true
      return PlaybackRecoveryResult.Failed(
        PlaybackFailureCode.FALLBACK_UNAVAILABLE,
        cause,
      )
    }
    visitedTransports += current.kind
    val refreshed =
      try {
        refresher.refresh()
      } catch (failure: PlaybackException) {
        terminal = true
        return PlaybackRecoveryResult.Failed(
          PlaybackFailureCode.TICKET_REFRESH_FAILED,
          failure,
          reauthRequired = failure.reauthRequired,
          requestNewTicket = failure.requestNewTicket,
        )
      } catch (failure: Throwable) {
        terminal = true
        return PlaybackRecoveryResult.Failed(
          PlaybackFailureCode.TICKET_REFRESH_FAILED,
          failure,
        )
      }
    if (
      refreshed.kind != expectedFallback ||
        refreshed.kind == PlaybackTransportKind.SERVER_PROXY ||
        !PlaybackTransportPolicy.isAllowedFallback(current.kind, refreshed.kind)
    ) {
      terminal = true
      return PlaybackRecoveryResult.Failed(PlaybackFailureCode.RECOVERY_EXHAUSTED)
    }
    try {
      refreshed.validatedForPlayer()
    } catch (_: IllegalArgumentException) {
      terminal = true
      return PlaybackRecoveryResult.Failed(PlaybackFailureCode.INVALID_SOURCE)
    }
    return PlaybackRecoveryResult.Retrying(
      transport = refreshed,
      positionMs = positionMs.coerceAtLeast(0),
      usedFallback = true,
    )
  }

  /**
   * PlaybackRecovery cannot see the AcquiredPlayback's advertised remaining
   * list, so it uses the full graph. The refreshed transport must still equal
   * the first allowed downstream transport.
   */
  private fun remainingFor(current: PlaybackTransportSpec): List<PlaybackTransportKind> =
    when (current.kind) {
      PlaybackTransportKind.DIRECT_HTTP ->
        listOf(PlaybackTransportKind.SERVER_PROXY, PlaybackTransportKind.SERVER_HLS)
      PlaybackTransportKind.DIRECT_DASH,
      PlaybackTransportKind.SERVER_PROXY,
      -> listOf(PlaybackTransportKind.SERVER_HLS)
      PlaybackTransportKind.SERVER_HLS -> emptyList()
    }

  private fun decodeFallbackFor(
    current: PlaybackTransportSpec,
    serverHlsEnabled: Boolean,
    remainingTransports: List<PlaybackTransportKind>?,
  ): PlaybackTransportKind? =
    PlaybackTransportPolicy.expectedFallback(
      issued = current.kind,
      remaining =
        (remainingTransports ?: remainingFor(current)).filterNot {
          it == PlaybackTransportKind.SERVER_PROXY
        },
      allowed = allowedTransports,
      serverHlsEnabled = serverHlsEnabled,
    )

  private companion object {
    val RECOVERABLE_STATUSES = setOf(403, 410)

    fun isDirectTransportError(errorCode: Int): Boolean =
      when (errorCode) {
        androidx.media3.common.PlaybackException.ERROR_CODE_IO_UNSPECIFIED,
        androidx.media3.common.PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_FAILED,
        androidx.media3.common.PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_TIMEOUT,
        androidx.media3.common.PlaybackException.ERROR_CODE_IO_BAD_HTTP_STATUS,
        androidx.media3.common.PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED,
        androidx.media3.common.PlaybackException.ERROR_CODE_PARSING_MANIFEST_UNSUPPORTED,
        -> true
        else -> false
      }

    fun isDecodeError(errorCode: Int): Boolean =
      when (errorCode) {
        androidx.media3.common.PlaybackException.ERROR_CODE_DECODING_FAILED,
        androidx.media3.common.PlaybackException.ERROR_CODE_DECODING_FORMAT_UNSUPPORTED,
        androidx.media3.common.PlaybackException.ERROR_CODE_DECODING_FORMAT_EXCEEDS_CAPABILITIES,
        androidx.media3.common.PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED,
        androidx.media3.common.PlaybackException.ERROR_CODE_PARSING_MANIFEST_UNSUPPORTED,
        -> true
        else -> false
      }
  }
}

/**
 * Applies a recovery result to a player. It saves no media URL/header; only the
 * position and the refreshed transport are retained for the caller.
 */
interface PlaybackRecoveryHost {
  fun currentPositionMs(): Long
  fun currentTransport(): PlaybackTransportSpec?
  fun replaceTransport(transport: PlaybackTransportSpec, positionMs: Long): Boolean
  fun setFailure(
    code: PlaybackFailureCode,
    reauthRequired: Boolean = false,
    requestNewTicket: Boolean = false,
  )
}

class PlaybackRecoveryCoordinator(
  private val recovery: PlaybackRecovery,
  private val host: PlaybackRecoveryHost,
) {
  suspend fun onError(playbackErrorCode: Int?, throwable: Throwable?) {
    val current = host.currentTransport() ?: return
    val position = host.currentPositionMs().coerceAtLeast(0)
    val result =
      if (throwable != null) {
        recovery.onHttpFailure(throwable, position, current)
      } else {
        recovery.onPlaybackError(playbackErrorCode ?: -1, position, current)
      }
    apply(result)
  }

  private fun apply(result: PlaybackRecoveryResult) {
    when (result) {
      is PlaybackRecoveryResult.Retrying ->
        if (!host.replaceTransport(result.transport, result.positionMs)) {
          host.setFailure(PlaybackFailureCode.SOURCE_SETUP_FAILED)
        }
      is PlaybackRecoveryResult.Failed ->
        host.setFailure(result.code, result.reauthRequired, result.requestNewTicket)
    }
  }
}

package com.doriyamedia.core.player

import androidx.media3.common.PlaybackException
import androidx.media3.datasource.HttpDataSource
import com.doriyamedia.core.network.PlaybackTransportKind
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PlaybackRecoveryTest {
  @Test
  fun http403IsReadFromTheCauseChainAndRetriesTheSameTransportAtTheSavedPosition() = runTest {
    val refresher =
      FakeRefresher(
        transport(PlaybackTransportKind.DIRECT_HTTP, url = "https://media.example/fresh.mp4"),
      )
    val recovery = PlaybackRecovery(refresher)
    val failure =
      IllegalStateException(
        "wrapper must not be parsed",
        httpFailure(403),
      )

    val result =
      recovery.onHttpFailure(
        failure,
        positionMs = 42_500,
        current = transport(PlaybackTransportKind.DIRECT_HTTP),
      )

    val retry = result as PlaybackRecoveryResult.Retrying
    assertEquals(1, refresher.calls)
    assertEquals(42_500, retry.positionMs)
    assertEquals(false, retry.usedFallback)
    assertEquals("https://media.example/fresh.mp4", retry.transport.streams.single().url)
  }

  @Test
  fun http410IsRecoverableButMedia3NoPermissionCodeIsNotAssumedToBe403() = runTest {
    val refresher =
      FakeRefresher(
        transport(PlaybackTransportKind.SERVER_PROXY, url = "https://media.example/new.mp4"),
      )
    val recovery = PlaybackRecovery(refresher)
    val result =
      recovery.onHttpFailure(httpFailure(410), 1_000, transport(PlaybackTransportKind.SERVER_PROXY))

    val retry = result as PlaybackRecoveryResult.Retrying
    assertEquals(1, refresher.calls)
    assertEquals(1_000, retry.positionMs)

    val otherRefresher = FakeRefresher(transport(PlaybackTransportKind.SERVER_PROXY))
    val other = PlaybackRecovery(otherRefresher)
    val serverCodeOnly =
      other.onPlaybackError(
        PlaybackException.ERROR_CODE_IO_NO_PERMISSION,
        9_000,
        transport(PlaybackTransportKind.SERVER_PROXY),
      )
    assertEquals(
      PlaybackFailureCode.RECOVERY_EXHAUSTED,
      (serverCodeOnly as PlaybackRecoveryResult.Failed).code,
    )
    assertEquals(0, otherRefresher.calls)
  }

  @Test
  fun sameTransportIsRetriedOnlyOnce() = runTest {
    val refresher =
      FakeRefresher(transport(PlaybackTransportKind.DIRECT_HTTP))
    val recovery = PlaybackRecovery(refresher)
    val current = transport(PlaybackTransportKind.DIRECT_HTTP)

    assertTrue(recovery.onHttpFailure(httpFailure(403), 100, current) is PlaybackRecoveryResult.Retrying)
    val second = recovery.onHttpFailure(httpFailure(403), 200, current)

    assertTrue(second is PlaybackRecoveryResult.Failed)
    assertEquals(PlaybackFailureCode.RETRY_SUPPRESSED, (second as PlaybackRecoveryResult.Failed).code)
    assertEquals(1, refresher.calls)
  }

  @Test
  fun refreshFailureIsMappedWithoutRetryingOrLeakingDetails() = runTest {
    val recovery =
      PlaybackRecovery(
        TicketRefresher { throw IllegalStateException("https://secret.example/?token=abc") },
      )

    val result = recovery.onHttpFailure(httpFailure(403), 123, transport())

    val failure = result as PlaybackRecoveryResult.Failed
    assertEquals(PlaybackFailureCode.TICKET_REFRESH_FAILED, failure.code)
    assertTrue(failure.cause is IllegalStateException)
  }

  @Test
  fun directFailureFallsBackForwardButCannotLoop() = runTest {
    val refresher =
      FakeRefresher(
        transport(PlaybackTransportKind.SERVER_PROXY),
        transport(PlaybackTransportKind.SERVER_HLS),
      )
    val recovery = PlaybackRecovery(refresher)
    val direct = transport(PlaybackTransportKind.DIRECT_HTTP)

    val first = recovery.onHttpFailure(httpFailure(403), 500, direct)
    val proxy = (first as PlaybackRecoveryResult.Retrying).transport
    assertEquals(PlaybackTransportKind.SERVER_PROXY, proxy.kind)
    assertTrue(first.usedFallback)

    val second = recovery.onHttpFailure(httpFailure(410), 600, proxy)
    val hls = (second as PlaybackRecoveryResult.Retrying).transport
    assertEquals(PlaybackTransportKind.SERVER_HLS, hls.kind)

    val third = recovery.onHttpFailure(httpFailure(410), 700, hls)
    val hlsRetry = third as PlaybackRecoveryResult.Retrying
    assertEquals(PlaybackTransportKind.SERVER_HLS, hlsRetry.transport.kind)
    assertEquals(false, hlsRetry.usedFallback)

    val fourth = recovery.onHttpFailure(httpFailure(410), 800, hls)
    assertEquals(
      PlaybackFailureCode.RETRY_SUPPRESSED,
      (fourth as PlaybackRecoveryResult.Failed).code,
    )
  }

  @Test
  fun directDashFallsBackOnlyToServerHls() = runTest {
    val hls = transport(PlaybackTransportKind.SERVER_HLS)
    val refresher = FakeRefresher(hls)
    val dash =
      PlaybackRecovery(refresher).onHttpFailure(
        httpFailure(404),
        0,
        dashTransport(),
      )
    val fallback = dash as PlaybackRecoveryResult.Retrying
    assertEquals(PlaybackTransportKind.SERVER_HLS, fallback.transport.kind)
    assertTrue(fallback.usedFallback)
    assertEquals(1, refresher.calls)

    val disabled = FakeRefresher(hls)
    val unavailable =
      PlaybackRecovery(disabled, serverHlsEnabled = false).onHttpFailure(
        httpFailure(404),
        0,
        dashTransport(),
      )
    assertEquals(
      PlaybackFailureCode.FALLBACK_UNAVAILABLE,
      (unavailable as PlaybackRecoveryResult.Failed).code,
    )
    assertEquals(0, disabled.calls)

    val proxyRefresher = FakeRefresher(transport(PlaybackTransportKind.SERVER_PROXY))
    val backward =
      PlaybackRecovery(proxyRefresher).onHttpFailure(
        httpFailure(404),
        0,
        dashTransport(),
      )
    assertEquals(
      PlaybackFailureCode.RECOVERY_EXHAUSTED,
      (backward as PlaybackRecoveryResult.Failed).code,
    )
  }

  @Test
  fun backwardFallbackIsRejected() = runTest {
    val backward =
      PlaybackRecovery(
        FakeRefresher(transport(PlaybackTransportKind.DIRECT_HTTP)),
      ).onHttpFailure(httpFailure(403), 0, transport(PlaybackTransportKind.SERVER_PROXY))
    assertEquals(
      PlaybackFailureCode.RECOVERY_EXHAUSTED,
      (backward as PlaybackRecoveryResult.Failed).code,
    )
  }

  @Test
  fun unknownStatusIsNotTreatedAsARefreshableTicketFailure() = runTest {
    val refresher = FakeRefresher(transport())
    val result =
      PlaybackRecovery(refresher).onHttpFailure(httpFailure(500), 0, transport())

    assertTrue(result is PlaybackRecoveryResult.Failed)
    assertEquals(0, refresher.calls)
  }

  @Test
  fun serverProxy403Or410StillRefreshesTheSameTransport() = runTest {
    val forbidden =
      FakeRefresher(
        transport(PlaybackTransportKind.SERVER_PROXY, url = "https://media.example/fresh.mp4"),
      )
    val forbiddenRetry =
      PlaybackRecovery(forbidden).onHttpFailure(
        httpFailure(403),
        1_100,
        transport(PlaybackTransportKind.SERVER_PROXY),
      ) as PlaybackRecoveryResult.Retrying
    assertEquals(false, forbiddenRetry.usedFallback)
    assertEquals(1_100, forbiddenRetry.positionMs)

    val gone =
      FakeRefresher(
        transport(PlaybackTransportKind.SERVER_PROXY, url = "https://media.example/fresh.mp4"),
      )
    val goneRetry =
      PlaybackRecovery(gone).onHttpFailure(
        httpFailure(410),
        1_200,
        transport(PlaybackTransportKind.SERVER_PROXY),
      ) as PlaybackRecoveryResult.Retrying
    assertEquals(false, goneRetry.usedFallback)
    assertEquals(1_200, goneRetry.positionMs)
  }

  @Test
  fun directHttpTransportErrorStillTriesServerProxyBeforeHls() = runTest {
    val refresher = FakeRefresher(transport(PlaybackTransportKind.SERVER_PROXY))
    val result =
      PlaybackRecovery(refresher).onPlaybackError(
        PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_FAILED,
        2_000,
        transport(PlaybackTransportKind.DIRECT_HTTP),
      )

    val retry = result as PlaybackRecoveryResult.Retrying
    assertEquals(PlaybackTransportKind.SERVER_PROXY, retry.transport.kind)
    assertEquals(1, refresher.calls)
  }

  @Test
  fun decodeFailureOnDirectHttpUsesServerHlsButDoesNotRefreshTheTicket() = runTest {
    val refresher = FakeRefresher(transport(PlaybackTransportKind.SERVER_HLS))
    val result =
      PlaybackRecovery(refresher).onPlaybackError(
        PlaybackException.ERROR_CODE_DECODING_FORMAT_UNSUPPORTED,
        1_000,
        transport(PlaybackTransportKind.DIRECT_HTTP),
      )

    val retry = result as PlaybackRecoveryResult.Retrying
    assertEquals(PlaybackTransportKind.SERVER_HLS, retry.transport.kind)
    assertEquals(1, refresher.calls)
    assertEquals(1_000, retry.positionMs)
    assertTrue(retry.usedFallback)
  }

  @Test
  fun decodeFailureOnDirectHttpNeverFallsBackToServerProxy() = runTest {
    val refresher = FakeRefresher(transport(PlaybackTransportKind.SERVER_PROXY))
    val result =
      PlaybackRecovery(refresher).onDecodeFailure(
        12_000,
        transport(PlaybackTransportKind.DIRECT_HTTP),
        remainingTransports = listOf(PlaybackTransportKind.SERVER_PROXY),
      )

    assertEquals(
      PlaybackFailureCode.FALLBACK_UNAVAILABLE,
      (result as PlaybackRecoveryResult.Failed).code,
    )
    assertEquals(0, refresher.calls)
  }

  @Test
  fun decodeFailureOnDirectDashWithoutServerHlsInRemainingMakesNoRequest() = runTest {
    val refresher = FakeRefresher(transport(PlaybackTransportKind.SERVER_HLS))
    val result =
      PlaybackRecovery(refresher).onPlaybackError(
        PlaybackException.ERROR_CODE_DECODING_FAILED,
        4_000,
        dashTransport(),
        remainingTransports = listOf(PlaybackTransportKind.SERVER_PROXY),
      )

    assertEquals(
      PlaybackFailureCode.FALLBACK_UNAVAILABLE,
      (result as PlaybackRecoveryResult.Failed).code,
    )
    assertEquals(0, refresher.calls)
  }

  @Test
  fun directDash403And410RefreshToServerHlsBut416IsTerminal() = runTest {
    val forbidden = FakeRefresher(transport(PlaybackTransportKind.SERVER_HLS))
    val retry =
      PlaybackRecovery(forbidden).onHttpStatusFailure(
        403,
        2_000,
        dashTransport(),
      ) as PlaybackRecoveryResult.Retrying
    assertEquals(PlaybackTransportKind.SERVER_HLS, retry.transport.kind)
    assertEquals(1, forbidden.calls)

    val gone = FakeRefresher(transport(PlaybackTransportKind.SERVER_HLS))
    val goneRetry =
      PlaybackRecovery(gone).onHttpStatusFailure(
        410,
        2_500,
        dashTransport(),
      ) as PlaybackRecoveryResult.Retrying
    assertEquals(PlaybackTransportKind.SERVER_HLS, goneRetry.transport.kind)
    assertEquals(1, gone.calls)

    val range = FakeRefresher(transport(PlaybackTransportKind.SERVER_HLS))
    val rangeFailure =
      PlaybackRecovery(range).onHttpStatusFailure(
        416,
        3_000,
        dashTransport(),
      )
    assertEquals(
      PlaybackFailureCode.SOURCE_SETUP_FAILED,
      (rangeFailure as PlaybackRecoveryResult.Failed).code,
    )
    assertEquals(0, range.calls)
  }

  @Test
  fun decodeFailureOnDirectTransportsSkipsServerProxyAndUsesOnlyServerHls() = runTest {
    val proxyThenHls =
      FakeRefresher(transport(PlaybackTransportKind.SERVER_PROXY))
    val skipped =
      PlaybackRecovery(proxyThenHls).onDecodeFailure(500, dashTransport())
    assertEquals(
      PlaybackFailureCode.RECOVERY_EXHAUSTED,
      (skipped as PlaybackRecoveryResult.Failed).code,
    )
    assertEquals(1, proxyThenHls.calls)

    val hls = FakeRefresher(transport(PlaybackTransportKind.SERVER_HLS))
    val fallback =
      PlaybackRecovery(hls).onDecodeFailure(1_500, dashTransport())
    val retry = fallback as PlaybackRecoveryResult.Retrying
    assertEquals(PlaybackTransportKind.SERVER_HLS, retry.transport.kind)
    assertEquals(1_500, retry.positionMs)
    assertTrue(retry.usedFallback)
  }

  @Test
  fun decodeFailureOnDirectHttpWithoutEnabledServerHlsMakesNoRequest() = runTest {
    val refresher = FakeRefresher(transport(PlaybackTransportKind.SERVER_HLS))
    val result =
      PlaybackRecovery(refresher, serverHlsEnabled = false).onDecodeFailure(
        0,
        transport(PlaybackTransportKind.DIRECT_HTTP),
      )

    assertEquals(
      PlaybackFailureCode.FALLBACK_UNAVAILABLE,
      (result as PlaybackRecoveryResult.Failed).code,
    )
    assertEquals(0, refresher.calls)
  }

  @Test
  fun decodeFailureOnDirectHttpUsesOnlyHlsFromTicketRemainingAndSkipsProxy() = runTest {
    val hls = FakeRefresher(transport(PlaybackTransportKind.SERVER_HLS))
    val fallback =
      PlaybackRecovery(hls).onDecodeFailure(
        0,
        transport(PlaybackTransportKind.DIRECT_HTTP),
        remainingTransports =
          listOf(
            PlaybackTransportKind.SERVER_PROXY,
            PlaybackTransportKind.SERVER_HLS,
          ),
      )
    assertEquals(
      PlaybackTransportKind.SERVER_HLS,
      (fallback as PlaybackRecoveryResult.Retrying).transport.kind,
    )
    assertEquals(1, hls.calls)
  }

  @Test
  fun decodeFailureOnDirectDashWithoutEnabledServerHlsMakesNoRequest() = runTest {
    val refresher = FakeRefresher(transport(PlaybackTransportKind.SERVER_HLS))
    val result =
      PlaybackRecovery(refresher, serverHlsEnabled = false).onDecodeFailure(
        0,
        dashTransport(),
      )

    assertEquals(
      PlaybackFailureCode.FALLBACK_UNAVAILABLE,
      (result as PlaybackRecoveryResult.Failed).code,
    )
    assertEquals(0, refresher.calls)
  }

  @Test
  fun http403And410StillRefreshBut416IsTerminalAndDoesNotRefresh() = runTest {
    val forbidden = FakeRefresher(transport(PlaybackTransportKind.DIRECT_HTTP))
    assertTrue(
      PlaybackRecovery(forbidden).onHttpStatusFailure(
        403,
        10,
        transport(PlaybackTransportKind.DIRECT_HTTP),
      ) is PlaybackRecoveryResult.Retrying,
    )
    assertEquals(1, forbidden.calls)

    val gone = FakeRefresher(transport(PlaybackTransportKind.DIRECT_HTTP))
    assertTrue(
      PlaybackRecovery(gone).onHttpStatusFailure(
        410,
        10,
        transport(PlaybackTransportKind.DIRECT_HTTP),
      ) is PlaybackRecoveryResult.Retrying,
    )
    assertEquals(1, gone.calls)

    val range = FakeRefresher(transport(PlaybackTransportKind.DIRECT_HTTP))
    val rangeFailure =
      PlaybackRecovery(range).onHttpStatusFailure(
        416,
        10,
        transport(PlaybackTransportKind.DIRECT_HTTP),
      )
    assertEquals(
      PlaybackFailureCode.SOURCE_SETUP_FAILED,
      (rangeFailure as PlaybackRecoveryResult.Failed).code,
    )
    assertEquals(0, range.calls)
  }

  @Test
  fun missingAudioOnDashIsTreatedAsDecodeFallbackWithoutServerProxy() = runTest {
    val refresher = FakeRefresher(transport(PlaybackTransportKind.SERVER_HLS))
    val result =
      PlaybackRecovery(refresher).onHttpFailure(
        httpFailure(404),
        7_000,
        dashTransport(),
      )
    val retry = result as PlaybackRecoveryResult.Retrying
    assertEquals(PlaybackTransportKind.SERVER_HLS, retry.transport.kind)
    assertEquals(7_000, retry.positionMs)
  }

  @Test
  fun decodeFailureOnDirectDashStillUsesTheServerHlsFallback() = runTest {
    val refresher = FakeRefresher(transport(PlaybackTransportKind.SERVER_HLS))
    val result =
      PlaybackRecovery(refresher).onPlaybackError(
        PlaybackException.ERROR_CODE_DECODING_FORMAT_UNSUPPORTED,
        1_000,
        dashTransport(),
      )

    val retry = result as PlaybackRecoveryResult.Retrying
    assertEquals(PlaybackTransportKind.SERVER_HLS, retry.transport.kind)
    assertEquals(1_000, retry.positionMs)
    assertEquals(1, refresher.calls)
  }

  @Test
  fun refreshReauthorizationFlagsArePreserved() = runTest {
    val recovery =
      PlaybackRecovery(
        TicketRefresher {
          throw PlaybackException(
            code = "playback_revoked",
            message = "revoked",
            reauthRequired = true,
          )
        },
      )

    val result = recovery.onHttpFailure(httpFailure(403), 0, transport())

    val failure = result as PlaybackRecoveryResult.Failed
    assertEquals(PlaybackFailureCode.TICKET_REFRESH_FAILED, failure.code)
    assertTrue(failure.reauthRequired)
  }

  private fun httpFailure(status: Int): HttpDataSource.InvalidResponseCodeException =
    HttpDataSource.InvalidResponseCodeException(
      status,
      "secret response text",
      null,
      emptyMap(),
      dataSpecWithoutUri(),
      ByteArray(0),
    )

  private fun dashTransport() =
    transport(
      kind = PlaybackTransportKind.DIRECT_DASH,
      streams =
        listOf(
          streamSpec(
            "https://video.example/video.mp4",
            com.doriyamedia.core.network.PlaybackStreamRole.VIDEO,
            mime = "video/mp4",
            range = false,
          ),
          streamSpec(
            "https://audio.example/audio.mp4",
            com.doriyamedia.core.network.PlaybackStreamRole.AUDIO,
            mime = "audio/mp4",
            range = false,
          ),
        ),
    )

  private fun dataSpecWithoutUri(): androidx.media3.datasource.DataSpec {
    val field = androidx.media3.datasource.DataSpec::class.java.declaredFields
      .first { it.name == "uri" }
    field.isAccessible = true
    val instance =
      sun.misc.Unsafe::class.java
        .getDeclaredField("theUnsafe")
        .apply { isAccessible = true }
        .get(null) as sun.misc.Unsafe
    val dataSpec =
      instance.allocateInstance(
        androidx.media3.datasource.DataSpec::class.java,
      ) as androidx.media3.datasource.DataSpec
    field.set(dataSpec, null)
    return dataSpec
  }

  private class FakeRefresher(
    private vararg val transports: com.doriyamedia.core.network.PlaybackTransport,
  ) : TicketRefresher {
    var calls = 0
      private set

    override suspend fun refresh(): PlaybackTransportSpec {
      val index = calls.coerceAtMost(transports.lastIndex)
      calls += 1
      return transports[index]
    }
  }
}

internal fun transport(
  kind: PlaybackTransportKind,
  url: String = "https://media.example/stream.mp4",
): PlaybackTransportSpec =
  transport(
    kind = kind,
    streams = listOf(streamSpec(url)),
  )

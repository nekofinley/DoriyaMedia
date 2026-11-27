package com.doriyamedia.core.player

import android.app.Instrumentation
import android.os.SystemClock
import androidx.annotation.OptIn
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.mediacodec.MediaCodecSelector
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.doriyamedia.core.network.PlaybackClientCapabilities
import com.doriyamedia.core.network.PlaybackMediaSummary
import com.doriyamedia.core.network.PlaybackStream
import com.doriyamedia.core.network.PlaybackStreamRole
import com.doriyamedia.core.network.PlaybackTicketIssuance
import com.doriyamedia.core.network.PlaybackTicketResponse
import com.doriyamedia.core.network.PlaybackTicketState
import com.doriyamedia.core.network.PlaybackTicketStatus
import com.doriyamedia.core.network.PlaybackTransport
import com.doriyamedia.core.network.PlaybackTransportKind
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.runBlocking
import okhttp3.Dns
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.RecordedRequest
import okio.Buffer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@OptIn(UnstableApi::class)
@RunWith(AndroidJUnit4::class)
class PlaybackTicketRefreshInstrumentedTest {
  @Test
  fun forbiddenTransportRefreshesTicketAndResumesAtSavedPosition() {
    val instrumentation = InstrumentationRegistry.getInstrumentation()
    val testContext = instrumentation.context
    val targetContext = instrumentation.targetContext
    val media = testContext.assets.open("smoke-video.mp4").use { it.readBytes() }

    PlayerHttpsFixture().use { fixture ->
      fixture.server.dispatcher =
        object : Dispatcher() {
          override fun dispatch(request: RecordedRequest): MockResponse =
            when (request.path?.substringBefore('?')?.substringBefore('&')) {
              "/ticket-1.mp4" -> MockResponse().setResponseCode(403).setBody("expired")
              "/ticket-2.mp4" -> rangeResponse(media, request)
              else -> MockResponse().setResponseCode(404)
            }
        }
      val dataSourceFactory =
        PlaybackDataSourceFactory(targetContext) { request, kind ->
          PlaybackHttpClientFactory.create(
            request,
            kind,
            fixture.trustedClientBuilder(),
            Dns.SYSTEM,
          )
        }
      val mediaSourceFactory = PlaybackMediaSourceFactory(dataSourceFactory)
      val initialUrl = fixture.url("/ticket-1.mp4").toString()
      val freshUrl = fixture.url("/ticket-2.mp4").toString()
      val initial = transport(initialUrl)
      val playerRef = AtomicReference<ExoPlayer>()
      val failure = AtomicReference<PlaybackException>()
      val forbidden = CountDownLatch(1)
      val ready = CountDownLatch(1)
      val failedAgain = AtomicReference<PlaybackException?>()

      instrumentation.runOnMainSync {
        val renderers =
          DefaultRenderersFactory(targetContext)
            .setMediaCodecSelector(MediaCodecSelector.PREFER_SOFTWARE)
            .setEnableDecoderFallback(true)
        val player = ExoPlayer.Builder(targetContext, renderers).build()
        playerRef.set(player)
        player.addListener(
          object : Player.Listener {
            override fun onPlayerError(error: PlaybackException) {
              if (forbidden.count > 0) {
                failure.set(error)
                forbidden.countDown()
              } else {
                failedAgain.set(error)
              }
            }

            override fun onPlaybackStateChanged(state: Int) {
              if (state == Player.STATE_READY) ready.countDown()
            }
          },
        )
        player.setMediaSource(mediaSourceFactory.create(initial), SAVED_POSITION_MS)
        player.prepare()
        player.playWhenReady = true
      }

      val player = playerRef.get()
      try {
        assertTrue("initial request did not fail", forbidden.await(20, TimeUnit.SECONDS))
        assertEquals(403, PlaybackErrorInspector.httpStatusCode(failure.get()))

        val api = RefreshingApi(freshUrl)
        val ticketFlow = PlaybackTicketFlow(api)
        val recovery =
          PlaybackRecovery(
            TicketRefresher {
              ticketFlow.refresh(TICKET_ID).transport
            },
          )
        val result =
          runBlocking {
            recovery.onHttpFailure(
              failure.get(),
              SAVED_POSITION_MS,
              initial,
            )
          }
        val retry = result as PlaybackRecoveryResult.Retrying
        assertEquals(1, api.refreshCalls)
        assertEquals(TICKET_ID, api.lastTicketId)
        assertEquals(SAVED_POSITION_MS, retry.positionMs)

        instrumentation.runOnMainSync {
          player.stop()
          player.setMediaSource(mediaSourceFactory.create(retry.transport), retry.positionMs)
          player.prepare()
          player.playWhenReady = true
        }

        assertTrue("refreshed transport did not become ready", ready.await(20, TimeUnit.SECONDS))
        failedAgain.get()?.let { error ->
          throw AssertionError("refreshed playback failed: ${error.errorCodeName}")
        }
        awaitPosition(instrumentation, player, failedAgain, SAVED_POSITION_MS + 300)
      } finally {
        instrumentation.runOnMainSync { player.release() }
      }

      val paths = mutableListOf<String>()
      repeat(fixture.server.requestCount) {
        fixture.server.takeRequest(2, TimeUnit.SECONDS)?.path?.let(paths::add)
      }
      assertTrue(paths.any { it.startsWith("/ticket-1.mp4") })
      assertTrue(paths.any { it.startsWith("/ticket-2.mp4") })
    }
  }

  private fun awaitPosition(
    instrumentation: Instrumentation,
    player: ExoPlayer,
    failure: AtomicReference<PlaybackException?>,
    targetMs: Long,
  ) {
    val deadline = SystemClock.uptimeMillis() + 10_000
    var position = 0L
    while (SystemClock.uptimeMillis() < deadline) {
      failure.get()?.let { throw AssertionError("refreshed playback failed: ${it.errorCodeName}") }
      instrumentation.runOnMainSync { position = player.currentPosition }
      if (position >= targetMs) return
      SystemClock.sleep(25)
    }
    throw AssertionError("playback did not resume at the saved position; observed ${position}ms")
  }

  private fun rangeResponse(media: ByteArray, request: RecordedRequest): MockResponse {
    val header = request.getHeader("Range")
    val (start, end) =
      if (header == null) {
        0 to media.lastIndex
      } else {
        parseRange(header, media.size)
      }
    if (start > end || start !in media.indices || end !in media.indices) {
      return MockResponse()
        .setResponseCode(416)
        .setHeader("Content-Range", "bytes */${media.size}")
    }
    val body = media.copyOfRange(start, end + 1)
    return MockResponse()
      .setResponseCode(if (header == null) 200 else 206)
      .setHeader("Content-Type", "video/mp4")
      .setHeader("Accept-Ranges", "bytes")
      .setHeader("Content-Length", body.size)
      .apply {
        if (header != null) {
          setHeader("Content-Range", "bytes $start-$end/${media.size}")
        }
      }
      .setBody(Buffer().write(body))
  }

  private fun parseRange(header: String, size: Int): Pair<Int, Int> {
    val raw = header.removePrefix("bytes=").substringBefore(',')
    val first = raw.substringBefore('-').toIntOrNull()
    val second = raw.substringAfter('-', "").toIntOrNull()
    return when {
      first == null && second != null -> (size - second).coerceAtLeast(0) to (size - 1)
      first != null && second == null -> first to (size - 1)
      first != null && second != null -> first to second.coerceAtMost(size - 1)
      else -> 0 to (size - 1)
    }
  }

  private fun transport(url: String): PlaybackTransport =
    PlaybackTransport(
      kind = PlaybackTransportKind.SERVER_PROXY,
      streams =
        listOf(
          PlaybackStream(
            role = PlaybackStreamRole.MUXED,
            url = url,
            mime = "video/mp4",
            headers = emptyMap(),
            range = true,
          ),
        ),
      subtitles = emptyList(),
    )

  private class RefreshingApi(
    private val freshUrl: String,
  ) : PlaybackTicketApi {
    var refreshCalls = 0
      private set
    var lastTicketId: String? = null
      private set

    override suspend fun create(
      fileId: Long,
      deviceId: String,
      capabilities: PlaybackClientCapabilities,
      preferredTransports: List<PlaybackTransportKind>,
    ): PlaybackTicketResponse = error("create is not used by this test")

    override suspend fun status(ticketId: String): PlaybackTicketStatus =
      error("status is not used by this test")

    override suspend fun refresh(ticketId: String): PlaybackTicketResponse {
      refreshCalls += 1
      lastTicketId = ticketId
      return PlaybackTicketResponse(
        issuance =
          PlaybackTicketIssuance(
            ticketId = ticketId,
            state = PlaybackTicketState.CONSUMING,
            expiresAt = "2026-11-28T12:05:00Z",
            media =
              PlaybackMediaSummary(
                container = "mp4",
                durationSeconds = 4.0,
                videoCodec = "h264",
                width = 320,
                height = 180,
                bitDepth = 8,
                audio = emptyList(),
              ),
            transport =
              PlaybackTransport(
                kind = PlaybackTransportKind.SERVER_PROXY,
                streams =
                  listOf(
                    PlaybackStream(
                      role = PlaybackStreamRole.MUXED,
                      url = freshUrl,
                      mime = "video/mp4",
                      headers = emptyMap(),
                      range = true,
                    ),
                  ),
                subtitles = emptyList(),
              ),
            remainingTransports = emptyList(),
            message = null,
            failureCode = null,
          ),
        retryAfterSeconds = null,
        statusPath = null,
      )
    }
  }

  private companion object {
    const val TICKET_ID = "pt_refresh_instrumented"
    const val SAVED_POSITION_MS = 1_200L
  }
}

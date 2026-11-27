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
import com.doriyamedia.core.network.PlaybackStream
import com.doriyamedia.core.network.PlaybackStreamRole
import com.doriyamedia.core.network.PlaybackSubtitle
import com.doriyamedia.core.network.PlaybackTransport
import com.doriyamedia.core.network.PlaybackTransportKind
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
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
class PlaybackCrossOriginSubtitleInstrumentedTest {
  @Test
  fun missingSubtitleErrorExposesTheSubtitleOrigin() {
    val instrumentation = InstrumentationRegistry.getInstrumentation()
    val testContext = instrumentation.context
    val targetContext = instrumentation.targetContext
    val media = testContext.assets.open("smoke-video.mp4").use { it.readBytes() }

    PlayerHttpsFixture().use { fixture ->
      fixture.server.dispatcher =
        object : Dispatcher() {
          override fun dispatch(request: RecordedRequest): MockResponse =
            when (request.path?.substringBefore('?')) {
              "/video.mp4" -> rangeResponse(media, request)
              "/missing.vtt" -> MockResponse().setResponseCode(404)
              else -> MockResponse().setResponseCode(404)
            }
        }
      val subtitleUrl = fixture.url("/missing.vtt").toString()
      val error =
        playUntilError(
          instrumentation,
          targetContext,
          fixture,
          transport(fixture, subtitleId = "missing", subtitlePath = "/missing.vtt"),
        )

      assertEquals(subtitleUrl, PlaybackErrorInspector.failingUrl(error))
    }
  }

  @Test
  fun subtitleOnAnotherOriginStartsWithTheVideo() {
    val instrumentation = InstrumentationRegistry.getInstrumentation()
    val testContext = instrumentation.context
    val targetContext = instrumentation.targetContext
    val media = testContext.assets.open("smoke-video.mp4").use { it.readBytes() }
    val vtt =
      """
      WEBVTT

      00:00:00.000 --> 00:00:05.000
      Cross-origin subtitle
      """.trimIndent().toByteArray()

    PlayerHttpsFixture().use { mediaFixture ->
      PlayerHttpsFixture().use { subtitleFixture ->
        mediaFixture.server.dispatcher =
          object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse =
              if (request.path?.substringBefore('?') == "/video.mp4") {
                rangeResponse(media, request)
              } else {
                MockResponse().setResponseCode(404)
              }
          }
        subtitleFixture.server.dispatcher =
          object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse =
              if (request.path?.substringBefore('?') == "/subtitle.vtt") {
                MockResponse()
                  .setHeader("Content-Type", "text/vtt")
                  .setBody(Buffer().write(vtt))
              } else {
                MockResponse().setResponseCode(404)
              }
          }
        val dataSourceFactory =
          PlaybackDataSourceFactory(targetContext) { request, kind ->
            PlaybackHttpClientFactory.create(
              request,
              kind,
              mediaFixture.trustedClientBuilder(subtitleFixture),
              Dns.SYSTEM,
            )
          }
        val transport =
          PlaybackTransport(
            kind = PlaybackTransportKind.SERVER_PROXY,
            streams =
              listOf(
                PlaybackStream(
                  role = PlaybackStreamRole.MUXED,
                  url = mediaFixture.url("/video.mp4").toString(),
                  mime = "video/mp4",
                  headers = emptyMap(),
                  range = true,
                ),
              ),
            subtitles =
              listOf(
                PlaybackSubtitle(
                  id = "cross-origin",
                  language = "en",
                  label = "English",
                  format = "vtt",
                  url = subtitleFixture.url("/subtitle.vtt").toString(),
                  isDefault = true,
                  forced = false,
                ),
              ),
          )

        val playerRef = AtomicReference<ExoPlayer>()
        val failure = AtomicReference<PlaybackException>()
        val ready = CountDownLatch(1)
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
                failure.set(error)
                ready.countDown()
              }

              override fun onPlaybackStateChanged(state: Int) {
                if (state == Player.STATE_READY) ready.countDown()
              }
            },
          )
          player.setMediaSource(PlaybackMediaSourceFactory(dataSourceFactory).create(transport))
          player.prepare()
          player.playWhenReady = true
        }

        val player = playerRef.get()
        try {
          assertTrue("cross-origin subtitle did not reach Ready", ready.await(30, TimeUnit.SECONDS))
          failure.get()?.let { throw AssertionError("playback failed: ${it.errorCodeName}") }
          var hasVideo = false
          var hasText = false
          instrumentation.runOnMainSync {
            assertEquals(Player.STATE_READY, player.playbackState)
            hasVideo =
              player.currentTracks.groups.any {
                it.type == androidx.media3.common.C.TRACK_TYPE_VIDEO
              }
            hasText =
              player.currentTracks.groups.any {
                it.type == androidx.media3.common.C.TRACK_TYPE_TEXT
              }
          }
          assertTrue("video track missing", hasVideo)
          assertTrue("cross-origin subtitle track missing", hasText)
          awaitPosition(instrumentation, player, failure)
        } finally {
          instrumentation.runOnMainSync { player.release() }
        }

        assertTrue(
          "subtitle origin was not contacted",
          subtitleFixture.server.requestCount > 0,
        )
      }
    }
  }

  private fun awaitPosition(
    instrumentation: Instrumentation,
    player: ExoPlayer,
    failure: AtomicReference<PlaybackException>,
  ) {
    val deadline = SystemClock.uptimeMillis() + 10_000
    var position = 0L
    while (SystemClock.uptimeMillis() < deadline) {
      failure.get()?.let { throw AssertionError("playback failed: ${it.errorCodeName}") }
      instrumentation.runOnMainSync { position = player.currentPosition }
      if (position >= 500) return
      SystemClock.sleep(25)
    }
    throw AssertionError("position did not advance; observed ${position}ms")
  }

  private fun playUntilError(
    instrumentation: android.app.Instrumentation,
    targetContext: android.content.Context,
    fixture: PlayerHttpsFixture,
    transport: PlaybackTransport,
  ): PlaybackException {
    val dataSourceFactory =
      PlaybackDataSourceFactory(targetContext) { request, kind ->
        PlaybackHttpClientFactory.create(
          request,
          kind,
          fixture.trustedClientBuilder(),
          Dns.SYSTEM,
        )
      }
    val playerRef = AtomicReference<ExoPlayer>()
    val error = AtomicReference<PlaybackException>()
    val failed = CountDownLatch(1)
    instrumentation.runOnMainSync {
      val renderers =
        DefaultRenderersFactory(targetContext)
          .setMediaCodecSelector(MediaCodecSelector.PREFER_SOFTWARE)
          .setEnableDecoderFallback(true)
      val player = ExoPlayer.Builder(targetContext, renderers).build()
      playerRef.set(player)
      player.addListener(
        object : Player.Listener {
          override fun onPlayerError(playbackError: PlaybackException) {
            error.set(playbackError)
            failed.countDown()
          }
        },
      )
      player.setMediaSource(PlaybackMediaSourceFactory(dataSourceFactory).create(transport))
      player.prepare()
      player.playWhenReady = true
    }
    try {
      assertTrue("subtitle failure was not delivered", failed.await(30, TimeUnit.SECONDS))
      return checkNotNull(error.get())
    } finally {
      instrumentation.runOnMainSync { playerRef.get().release() }
    }
  }

  private fun transport(
    fixture: PlayerHttpsFixture,
    subtitleId: String,
    subtitlePath: String,
  ): PlaybackTransport =
    PlaybackTransport(
      kind = PlaybackTransportKind.SERVER_PROXY,
      streams =
        listOf(
          PlaybackStream(
            role = PlaybackStreamRole.MUXED,
            url = fixture.url("/video.mp4").toString(),
            mime = "video/mp4",
            headers = emptyMap(),
            range = true,
          ),
        ),
      subtitles =
        listOf(
          PlaybackSubtitle(
            id = subtitleId,
            language = "en",
            label = "English",
            format = "vtt",
            url = fixture.url(subtitlePath).toString(),
            isDefault = true,
            forced = false,
          ),
        ),
    )

  private fun rangeResponse(media: ByteArray, request: RecordedRequest): MockResponse {
    val header = request.getHeader("Range")
    val (start, end) =
      if (header == null) {
        0 to media.lastIndex
      } else {
        val values = header.removePrefix("bytes=").split('-')
        val from = values.getOrNull(0)?.toIntOrNull() ?: 0
        val to = values.getOrNull(1)?.toIntOrNull() ?: media.lastIndex
        from.coerceIn(0, media.lastIndex) to to.coerceIn(0, media.lastIndex)
      }
    val body = media.copyOfRange(start, end + 1)
    val response =
      MockResponse()
        .setResponseCode(if (header == null) 200 else 206)
        .setHeader("Content-Type", "video/mp4")
        .setHeader("Accept-Ranges", "bytes")
        .setBody(Buffer().write(body))
    if (header != null) {
      response.setHeader("Content-Range", "bytes $start-$end/${media.size}")
    }
    return response
  }
}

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
import androidx.media3.exoplayer.trackselection.DefaultTrackSelector
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.doriyamedia.core.network.PlaybackSubtitle
import com.doriyamedia.core.network.PlaybackStream
import com.doriyamedia.core.network.PlaybackStreamRole
import com.doriyamedia.core.network.PlaybackTransport
import com.doriyamedia.core.network.PlaybackTransportKind
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import okhttp3.Dns
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.RecordedRequest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@OptIn(UnstableApi::class)
@RunWith(AndroidJUnit4::class)
class PlaybackHlsInstrumentedTest {
  @Test
  fun httpsServerHlsPlaylistStartsAndSeeks() {
    val instrumentation = InstrumentationRegistry.getInstrumentation()
    val testContext = instrumentation.context
    val targetContext = instrumentation.targetContext
    val playlist = testContext.assets.open("hls/index.m3u8").use { it.readBytes() }
    val segment = testContext.assets.open("hls/segment-0.ts").use { it.readBytes() }
    val subtitleA =
      """
      WEBVTT

      00:00:00.000 --> 00:00:05.000
      First English subtitle
      """.trimIndent().toByteArray()
    val subtitleB =
      """
      WEBVTT

      00:00:00.000 --> 00:00:05.000
      Second English subtitle
      """.trimIndent().toByteArray()

    PlayerHttpsFixture().use { fixture ->
      fixture.server.dispatcher =
        object : Dispatcher() {
          override fun dispatch(request: RecordedRequest): MockResponse =
            when (request.path?.substringBefore('?')) {
              "/hls/index.m3u8" ->
                MockResponse()
                  .setHeader("Content-Type", "application/vnd.apple.mpegurl")
                  .setBody(okio.Buffer().write(playlist))
              "/hls/segment-0.ts" ->
                MockResponse()
                  .setHeader("Content-Type", "video/mp2t")
                  .setBody(okio.Buffer().write(segment))
              "/hls/subtitle-a.vtt" ->
                MockResponse()
                  .setHeader("Content-Type", "text/vtt")
                  .setBody(okio.Buffer().write(subtitleA))
              "/hls/subtitle-b.vtt" ->
                MockResponse()
                  .setHeader("Content-Type", "text/vtt")
                  .setBody(okio.Buffer().write(subtitleB))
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
      val transport =
        PlaybackTransport(
          kind = PlaybackTransportKind.SERVER_HLS,
          streams =
            listOf(
              PlaybackStream(
                role = PlaybackStreamRole.MUXED,
                url = fixture.url("/hls/index.m3u8").toString(),
                mime = "application/vnd.apple.mpegurl",
                headers = emptyMap(),
                range = false,
              ),
            ),
          subtitles =
            listOf(
              PlaybackSubtitle(
                id = "subtitle-a",
                language = "en",
                label = "English",
                format = "vtt",
                url = fixture.url("/hls/subtitle-a.vtt").toString(),
                isDefault = true,
                forced = false,
              ),
              PlaybackSubtitle(
                id = "subtitle-b",
                language = "en",
                label = "English SDH",
                format = "vtt",
                url = fixture.url("/hls/subtitle-b.vtt").toString(),
                isDefault = false,
                forced = false,
              ),
            ),
        )
      val trackSelector = DefaultTrackSelector(targetContext)
      val playerRef = AtomicReference<ExoPlayer>()
      val failure = AtomicReference<PlaybackException?>()
      val ready = CountDownLatch(1)
      val seek = CountDownLatch(1)

      instrumentation.runOnMainSync {
        val renderers =
          DefaultRenderersFactory(targetContext)
            .setMediaCodecSelector(MediaCodecSelector.PREFER_SOFTWARE)
            .setEnableDecoderFallback(true)
        val player =
          ExoPlayer.Builder(targetContext, renderers)
            .setTrackSelector(trackSelector)
            .build()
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

            override fun onPositionDiscontinuity(
              oldPosition: Player.PositionInfo,
              newPosition: Player.PositionInfo,
              reason: Int,
            ) {
              if (reason == Player.DISCONTINUITY_REASON_SEEK) seek.countDown()
            }
          },
        )
        player.setMediaSource(mediaSourceFactory.create(transport))
        player.prepare()
        player.playWhenReady = true
      }

      val player = playerRef.get()
      try {
        assertTrue("HLS did not reach Ready", ready.await(30, TimeUnit.SECONDS))
        failure.get()?.let { error ->
          throw AssertionError("HLS playback failed: ${error.errorCodeName}")
        }
        var hasVideo = false
        var textTrackCount = 0
        instrumentation.runOnMainSync {
          assertEquals(Player.STATE_READY, player.playbackState)
          hasVideo =
            player.currentTracks.groups.any { group ->
              group.type == androidx.media3.common.C.TRACK_TYPE_VIDEO
            }
          textTrackCount = player.currentTracks.groups.count {
            it.type == androidx.media3.common.C.TRACK_TYPE_TEXT
          }
          player.seekTo(2_500)
        }
        assertTrue("HLS video track missing", hasVideo)
        assertTrue("HLS subtitle tracks missing", textTrackCount >= 2)
        selectSameLanguageSubtitle(
          instrumentation,
          player,
          trackSelector,
          expectedId = "subtitle-b",
        )
        assertTrue("HLS seek was not delivered", seek.await(10, TimeUnit.SECONDS))
        awaitPosition(instrumentation, player, failure, 2_800)
      } finally {
        instrumentation.runOnMainSync { player.release() }
      }

      val paths = mutableListOf<String>()
      repeat(fixture.server.requestCount) {
        fixture.server.takeRequest(2, TimeUnit.SECONDS)?.path?.let(paths::add)
      }
      assertTrue(paths.any { it.startsWith("/hls/index.m3u8") })
      assertTrue(paths.any { it.startsWith("/hls/segment-0.ts") })
      assertTrue(paths.any { it.startsWith("/hls/subtitle-b.vtt") })
    }
  }

  private fun selectSameLanguageSubtitle(
    instrumentation: Instrumentation,
    player: ExoPlayer,
    trackSelector: DefaultTrackSelector,
    expectedId: String,
  ) {
    val deadline = SystemClock.uptimeMillis() + 10_000
    var requested = false
    var selected: String? = null
    while (SystemClock.uptimeMillis() < deadline) {
      instrumentation.runOnMainSync {
        val tracks = PlaybackTrackSelector(player, trackSelector)
        val option = tracks.textOptions().firstOrNull { matchesSubtitleId(it.id, expectedId) }
        if (!requested && option != null) {
          requested = tracks.selectText(option.id)
        }
        selected = tracks.selectedTextOption()?.id
      }
      if (selected?.let { matchesSubtitleId(it, expectedId) } == true) return
      SystemClock.sleep(25)
    }
    throw AssertionError(
      "Subtitle track $expectedId was not selected; requested=$requested selected=$selected",
    )
  }

  private fun matchesSubtitleId(actual: String, expected: String): Boolean =
    actual == expected || actual.endsWith(":$expected")

  private fun awaitPosition(
    instrumentation: Instrumentation,
    player: ExoPlayer,
    failure: AtomicReference<PlaybackException?>,
    targetMs: Long,
  ) {
    val deadline = SystemClock.uptimeMillis() + 10_000
    var position = 0L
    while (SystemClock.uptimeMillis() < deadline) {
      failure.get()?.let { throw AssertionError("HLS playback failed: ${it.errorCodeName}") }
      instrumentation.runOnMainSync { position = player.currentPosition }
      if (position >= targetMs) return
      SystemClock.sleep(25)
    }
    throw AssertionError("HLS position did not advance; observed ${position}ms")
  }
}

package com.doriyamedia.core.player

import android.app.Instrumentation
import android.content.Context
import android.os.SystemClock
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.mediacodec.MediaCodecSelector
import androidx.media3.exoplayer.source.MergingMediaSource
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.doriyamedia.core.network.PlaybackStream
import com.doriyamedia.core.network.PlaybackStreamRole
import com.doriyamedia.core.network.PlaybackTransport
import com.doriyamedia.core.network.PlaybackTransportKind
import java.net.InetAddress
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.abs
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
class PlaybackDirectDashInstrumentedTest {
  @Test
  fun mergesIndependentHttpsStreamsAndSurvivesTwentyPositionCheckedSeeks() {
    val instrumentation = InstrumentationRegistry.getInstrumentation()
    val testContext = instrumentation.context
    val targetContext = instrumentation.targetContext
    val video = testContext.assets.open("smoke-video.mp4").use { it.readBytes() }
    val audio = testContext.assets.open("smoke-audio.mp4").use { it.readBytes() }
    val seenReferers = ConcurrentHashMap<String, CopyOnWriteArrayList<String>>()

    PlayerHttpsFixture().use { fixture ->
      fixture.server.dispatcher =
        object : Dispatcher() {
          override fun dispatch(request: RecordedRequest): MockResponse {
            val path = request.path?.substringBefore('?').orEmpty()
            request.getHeader("Referer")?.let { value ->
              seenReferers.getOrPut(path) { CopyOnWriteArrayList() }.add(value)
            }
            return when (path) {
              "/video.mp4" ->
                rangeResponse(video, request, "video/mp4")
              "/audio.mp4" ->
                rangeResponse(audio, request, "audio/mp4")
              else -> MockResponse().setResponseCode(404)
            }
          }
        }
      val dataSourceFactory = dataSourceFactory(targetContext, fixture)
      val sourceFactory = PlaybackMediaSourceFactory(dataSourceFactory)
      val transport =
        directDashTransport(
          videoUrl = fixture.url("/video.mp4").publicHost("video.example").toString(),
          audioUrl = fixture.url("/audio.mp4").publicHost("audio.example").toString(),
          videoReferer = "https://video.example/watch",
          audioReferer = "https://audio.example/watch",
        )
      val source = sourceFactory.create(transport)
      assertTrue(source is MergingMediaSource)

      val playerRef = AtomicReference<ExoPlayer>()
      val failure = AtomicReference<PlaybackException?>()
      val ready = CountDownLatch(1)
      instrumentation.runOnMainSync {
        val player = newPlayer(targetContext)
        playerRef.set(player)
        player.addListener(
          object : Player.Listener {
            override fun onPlayerError(error: PlaybackException) {
              failure.set(error)
              ready.countDown()
            }

            override fun onPlaybackStateChanged(playbackState: Int) {
              if (playbackState == Player.STATE_READY) {
                ready.countDown()
              }
            }
          },
        )
        player.setMediaSource(source)
        player.prepare()
      }

      val player = checkNotNull(playerRef.get())
      try {
        assertTrue("direct-dash merge did not become ready", ready.await(30, TimeUnit.SECONDS))
        failure.get()?.let { throw AssertionError("direct-dash merge failed: ${it.errorCodeName}") }
        var hasVideo = false
        var hasAudio = false
        instrumentation.runOnMainSync {
          hasVideo = player.currentTracks.groups.any { it.type == C.TRACK_TYPE_VIDEO }
          hasAudio = player.currentTracks.groups.any { it.type == C.TRACK_TYPE_AUDIO }
        }
        assertTrue("merged video track missing", hasVideo)
        assertTrue("merged audio track missing", hasAudio)

        repeat(20) { index ->
          val targetMs = 150L + index * 170L
          instrumentation.runOnMainSync {
            player.seekTo(targetMs)
            player.play()
          }
          awaitPosition(instrumentation, player, failure, targetMs + 80)
          var observed = 0L
          instrumentation.runOnMainSync {
            observed = player.currentPosition
            player.pause()
          }
          assertTrue(
            "seek $index did not converge: expected $targetMs, observed $observed",
            abs(observed - targetMs) <= 1_500,
          )
        }
      } finally {
        instrumentation.runOnMainSync { player.release() }
      }

      val videoReferer = seenReferers["/video.mp4"].orEmpty()
      val audioReferer = seenReferers["/audio.mp4"].orEmpty()
      assertTrue("video stream did not receive its own header", videoReferer.contains("https://video.example/watch"))
      assertTrue("audio stream did not receive its own header", audioReferer.contains("https://audio.example/watch"))
      assertTrue("video stream was not requested", videoReferer.isNotEmpty())
      assertTrue("audio stream was not requested", audioReferer.isNotEmpty())
    }
  }

  @Test
  fun missingAudioStreamFallsBackToRealServerHlsPlayback() {
    val instrumentation = InstrumentationRegistry.getInstrumentation()
    val testContext = instrumentation.context
    val targetContext = instrumentation.targetContext
    val video = testContext.assets.open("smoke-video.mp4").use { it.readBytes() }
    val playlist = testContext.assets.open("hls/index.m3u8").use { it.readBytes() }
    val segment = testContext.assets.open("hls/segment-0.ts").use { it.readBytes() }

    PlayerHttpsFixture().use { fixture ->
      fixture.server.dispatcher =
        object : Dispatcher() {
          override fun dispatch(request: RecordedRequest): MockResponse =
            when (request.path?.substringBefore('?')) {
              "/video.mp4" -> rangeResponse(video, request, "video/mp4")
              "/audio.mp4" -> MockResponse().setResponseCode(404)
              "/hls/index.m3u8" ->
                MockResponse()
                  .setHeader("Content-Type", "application/vnd.apple.mpegurl")
                  .setBody(Buffer().write(playlist))
              "/hls/segment-0.ts" ->
                MockResponse()
                  .setHeader("Content-Type", "video/mp2t")
                  .setBody(Buffer().write(segment))
              else -> MockResponse().setResponseCode(404)
            }
        }
      val dataSourceFactory = dataSourceFactory(targetContext, fixture)
      val sourceFactory = PlaybackMediaSourceFactory(dataSourceFactory)
      val dash =
        directDashTransport(
          videoUrl = fixture.url("/video.mp4").publicHost("video.example").toString(),
          audioUrl = fixture.url("/audio.mp4").publicHost("audio.example").toString(),
          videoReferer = "https://video.example/watch",
          audioReferer = "https://audio.example/watch",
        )
      val playerRef = AtomicReference<ExoPlayer>()
      val errorRef = AtomicReference<PlaybackException>()
      val failed = CountDownLatch(1)
      instrumentation.runOnMainSync {
        val player = newPlayer(targetContext)
        playerRef.set(player)
        player.addListener(
          object : Player.Listener {
            override fun onPlayerError(error: PlaybackException) {
              errorRef.set(error)
              failed.countDown()
            }
          },
        )
        player.setMediaSource(sourceFactory.create(dash))
        player.prepare()
        player.playWhenReady = true
      }
      val failedPlayer = checkNotNull(playerRef.get())
      try {
        assertTrue("missing audio stream did not fail", failed.await(30, TimeUnit.SECONDS))
        assertEquals(404, PlaybackErrorInspector.httpStatusCode(errorRef.get()))
      } finally {
        instrumentation.runOnMainSync { failedPlayer.release() }
      }

      val hls =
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
          subtitles = emptyList(),
        )
      var refreshCalls = 0
      val recovery =
        PlaybackRecovery(
          TicketRefresher {
            refreshCalls += 1
            hls
          },
          allowedTransports = PlaybackTransportKind.ORDERED_WITH_DASH_MERGE,
          serverHlsEnabled = true,
        )
      val result =
        kotlinx.coroutines.runBlocking {
          recovery.onHttpFailure(errorRef.get(), 700, dash)
        }
      val retry = result as PlaybackRecoveryResult.Retrying
      assertEquals(1, refreshCalls)
      assertEquals(PlaybackTransportKind.SERVER_HLS, retry.transport.kind)
      assertEquals(700, retry.positionMs)

      val fallbackRef = AtomicReference<ExoPlayer>()
      val fallbackFailure = AtomicReference<PlaybackException?>()
      val fallbackReady = CountDownLatch(1)
      instrumentation.runOnMainSync {
        val player = newPlayer(targetContext)
        fallbackRef.set(player)
        player.addListener(
          object : Player.Listener {
            override fun onPlayerError(error: PlaybackException) {
              fallbackFailure.set(error)
              fallbackReady.countDown()
            }

            override fun onPlaybackStateChanged(playbackState: Int) {
              if (playbackState == Player.STATE_READY) {
                fallbackReady.countDown()
              }
            }
          },
        )
        player.setMediaSource(sourceFactory.create(retry.transport), retry.positionMs)
        player.prepare()
        player.playWhenReady = true
      }
      val fallbackPlayer = checkNotNull(fallbackRef.get())
      try {
        assertTrue("server-hls fallback did not become ready", fallbackReady.await(30, TimeUnit.SECONDS))
        fallbackFailure.get()?.let {
          throw AssertionError("server-hls fallback failed: ${it.errorCodeName}")
        }
        awaitPosition(instrumentation, fallbackPlayer, fallbackFailure, 900)
      } finally {
        instrumentation.runOnMainSync { fallbackPlayer.release() }
      }
    }
  }

  private fun dataSourceFactory(
    context: Context,
    fixture: PlayerHttpsFixture,
  ): PlaybackDataSourceFactory =
    PlaybackDataSourceFactory(context) { request, kind ->
      PlaybackHttpClientFactory.create(
        request,
        kind,
        fixture.trustedClientBuilder(),
        loopbackDns,
      )
    }

  private fun directDashTransport(
    videoUrl: String,
    audioUrl: String,
    videoReferer: String,
    audioReferer: String,
  ): PlaybackTransport =
    PlaybackTransport(
      kind = PlaybackTransportKind.DIRECT_DASH,
      streams =
        listOf(
          PlaybackStream(
            role = PlaybackStreamRole.VIDEO,
            url = videoUrl,
            mime = "video/mp4",
            headers = mapOf("Referer" to videoReferer),
            range = false,
          ),
          PlaybackStream(
            role = PlaybackStreamRole.AUDIO,
            url = audioUrl,
            mime = "audio/mp4",
            headers = mapOf("Referer" to audioReferer),
            range = false,
          ),
        ),
      subtitles = emptyList(),
    )

  private fun newPlayer(context: Context): ExoPlayer {
    val renderers =
      DefaultRenderersFactory(context)
        .setMediaCodecSelector(MediaCodecSelector.PREFER_SOFTWARE)
        .setEnableDecoderFallback(true)
    return ExoPlayer.Builder(context, renderers).build()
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
      failure.get()?.let { throw AssertionError("playback failed: ${it.errorCodeName}") }
      instrumentation.runOnMainSync { position = player.currentPosition }
      if (position >= targetMs) return
      SystemClock.sleep(20)
    }
    throw AssertionError("position did not reach the requested seek target")
  }

  private fun rangeResponse(
    media: ByteArray,
    request: RecordedRequest,
    contentType: String,
  ): MockResponse {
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
      .setHeader("Content-Type", contentType)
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

  private fun okhttp3.HttpUrl.publicHost(host: String): okhttp3.HttpUrl =
    newBuilder().host(host).build()

  private companion object {
    val loopbackDns: Dns =
      object : Dns {
        override fun lookup(hostname: String): List<InetAddress> =
          listOf(InetAddress.getByName("127.0.0.1"))
      }
  }
}

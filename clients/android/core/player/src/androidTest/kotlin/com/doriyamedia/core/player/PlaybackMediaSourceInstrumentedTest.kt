package com.doriyamedia.core.player

import android.app.Instrumentation
import android.os.SystemClock
import androidx.annotation.OptIn
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.AssetDataSource
import androidx.media3.datasource.DataSource
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.mediacodec.MediaCodecSelector
import androidx.media3.exoplayer.source.MergingMediaSource
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.doriyamedia.core.network.PlaybackStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@OptIn(UnstableApi::class)
@RunWith(AndroidJUnit4::class)
class PlaybackMediaSourceInstrumentedTest {
  @Test
  fun assetMediaSourceSelectsHlsAndProgressiveAndMergesTwoStreams() {
    val instrumentation = InstrumentationRegistry.getInstrumentation()
    val testContext = instrumentation.context
    val targetContext = instrumentation.targetContext
    val factory =
      PlaybackMediaSourceFactory { _, _ -> DataSource.Factory { AssetDataSource(testContext) } }
    val progressive =
      factory.create(
        PlaybackTransportSpec(
          kind = com.doriyamedia.core.network.PlaybackTransportKind.SERVER_PROXY,
          streams =
            listOf(
              PlaybackStream(
                role = com.doriyamedia.core.network.PlaybackStreamRole.MUXED,
                url = "https://media.example/video.mp4",
                mime = "video/mp4",
                headers = emptyMap(),
                range = true,
              ),
            ),
          subtitles = emptyList(),
        ),
      )
    assertTrue(progressive is androidx.media3.exoplayer.source.ProgressiveMediaSource)
    val hls =
      factory.create(
        PlaybackTransportSpec(
          kind = com.doriyamedia.core.network.PlaybackTransportKind.SERVER_HLS,
          streams =
            listOf(
              PlaybackStream(
                role = com.doriyamedia.core.network.PlaybackStreamRole.MUXED,
                url = "https://media.example/index.m3u8",
                mime = "application/vnd.apple.mpegurl",
                headers = emptyMap(),
                range = false,
              ),
            ),
          subtitles = emptyList(),
        ),
      )
    assertTrue(hls is androidx.media3.exoplayer.hls.HlsMediaSource)

    val ready = CountDownLatch(1)
    val seek = CountDownLatch(1)
    val failed = AtomicReference<PlaybackException>()
    var player: ExoPlayer? = null
    instrumentation.runOnMainSync {
      val renderers =
        DefaultRenderersFactory(targetContext)
          .setMediaCodecSelector(MediaCodecSelector.PREFER_SOFTWARE)
          .setEnableDecoderFallback(true)
      val created = ExoPlayer.Builder(targetContext, renderers).build()
      player = created
      created.addListener(
        object : Player.Listener {
          override fun onPlaybackStateChanged(state: Int) {
            if (state == Player.STATE_READY) ready.countDown()
          }

          override fun onPlayerError(error: PlaybackException) {
            failed.set(error)
            ready.countDown()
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
      val assets = DataSource.Factory { AssetDataSource(testContext) }
      val video =
        ProgressiveMediaSource.Factory(assets)
          .createMediaSource(
            MediaItem.Builder()
              .setUri("asset:///smoke-video.mp4")
              .setMimeType(MimeTypes.VIDEO_MP4)
              .build(),
          )
      val audio =
        ProgressiveMediaSource.Factory(assets)
          .createMediaSource(
            MediaItem.Builder()
              .setUri("asset:///smoke-audio.mp4")
              .setMimeType(MimeTypes.AUDIO_MP4)
              .build(),
          )
      created.setMediaSource(MergingMediaSource(video, audio))
      created.prepare()
    }

    val active = checkNotNull(player)
    try {
      assertTrue("merge did not reach Ready", ready.await(30, TimeUnit.SECONDS))
      failed.get()?.let { throw AssertionError("merge failed: ${it.errorCodeName}") }
      var hasVideo = false
      var hasAudio = false
      instrumentation.runOnMainSync {
        assertEquals(Player.STATE_READY, active.playbackState)
        hasVideo =
          active.currentTracks.groups.any { group ->
            group.type == androidx.media3.common.C.TRACK_TYPE_VIDEO
          }
        hasAudio =
          active.currentTracks.groups.any { group ->
            group.type == androidx.media3.common.C.TRACK_TYPE_AUDIO
          }
        active.seekTo(1_500)
      }
      assertTrue("seek was not delivered", seek.await(10, TimeUnit.SECONDS))
      assertTrue("video track missing", hasVideo)
      assertTrue("audio track missing", hasAudio)
      awaitPosition(instrumentation, active, failed)
    } finally {
      instrumentation.runOnMainSync { active.release() }
    }
  }

  private fun awaitPosition(
    instrumentation: Instrumentation,
    player: ExoPlayer,
    failure: AtomicReference<PlaybackException>,
  ) {
    val deadline = SystemClock.uptimeMillis() + 10_000
    var position = 0L
    instrumentation.runOnMainSync { player.play() }
    while (SystemClock.uptimeMillis() < deadline) {
      failure.get()?.let { throw AssertionError("merge failed: ${it.errorCodeName}") }
      instrumentation.runOnMainSync { position = player.currentPosition }
      if (position >= 1_800) return
      SystemClock.sleep(25)
    }
    throw AssertionError("position did not advance; observed ${position}ms")
  }
}

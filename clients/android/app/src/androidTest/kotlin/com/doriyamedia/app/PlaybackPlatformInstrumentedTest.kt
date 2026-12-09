package com.doriyamedia.app

import android.Manifest
import android.app.Notification
import android.app.NotificationManager
import android.app.Instrumentation
import android.content.ComponentName
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import androidx.annotation.OptIn
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.MediaController
import androidx.media3.session.MediaSession
import com.doriyamedia.feature.player.PlaybackSessionCallback
import com.doriyamedia.feature.player.PlaybackSessionOwner
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.DataOutputStream
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicReference
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@OptIn(UnstableApi::class)
@RunWith(AndroidJUnit4::class)
class PlaybackPlatformInstrumentedTest {
  @Test
  fun manifestDeclaresMediaPlaybackForegroundService() {
    val context = InstrumentationRegistry.getInstrumentation().targetContext
    val pm = context.packageManager
    val service =
      pm.getServiceInfo(
        ComponentName(context, PlaybackService::class.java),
        PackageManager.ComponentInfoFlags.of(0),
      )
    assertEquals(
      ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK,
      service.foregroundServiceType,
    )
    assertTrue(service.exported)
  }

  @Test
  fun manifestDeclaresPictureInPictureSupport() {
    val context = InstrumentationRegistry.getInstrumentation().targetContext
    val activity =
      context.packageManager.getActivityInfo(
        ComponentName(context, MainActivity::class.java),
        PackageManager.ComponentInfoFlags.of(0),
      )
    assertTrue(
      // ActivityInfo.FLAG_SUPPORTS_PICTURE_IN_PICTURE is not public API.
      activity.flags and 0x400000 != 0,
    )
  }

  @Test
  fun mediaSessionHostPublishesOneSessionAndSupportsCoreTransportCommands() {
    val instrumentation = InstrumentationRegistry.getInstrumentation()
    val context = instrumentation.targetContext
    val playerRef = AtomicReference<ExoPlayer>()
    val sessionRef = AtomicReference<MediaSession>()
    val host = AndroidPlaybackSessionHost(context)
    instrumentation.runOnMainSync {
      val player = ExoPlayer.Builder(context).build()
      val session = MediaSession.Builder(context, player).build()
      playerRef.set(player)
      sessionRef.set(session)
      host.attach(session)
    }
    val session = checkNotNull(sessionRef.get())
    val controllerFuture = MediaController.Builder(context, session.token).buildAsync()
    try {
      assertSame(session, PlaybackSessionRegistry.current())
      val active = controllerFuture.get(5, TimeUnit.SECONDS)
      instrumentation.runOnMainSync {
        assertTrue(active.availableCommands.contains(Player.COMMAND_PLAY_PAUSE))
        assertTrue(
          active.availableCommands.contains(Player.COMMAND_SET_MEDIA_ITEM),
        )
      }
    } finally {
      instrumentation.runOnMainSync {
        MediaController.releaseFuture(controllerFuture)
        host.detach(session)
        session.release()
        playerRef.get().release()
      }
      assertNull(PlaybackSessionRegistry.current())
    }
  }

  @Test
  fun stoppingTheServiceDoesNotReleaseTheActivityOwnedPlayback() {
    val instrumentation = InstrumentationRegistry.getInstrumentation()
    val context = instrumentation.targetContext
    val playerRef = AtomicReference<ExoPlayer>()
    var released = false
    val owner =
      object : PlaybackSessionOwner {
        override fun currentPlayerIdentity(): Any? = playerRef.get()

        override fun releaseCurrentPlayback(): Boolean {
          released = true
          return true
        }
      }
    val host = AndroidPlaybackSessionHost(context, owner = { owner })
    instrumentation.runOnMainSync {
      val player = ExoPlayer.Builder(context).build()
      val session = MediaSession.Builder(context, player).build()
      playerRef.set(player)
      host.attach(session)
    }

    val session = checkNotNull(PlaybackSessionRegistry.current())
    try {
      assertSame(session, PlaybackSessionRegistry.current())
      context.stopService(android.content.Intent(context, PlaybackService::class.java))
      instrumentation.waitForIdleSync()
      assertEquals(false, released)
      assertSame(session, PlaybackSessionRegistry.current())
    } finally {
      instrumentation.runOnMainSync {
        host.detach(session)
        session.release()
        playerRef.get().release()
      }
    }
  }

  @Test
  fun activeSessionPostsAForegroundMediaNotification() {
    val instrumentation = InstrumentationRegistry.getInstrumentation()
    val context = instrumentation.targetContext
    grantNotificationPermission(instrumentation, context.packageName)
    val mediaFile = writeSilentWav(context)

    val playerRef = AtomicReference<ExoPlayer>()
    val sessionRef = AtomicReference<MediaSession>()
    val host = AndroidPlaybackSessionHost(context)
    instrumentation.runOnMainSync {
      val player =
        ExoPlayer.Builder(context).build().apply {
          setMediaItem(MediaItem.fromUri(Uri.fromFile(mediaFile)))
          prepare()
          playWhenReady = true
        }
      val session = MediaSession.Builder(context, player).build()
      playerRef.set(player)
      sessionRef.set(session)
      host.attach(session)
    }

    val session = checkNotNull(sessionRef.get())
    try {
      val manager = checkNotNull(context.getSystemService(NotificationManager::class.java))
      val deadline = SystemClock.uptimeMillis() + 10_000
      var foregroundNotification = false
      while (SystemClock.uptimeMillis() < deadline) {
        foregroundNotification =
          manager.activeNotifications.any { record ->
            record.notification.flags and Notification.FLAG_FOREGROUND_SERVICE != 0
          }
        if (foregroundNotification) break
        SystemClock.sleep(100)
      }
      assertTrue(
        "MediaSessionService did not post a foreground media notification",
        foregroundNotification,
      )
    } finally {
      instrumentation.runOnMainSync {
        host.detach(session)
        session.release()
        playerRef.get().release()
      }
      mediaFile.delete()
    }
  }

  @Test
  fun trustedControllerStopCommandRequestsAnOwnerRelease() {
    val instrumentation = InstrumentationRegistry.getInstrumentation()
    val context = instrumentation.targetContext
    val playerRef = AtomicReference<ExoPlayer>()
    val sessionRef = AtomicReference<MediaSession>()
    val released = CountDownLatch(1)
    val owner =
      object : PlaybackSessionOwner {
        override fun currentPlayerIdentity(): Any? = playerRef.get()

        override fun releaseCurrentPlayback(): Boolean {
          released.countDown()
          return true
        }
      }
    val host = AndroidPlaybackSessionHost(context, owner = { owner })
    instrumentation.runOnMainSync {
      val player = ExoPlayer.Builder(context).build()
      val session =
        MediaSession.Builder(context, player)
          .setCallback(
            PlaybackSessionCallback(
              ownPackageName = context.packageName,
              onStop = owner::releaseCurrentPlayback,
            ),
          )
          .build()
      playerRef.set(player)
      sessionRef.set(session)
      host.attach(session)
    }

    val session = checkNotNull(sessionRef.get())
    val controllerFuture = MediaController.Builder(context, session.token).buildAsync()
    try {
      val controller = controllerFuture.get(5, TimeUnit.SECONDS)
      val commands =
        instrumentation.runOnMainSyncWithResult {
          controller.availableCommands
        }
      assertTrue(commands.contains(Player.COMMAND_STOP))
      instrumentation.runOnMainSync {
        controller.stop()
      }
      assertTrue(
        "Stop command did not reach the playback owner",
        released.await(5, TimeUnit.SECONDS),
      )
    } finally {
      instrumentation.runOnMainSync {
        MediaController.releaseFuture(controllerFuture)
        host.detach(session)
        session.release()
        playerRef.get().release()
      }
    }
  }

  private fun grantNotificationPermission(
    instrumentation: Instrumentation,
    packageName: String,
  ) {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
      instrumentation.uiAutomation.grantRuntimePermission(
        packageName,
        Manifest.permission.POST_NOTIFICATIONS,
      )
    }
  }

  private fun <T> Instrumentation.runOnMainSyncWithResult(block: () -> T): T {
    val result = AtomicReference<T>()
    runOnMainSync { result.set(block()) }
    return checkNotNull(result.get())
  }

  private fun writeSilentWav(context: android.content.Context): File {
    val sampleRate = 8_000
    val seconds = 5
    val dataSize = sampleRate * seconds * 2
    val file = File(context.cacheDir, "a3-silence.wav")
    DataOutputStream(file.outputStream().buffered()).use { out ->
      fun le16(value: Int) {
        out.write(value and 0xff)
        out.write((value shr 8) and 0xff)
      }
      fun le32(value: Int) {
        le16(value and 0xffff)
        le16((value shr 16) and 0xffff)
      }
      out.writeBytes("RIFF")
      le32(36 + dataSize)
      out.writeBytes("WAVE")
      out.writeBytes("fmt ")
      le32(16)
      le16(1)
      le16(1)
      le32(sampleRate)
      le32(sampleRate * 2)
      le16(2)
      le16(16)
      out.writeBytes("data")
      le32(dataSize)
      val silence = ByteArray(8_192)
      var remaining = dataSize
      while (remaining > 0) {
        val chunk = minOf(silence.size, remaining)
        out.write(silence, 0, chunk)
        remaining -= chunk
      }
    }
    return file
  }
}

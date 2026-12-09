package com.doriyamedia.feature.player

import androidx.media3.common.Player
import com.doriyamedia.core.network.PlaybackTransportKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Assert.assertThrows
import org.junit.Test

class PlaybackLeaseTest {
  private val identity =
    PlaybackIdentity(
      fileId = 42,
      deviceId = "dev_1",
      admittedTransports = PlaybackTransportKind.ORDERED_WITH_DASH_MERGE,
    )

  @Test
  fun activityRecreationReusesTheLivePlaybackModel() {
    var created = 0
    var closed = 0
    val lease = PlaybackLease({ created += 1; Any() }) { closed += 1 }

    val first = lease.acquire(identity)
    val second = lease.acquire(identity)

    assertSame(first, second)
    assertEquals(1, created)
    assertEquals(0, closed)
  }

  @Test
  fun onlyAnExplicitStopReleasesWhenThePlayerSurfaceDisposes() {
    var created = 0
    var closed = 0
    val lease = PlaybackLease({ created += 1; Any() }) { closed += 1 }
    val active = lease.acquire(identity)

    // Compose onDispose without a stop request must not release.
    assertEquals(0, closed)
    lease.release(active)
    assertEquals(1, closed)
    assertEquals(1, created)
  }

  @Test
  fun navigatingAwayAndBackKeepsTheSameMediaAlive() {
    var created = 0
    var closed = 0
    val lease = PlaybackLease({ created += 1; Any() }) { closed += 1 }

    val active = lease.acquire(identity)
    // A Compose surface detach/re-attach has no release call.
    val reattached = lease.acquire(identity)

    assertSame(active, reattached)
    assertEquals(1, created)
    assertEquals(0, closed)
  }

  @Test
  fun explicitStopReleasesExactlyOnceAndNextPlaybackCreatesFreshState() {
    var created = 0
    var closed = 0
    val lease = PlaybackLease({ created += 1; Any() }) { closed += 1 }

    val first = lease.acquire(identity)
    lease.release(first)
    lease.release(first)
    val second = lease.acquire(identity)

    assertNotSame(first, second)
    assertEquals(2, created)
    assertEquals(1, closed)
  }

  @Test
  fun switchingMediaClosesThePreviousPlayerBeforeCreatingTheNext() {
    val events = mutableListOf<String>()
    val lease =
      PlaybackLease(
        create = { next ->
          events += "create:${next.fileId}"
          Any()
        },
        close = { events += "close" },
      )

    lease.acquire(identity)
    lease.acquire(identity.copy(fileId = 43))
    lease.closeAll()

    assertEquals(listOf("create:42", "close", "create:43", "close"), events)
    assertTrue(lease.isEmpty())
  }

  @Test
  fun failedReplacementClosesTheOldPlayerAndDoesNotCacheAFailedCreate() {
    var closes = 0
    var creates = 0
    val lease =
      PlaybackLease<Any>(
        create = {
          creates += 1
          if (creates == 2) error("construction failed") else Any()
        },
        close = { closes += 1 },
      )
    val old = lease.acquire(identity)

    assertThrows(IllegalStateException::class.java) {
      lease.acquire(identity.copy(fileId = 43))
    }

    assertEquals(1, closes)
    assertTrue(lease.isEmpty())
    assertEquals(null, lease.current())
    assertNotSame(old, lease.current())
  }

  @Test
  fun nonPlayingTaskRemovalReleasesTheActivePlayer() {
    assertEquals(TaskRemovalAction.Release, playbackPresenceAction(null))
    assertEquals(TaskRemovalAction.Release, playbackPresenceAction(false, false))
    assertEquals(TaskRemovalAction.Pause, playbackPresenceAction(true, false))
    assertEquals(TaskRemovalAction.Pause, playbackPresenceAction(false, true))
    assertEquals(TaskRemovalAction.Pause, playbackPresenceAction(true, true))
  }

  @Test
  fun explicitStopUsesTheOwnerReleasePathWhileOtherCommandsPassThrough() {
    assertEquals(PlaybackCommandAction.Stop, playbackCommandAction(Player.COMMAND_STOP))
    assertEquals(
      PlaybackCommandAction.PassThrough,
      playbackCommandAction(Player.COMMAND_PLAY_PAUSE),
    )
  }

  @Test
  fun releaseRunsStopBeforeClosingTheSameLeaseOnlyOnce() {
    val events = mutableListOf<String>()
    val lease =
      PlaybackLease(
        create = { Any() },
        close = { events += "close" },
      )
    val active = lease.acquire(identity)

    lease.release(active) {
      events += "stop"
      events += "close"
    }
    lease.release(active) { events += "close-again" }

    assertEquals(listOf("stop", "close"), events)
    assertTrue(lease.isEmpty())
  }
}

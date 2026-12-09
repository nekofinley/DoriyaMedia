package com.doriyamedia.core.player

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ProgressWriteQueueTest {
  @Test
  fun pendingSamplesAreCoalescedToTheNewestPosition() = runTest {
    val written = mutableListOf<Long>()
    val queue =
      ProgressWriteQueue(this) { sample ->
        written += sample.positionMs
      }

    queue.submit(sample(1_000))
    queue.submit(sample(2_000))
    advanceUntilIdle()
    queue.close()
    advanceUntilIdle()

    assertEquals(listOf(2_000L), written)
  }

  @Test
  fun inFlightWriteCompletesBeforeTheNextNewestSample() = runTest {
    val started = CompletableDeferred<Unit>()
    val release = CompletableDeferred<Unit>()
    val written = mutableListOf<Long>()
    val queue =
      ProgressWriteQueue(this) { sample ->
        if (sample.positionMs == 1_000L) {
          started.complete(Unit)
          release.await()
        }
        written += sample.positionMs
      }

    queue.submit(sample(1_000))
    started.await()
    queue.submit(sample(2_000))
    release.complete(Unit)
    advanceUntilIdle()
    queue.close()
    advanceUntilIdle()

    assertEquals(listOf(1_000L, 2_000L), written)
  }

  @Test
  fun closeDrainsSubmittedFinalSampleAndRejectsLaterSubmissions() = runTest {
    val started = CompletableDeferred<Unit>()
    val release = CompletableDeferred<Unit>()
    val written = mutableListOf<Long>()
    val queue =
      ProgressWriteQueue(this) { sample ->
        if (sample.positionMs == 1_000L) {
          started.complete(Unit)
          release.await()
        }
        written += sample.positionMs
      }

    queue.submit(sample(1_000))
    started.await()
    queue.submit(sample(2_000))
    queue.close()
    queue.submit(sample(3_000))
    release.complete(Unit)
    advanceUntilIdle()

    assertEquals(listOf(1_000L, 2_000L), written)
  }

  private fun sample(positionMs: Long) =
    ProgressSample(
      fileId = 123,
      positionMs = positionMs,
      durationMs = 10_000,
    )
}

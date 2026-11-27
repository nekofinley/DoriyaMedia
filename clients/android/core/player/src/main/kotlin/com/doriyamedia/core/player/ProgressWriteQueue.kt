package com.doriyamedia.core.player

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch

/**
 * Serializes progress writes and coalesces pending samples to the newest one.
 * A slow older request can therefore never overwrite a newer position.
 */
class ProgressWriteQueue(
  scope: CoroutineScope,
  private val write: suspend (ProgressSample) -> Unit,
) {
  private val queue = Channel<ProgressSample>(capacity = Channel.CONFLATED)

  init {
    scope.launch {
      for (sample in queue) {
        try {
          write(sample)
        } catch (cancelled: CancellationException) {
          throw cancelled
        } catch (_: Throwable) {
          // Progress is best effort; the next sample still gets a chance.
        }
      }
    }
  }

  fun submit(sample: ProgressSample) {
    queue.trySend(sample)
  }

  fun close() {
    queue.close()
  }
}

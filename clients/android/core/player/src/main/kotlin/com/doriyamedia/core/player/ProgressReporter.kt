package com.doriyamedia.core.player

data class ProgressSample(
  val fileId: Long,
  val positionMs: Long,
  val durationMs: Long,
) {
  val positionSeconds: Double
    get() = positionMs / 1000.0

  val durationSeconds: Double
    get() = durationMs / 1000.0
}

/**
 * Collects playback positions and decides when a write is due. This class does
 * no I/O; the UI/ViewModel owns persistence and can pause/resume reporting with
 * the app lifecycle.
 */
class ProgressReporter(
  private val fileId: Long,
  private val minIntervalMs: Long = 10_000,
  private val completionThresholdMs: Long = 30_000,
) {
  private var lastWrittenMs: Long = Long.MIN_VALUE
  private var lastSample: ProgressSample? = null

  init {
    require(fileId > 0) { "fileId must be positive" }
    require(minIntervalMs > 0) { "minIntervalMs must be positive" }
    require(completionThresholdMs >= 0) { "completionThresholdMs must not be negative" }
  }

  fun observe(
    positionMs: Long,
    durationMs: Long,
    nowMs: Long = System.currentTimeMillis(),
  ): ProgressSample? {
    if (durationMs <= 0 || positionMs < 0) return null
    val position = positionMs.coerceAtMost(durationMs)
    val complete =
      durationMs - position <= completionThresholdMs && position == durationMs
    val sample =
      ProgressSample(
        fileId = fileId,
        positionMs = position,
        durationMs = durationMs,
      )
    if (sample == lastSample) {
      return null
    }
    if (sample.positionMs <= 0) {
      return null
    }
    if (
      !complete &&
        lastWrittenMs != Long.MIN_VALUE &&
        nowMs - lastWrittenMs < minIntervalMs
    ) {
      return null
    }
    lastWrittenMs = nowMs
    lastSample = sample
    return sample
  }

  fun flush(positionMs: Long, durationMs: Long): ProgressSample? {
    if (durationMs <= 0) return null
    val position = positionMs.coerceIn(0, durationMs)
    if (position <= 0) return null
    lastWrittenMs = System.currentTimeMillis()
    return ProgressSample(fileId, position, durationMs).also { lastSample = it }
  }
}

package com.doriyamedia.core.player

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ProgressReporterTest {
  @Test
  fun positionsAreClampedAndWritesAreThrottled() {
    val reporter = ProgressReporter(fileId = 7, minIntervalMs = 10_000)

    assertNull(reporter.observe(positionMs = 0, durationMs = 120_000, nowMs = 1_000))
    assertEquals(10_000L, reporter.observe(10_000, 120_000, 10_000)?.positionMs)
    assertNull(reporter.observe(11_000, 120_000, 11_000))
    assertEquals(20_000L, reporter.observe(20_000, 120_000, 21_000)?.positionMs)
    assertEquals(120_000L, reporter.observe(130_000, 120_000, 22_000)?.positionMs)
  }

  @Test
  fun invalidDurationAndPositionAreNotEmitted() {
    val reporter = ProgressReporter(fileId = 7)
    assertNull(reporter.observe(-1, 100_000, 10_000))
    assertNull(reporter.observe(10_000, 0, 10_000))
    assertNull(reporter.observe(10_000, -1, 10_000))
  }

  @Test
  fun flushReturnsBoundedSampleForUpperLayerWrite() {
    val reporter = ProgressReporter(fileId = 9)
    val sample = reporter.flush(positionMs = 200_000, durationMs = 100_000)
    assertEquals(ProgressSample(9L, 100_000L, 100_000L), sample)
    assertNull(reporter.flush(0, 100_000))
    assertNull(reporter.flush(1_000, 0))
  }
}

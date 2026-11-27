package com.doriyamedia.feature.library

import com.doriyamedia.feature.library.ui.formatDuration
import com.doriyamedia.feature.library.ui.formatSize
import com.doriyamedia.feature.library.ui.parseGenres
import org.junit.Assert.assertEquals
import org.junit.Test

class FormattingTest {
  @Test
  fun durationIsCompact() {
    assertEquals("0:05", formatDuration(5.0))
    assertEquals("1:02:03", formatDuration(3723.0))
  }

  @Test
  fun sizeUsesDecimalUnits() {
    assertEquals("1.5 GB", formatSize(1_500_000_000))
    assertEquals("900 MB", formatSize(900_000_000))
  }

  @Test
  fun genresParsesJsonArrayAndToleratesGarbage() {
    assertEquals(listOf("Drama", "Mystery"), parseGenres("[\"Drama\",\"Mystery\"]"))
    assertEquals(emptyList<String>(), parseGenres("not json"))
    assertEquals(emptyList<String>(), parseGenres(null))
  }
}

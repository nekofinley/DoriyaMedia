package com.doriyamedia.core.player

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PlaybackErrorInspectorTest {
  @Test
  fun subtitleParserMessageIsRecognizedThroughWrappers() {
    val failure =
      IllegalStateException(
        "wrapper",
        IllegalArgumentException("androidx.media3.common.ParserException: SubtitleParser failed."),
      )

    assertTrue(PlaybackErrorInspector.isSubtitleParserFailure(failure))
  }

  @Test
  fun subtitleExtractorStackFrameIsRecognized() {
    val parserFrame =
      StackTraceElement(
        "androidx.media3.extractor.text.SubtitleExtractor",
        "read",
        "SubtitleExtractor.java",
        179,
      )
    val failure =
      IllegalStateException("parser failed").apply {
        stackTrace = arrayOf(parserFrame)
      }

    assertTrue(PlaybackErrorInspector.isSubtitleParserFailure(failure))
    assertFalse(
      PlaybackErrorInspector.isSubtitleParserFailure(
        IllegalStateException("decoder failed"),
      ),
    )
  }
}

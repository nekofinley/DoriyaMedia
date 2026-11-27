package com.doriyamedia.app

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class DiagnosticsRedactionTest {
  @Test
  fun redactsUrlsHeadersTokensAndMediaPaths() {
    val raw =
      """
      failed https://media.example.invalid/video.m3u8?token=abc123
      Authorization: Bearer abcdefghijklmnop
      Cookie: session-cookie-value
      X-Trace-Id: header-value-must-not-leak
      refresh_token=refresh-value-123
      ticket_id=pt_example_ticket
      media=C:\Users\alice\Videos\movie.mkv
      uri=file:///sdcard/Movies/movie.mkv
      content=content://media/external/video/42
      """.trimIndent()

    val redacted = LogRedactor.redact(raw)

    listOf(
      "https://",
      "media.example.invalid",
      "Bearer",
      "secret-value",
      "refresh-value-123",
      "header-value-must-not-leak",
      "pt_example_ticket",
      "Users",
      "movie.mkv",
      "sdcard",
      "content://",
    ).forEach { sensitive ->
      assertFalse("leaked $sensitive", redacted.contains(sensitive))
    }
    assertTrue(redacted.contains("[redacted-url]"))
    assertTrue(redacted.contains("[redacted-secret]"))
    assertTrue(redacted.contains("[redacted-path]"))
  }

  @Test
  fun crashRecordKeepsDiagnosticShapeWithoutSensitiveContent() {
    val error =
      IllegalStateException(
        "playback failed at https://cdn.example.invalid/a.m3u8?token=xyz and " +
          "C:\\Users\\alice\\movie.mkv",
      )
    val record =
      CrashRecord.build(
        threadName = "main",
        error = error,
        appVersion = "0.1.0",
        sdkInt = 37,
        timestamp = "2026-11-28T00:00:00Z",
      )

    assertTrue(record.contains("exception=java.lang.IllegalStateException"))
    assertTrue(record.contains("androidApi=37"))
    assertTrue(record.contains("timestamp=2026-11-28T00:00:00Z"))
    assertFalse(record.contains("cdn.example.invalid"))
    assertFalse(record.contains("Users"))
    assertFalse(record.contains("token=xyz"))
    assertFalse(record.contains("movie.mkv"))
  }
}

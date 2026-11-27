package com.doriyamedia.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class DiagnosticsInstrumentedTest {
  @Test
  fun crashRecordIsWrittenToPrivateStorageAndRedacted() {
    val context = InstrumentationRegistry.getInstrumentation().targetContext
    val reporter = LocalCrashReporter(context, "0.1.0")
    val file = reporter.write(
      "main",
      IllegalStateException(
        "failed https://media.example.invalid/a.m3u8?token=abc123 " +
          "C:\\Users\\alice\\movie.mkv",
      ),
    )
    try {
      assertTrue(file.isFile)
      assertTrue(file.absolutePath.startsWith(context.filesDir.absolutePath))
      val text = file.readText()
      assertTrue(text.contains("exception=java.lang.IllegalStateException"))
      assertFalse(text.contains("media.example.invalid"))
      assertFalse(text.contains("token=abc123"))
      assertFalse(text.contains("Users\\alice"))
      assertFalse(text.contains("movie.mkv"))
    } finally {
      file.delete()
    }
  }

  @Test
  fun diagnosticsExportContainsMetricsButNoSecretOrUrlFields() {
    val context = InstrumentationRegistry.getInstrumentation().targetContext
    File(context.filesDir, "diagnostics/last-crash.txt").delete()

    val report = DiagnosticsReport.build(context)

    assertTrue(report.contains("appVersion="))
    assertTrue(report.contains("androidApi="))
    assertTrue(report.contains("storageAvailableMb="))
    assertTrue(report.contains("batteryPercent="))
    assertFalse(report.contains("https://"))
    assertFalse(report.contains("refresh_token"))
    assertFalse(report.contains("serverUrl"))
  }
}

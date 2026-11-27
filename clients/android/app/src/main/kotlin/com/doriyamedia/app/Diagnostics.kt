package com.doriyamedia.app

import android.content.Context
import android.content.Intent
import android.os.BatteryManager
import android.os.Build
import android.os.PowerManager
import android.os.StatFs
import java.io.File
import java.time.Instant

/**
 * Removes credentials and source locations from text before it is written to
 * the local crash record or shown in the diagnostics export.
 */
object LogRedactor {
  private val replacements =
    listOf(
      Regex("""(?i)\b(?:authorization|cookie|set-cookie|x-api-key)\s*:\s*[^\r\n]+""") to
        "[redacted-header]",
      Regex("""(?im)^(?:> )?[A-Za-z0-9!#$%&'*+^_`|~-]+:[ \t]+.*$""") to
        "[redacted-header]",
      Regex(
        """(?i)\b(?:access[_-]?token|refresh[_-]?token|id[_-]?token|token|ticket[_-]?id|ticket|secret|device[_-]?code|code[_-]?verifier)\b\s*[:=]\s*["']?[^\s"'&,;}]+""",
      ) to "[redacted-secret]",
      Regex("""(?i)\b(?:bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}""") to
        "[redacted-secret]",
      Regex("""(?i)\b(?:https?|rtsp)://[^\s"'<>]+""") to "[redacted-url]",
      Regex("""(?i)\bfile://[^\s"'<>]+""") to "[redacted-path]",
      Regex("""(?i)\bcontent://[^\s"'<>]+""") to "[redacted-path]",
      Regex("""(?i)\b[a-z]:\\(?:[^\\\s"'<>]+\\)*[^\\\s"'<>]*""") to
        "[redacted-path]",
      Regex("""(?i)(?:/storage/|/sdcard/|/mnt/|/data/)[^\s"'<>]+""") to
        "[redacted-path]",
      Regex("""\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b""") to
        "[redacted-token]",
      Regex("""\b(?:[A-Fa-f0-9]{32,}|[A-Za-z0-9_-]{40,})\b""") to
        "[redacted-token]",
    )

  fun redact(raw: String, maxChars: Int = MAX_CHARS): String {
    var text = raw.replace("\r\n", "\n").replace('\u0000', ' ')
    for ((pattern, replacement) in replacements) {
      text = pattern.replace(text, replacement)
    }
    return text.take(maxChars)
  }

  private const val MAX_CHARS = 32_768
}

object CrashRecord {
  fun build(
    threadName: String,
    error: Throwable,
    appVersion: String,
    sdkInt: Int,
    timestamp: String = Instant.now().toString(),
  ): String =
    buildString {
      appendLine("timestamp=$timestamp")
      appendLine("appVersion=$appVersion")
      appendLine("androidApi=$sdkInt")
      appendLine("thread=${LogRedactor.redact(threadName, 256)}")
      appendLine("exception=${error.javaClass.name}")
      appendLine("message=${LogRedactor.redact(error.message.orEmpty(), 2_048)}")
      append("stack=")
      append(LogRedactor.redact(error.stackTraceToString(), 24_576))
    }
}

class LocalCrashReporter(
  private val context: Context,
  private val appVersion: String,
) {
  fun install() {
    val previous = Thread.getDefaultUncaughtExceptionHandler()
    Thread.setDefaultUncaughtExceptionHandler { thread, error ->
      runCatching { write(thread.name, error) }
      if (previous != null) {
        previous.uncaughtException(thread, error)
      } else {
        android.os.Process.killProcess(android.os.Process.myPid())
      }
    }
  }

  internal fun write(threadName: String, error: Throwable): File {
    val file = File(context.filesDir, "diagnostics/last-crash.txt")
    file.parentFile?.mkdirs()
    file.writeText(
      CrashRecord.build(
        threadName = threadName,
        error = error,
        appVersion = appVersion,
        sdkInt = Build.VERSION.SDK_INT,
      ),
      Charsets.UTF_8,
    )
    return file
  }
}

object DiagnosticsReport {
  fun build(context: Context): String {
    val stat = StatFs(context.filesDir.absolutePath)
    val battery =
      context.registerReceiver(
        null,
        IntentFilterFactory.batteryChanged(),
      )
    val level = battery?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
    val scale = battery?.getIntExtra(BatteryManager.EXTRA_SCALE, -1) ?: -1
    val percent =
      if (level >= 0 && scale > 0) ((level * 100f) / scale).toInt() else -1
    val status = battery?.getIntExtra(BatteryManager.EXTRA_STATUS, -1) ?: -1
    val charging =
      status == BatteryManager.BATTERY_STATUS_CHARGING ||
        status == BatteryManager.BATTERY_STATUS_FULL
    val powerSave =
      context.getSystemService(PowerManager::class.java)?.isPowerSaveMode == true
    val crash = File(context.filesDir, "diagnostics/last-crash.txt")
      .takeIf { it.isFile }
      ?.readText(Charsets.UTF_8)
      ?.let { LogRedactor.redact(it) }

    return buildString {
      appendLine("DoriyaMedia Android diagnostics")
      appendLine("generated=${Instant.now()}")
      appendLine("appVersion=$appVersion")
      appendLine("androidApi=${Build.VERSION.SDK_INT}")
      appendLine("abi=${Build.SUPPORTED_ABIS.firstOrNull() ?: "unknown"}")
      appendLine("storageAvailableMb=${stat.availableBytes / (1024 * 1024)}")
      appendLine("storageTotalMb=${stat.totalBytes / (1024 * 1024)}")
      appendLine("batteryPercent=$percent")
      appendLine("batteryCharging=$charging")
      appendLine("powerSaveMode=$powerSave")
      appendLine("lastCrash=${if (crash.isNullOrBlank()) "none" else "present"}")
      if (!crash.isNullOrBlank()) {
        appendLine("lastCrashRecord:")
        append(crash)
      }
    }
  }

  fun share(context: Context): Boolean {
    val intent =
      Intent(Intent.ACTION_SEND)
        .setType("text/plain")
        .putExtra(Intent.EXTRA_SUBJECT, "DoriyaMedia Android diagnostics")
        .putExtra(Intent.EXTRA_TEXT, build(context))
    val chooser =
      Intent.createChooser(intent, "导出脱敏诊断")
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    return runCatching {
      context.startActivity(chooser)
      true
    }.getOrDefault(false)
  }

  private val appVersion: String
    get() = BuildConfig.CLIENT_VERSION

  private object IntentFilterFactory {
    fun batteryChanged() = android.content.IntentFilter(Intent.ACTION_BATTERY_CHANGED)
  }
}

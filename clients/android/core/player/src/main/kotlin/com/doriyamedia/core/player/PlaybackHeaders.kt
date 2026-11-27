package com.doriyamedia.core.player

import java.net.URI
import java.net.URISyntaxException
import java.util.Locale

class PlaybackHeaderException(message: String) : IllegalArgumentException(message)

/**
 * Header validation for every player request. Values are deliberately rejected
 * without echoing them, so a malformed ticket cannot leak a capability into a
 * log or an exception message.
 */
object PlaybackHeaders {
  private const val MAX_HEADER_COUNT = 5

  private data class HeaderRule(val canonicalName: String, val maxValueLength: Int)

  private val rules =
    listOf(
        HeaderRule("Referer", 2048),
        HeaderRule("Origin", 512),
        HeaderRule("User-Agent", 512),
        HeaderRule("Accept", 512),
        HeaderRule("Accept-Language", 256),
      )
      .associateBy { it.canonicalName.lowercase(Locale.ROOT) }

  fun sanitize(input: Map<String, String>): Map<String, String> {
    if (input.size > MAX_HEADER_COUNT) {
      throw PlaybackHeaderException("Too many playback headers")
    }

    val output = linkedMapOf<String, String>()
    for ((rawName, rawValue) in input) {
      val name = rawName.trim()
      val rule =
        rules[name.lowercase(Locale.ROOT)]
          ?: throw PlaybackHeaderException("Playback header name is not allowlisted")
      if (output.containsKey(rule.canonicalName)) {
        throw PlaybackHeaderException("Duplicate playback header")
      }
      val value = rawValue.trim()
      validateValue(rule, value)
      output[rule.canonicalName] = value
    }
    return output.toMap()
  }

  fun names(input: Map<String, String>): String =
    sanitize(input).keys.sorted().joinToString(",").ifEmpty { "none" }

  private fun validateValue(rule: HeaderRule, value: String) {
    if (value.isEmpty()) {
      throw PlaybackHeaderException("Playback header value is empty")
    }
    if (value.length > rule.maxValueLength) {
      throw PlaybackHeaderException("Playback header value is too long")
    }
    if (value.any { it.isISOControl() || it.code !in 0x20..0x7E }) {
      throw PlaybackHeaderException("Playback header value is not printable ASCII")
    }
    when (rule.canonicalName) {
      "Referer" -> validateReferer(value)
      "Origin" -> validateOrigin(value)
    }
  }

  private fun validateReferer(value: String) {
    val uri = parseUri(value)
    if (
      uri.scheme?.lowercase(Locale.ROOT) !in setOf("http", "https") ||
        uri.host.isNullOrBlank() ||
        uri.rawUserInfo != null ||
        uri.rawFragment != null ||
        uri.port == 0 ||
        uri.port > 65535
    ) {
      throw PlaybackHeaderException("Invalid Referer header")
    }
  }

  private fun validateOrigin(value: String) {
    val uri = parseUri(value)
    if (
      uri.scheme?.lowercase(Locale.ROOT) !in setOf("http", "https") ||
        uri.host.isNullOrBlank() ||
        uri.rawUserInfo != null ||
        !uri.rawPath.isNullOrEmpty() ||
        uri.rawQuery != null ||
        uri.rawFragment != null ||
        uri.port == 0 ||
        uri.port > 65535
    ) {
      throw PlaybackHeaderException("Invalid Origin header")
    }
  }

  private fun parseUri(value: String): URI =
    try {
      URI(value)
    } catch (_: URISyntaxException) {
      throw PlaybackHeaderException("Invalid playback header URL")
    }
}

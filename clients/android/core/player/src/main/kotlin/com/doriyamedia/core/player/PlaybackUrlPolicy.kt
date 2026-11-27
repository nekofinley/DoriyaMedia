package com.doriyamedia.core.player

import com.doriyamedia.core.network.PlaybackTransportKind
import java.net.URI
import java.net.URISyntaxException
import java.util.Locale

class PlaybackUrlException(message: String) : IllegalArgumentException(message)

object PlaybackUrlPolicy {
  private const val MAX_URL_LENGTH = 4096

  fun validate(rawUrl: String, kind: PlaybackTransportKind): URI {
    val value = rawUrl.trim()
    if (value.isEmpty() || value.length > MAX_URL_LENGTH) {
      throw PlaybackUrlException("Playback URL is empty or too long")
    }
    if (value.any { it.isISOControl() || it.isWhitespace() }) {
      throw PlaybackUrlException("Playback URL contains whitespace or control characters")
    }
    val uri =
      try {
        URI(value)
      } catch (_: URISyntaxException) {
        throw PlaybackUrlException("Playback URL is invalid")
      }
    if (!uri.isAbsolute || !uri.scheme.equals("https", ignoreCase = true)) {
      throw PlaybackUrlException("Playback URL must use HTTPS")
    }
    if (uri.host.isNullOrBlank()) {
      throw PlaybackUrlException("Playback URL has no valid host")
    }
    if (uri.rawUserInfo != null) {
      throw PlaybackUrlException("Playback URL must not contain user information")
    }
    if (uri.rawFragment != null) {
      throw PlaybackUrlException("Playback URL must not contain a fragment")
    }
    if (uri.port == 0 || uri.port > 65535) {
      throw PlaybackUrlException("Playback URL has an invalid port")
    }

    if (requiresPublicDns(kind)) {
      PlaybackDns.requirePublicLiteral(uri.host)
    }
    return uri.normalize()
  }

  /**
   * Server transports are allowed to use LAN/private media hosts. Direct media
   * is the only mode with a public-address restriction.
   */
  fun requiresPublicDns(kind: PlaybackTransportKind): Boolean =
    kind == PlaybackTransportKind.DIRECT_HTTP ||
      kind == PlaybackTransportKind.DIRECT_DASH

  internal fun canonicalOrigin(uri: URI): String {
    require(uri.host != null)
    val scheme = uri.scheme.lowercase(Locale.ROOT)
    val host = uri.host.lowercase(Locale.ROOT)
    val port =
      when {
        uri.port >= 0 -> uri.port
        scheme == "https" -> 443
        scheme == "http" -> 80
        else -> -1
      }
    return "$scheme://$host:$port"
  }

}

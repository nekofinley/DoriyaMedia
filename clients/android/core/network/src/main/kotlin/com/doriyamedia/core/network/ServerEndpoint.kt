package com.doriyamedia.core.network

import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull

/**
 * A validated server base URL. User info, query strings and fragments are
 * rejected so they can never end up in a request or a log line.
 */
class ServerEndpoint private constructor(
  val base: HttpUrl,
) {
  val display: String = base.toString().trimEnd('/')

  fun url(path: String): HttpUrl {
    require(path.startsWith('/') && !path.startsWith("//") && !path.contains('#')) {
      "Invalid fixed API path."
    }
    val segments = path.trimStart('/').split('/').filter { it.isNotEmpty() }
    val builder = base.newBuilder()
    segments.forEach(builder::addPathSegment)
    return builder.build()
  }

  override fun toString(): String = display

  companion object {
    const val MAX_LENGTH = 2048

    /**
     * @param allowDevHttp permits plain HTTP for loopback hosts and the
     * Android emulator host alias. Production builds must pass false.
     */
    fun parse(raw: String, allowDevHttp: Boolean): ServerEndpoint {
      if (raw != raw.trim()) throw invalidUrl()
      val trimmed = raw.trim()
      if (trimmed.isEmpty() || trimmed.length > MAX_LENGTH) throw invalidUrl()
      if (trimmed.any { it.isISOControl() }) throw invalidUrl()

      val url = trimmed.toHttpUrlOrNull() ?: throw invalidUrl()
      if (url.username.isNotEmpty() || hasUserInfo(url) || url.query != null || url.fragment != null) {
        throw invalidUrl()
      }
      if (url.host.isEmpty()) throw invalidUrl()
      if (url.scheme != "https" && url.scheme != "http") throw invalidUrl()
      if (url.scheme == "http" && !(allowDevHttp && isDevelopmentHost(url))) {
        throw ApiException(
          code = "insecure_server_url",
          message = "正式服务器必须使用 HTTPS。",
          httpStatus = 0,
        )
      }

      val normalizedPath = url.encodedPath.trimEnd('/')
      val withPath = url.newBuilder()
        .encodedPath(if (normalizedPath.isEmpty()) "/" else normalizedPath)
        .query(null)
        .fragment(null)
        .build()
      return ServerEndpoint(withPath)
    }

    private fun hasUserInfo(url: HttpUrl): Boolean =
      url.toString().substringAfter("://").substringBefore('/').contains('@')

    private fun isDevelopmentHost(url: HttpUrl): Boolean {
      val host = url.host.lowercase()
      return host == "localhost" || host == "127.0.0.1" || host == "::1" || host == "10.0.2.2"
    }

    private fun invalidUrl() = ApiException(
      code = "invalid_server_url",
      message = "服务器地址无效，请输入 https://host 形式的地址。",
      httpStatus = 0,
    )
  }
}

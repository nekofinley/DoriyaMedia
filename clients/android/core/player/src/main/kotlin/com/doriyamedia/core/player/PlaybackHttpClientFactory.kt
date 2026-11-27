package com.doriyamedia.core.player

import com.doriyamedia.core.network.PlaybackTransportKind
import java.net.Proxy
import okhttp3.CookieJar
import okhttp3.Dns
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.Interceptor
import okhttp3.OkHttpClient

object PlaybackHttpClientFactory {
  fun create(
    stream: StreamSpec,
    kind: PlaybackTransportKind,
    builder: OkHttpClient.Builder = OkHttpClient.Builder(),
    dns: Dns? = null,
  ): OkHttpClient {
    val url =
      stream.url.toHttpUrlOrNull()
        ?: throw PlaybackUrlException("Playback URL is invalid")
    PlaybackUrlPolicy.validate(stream.url, kind)
    require(url.scheme == "https") { "Playback URL must use HTTPS" }
    require(url.username.isEmpty() && url.password.isEmpty()) {
      "Playback URL must not contain user information"
    }
    val headers = PlaybackHeaders.sanitize(stream.headers)

    val effectiveDns =
      dns ?: if (PlaybackUrlPolicy.requiresPublicDns(kind)) {
        PlaybackDns.publicOnly()
      } else {
        Dns.SYSTEM
      }

    return builder
      .dns(effectiveDns)
      .proxy(Proxy.NO_PROXY)
      .cookieJar(CookieJar.NO_COOKIES)
      .followRedirects(false)
      .followSslRedirects(false)
      .retryOnConnectionFailure(false)
      .addInterceptor(SameOriginRedirectPolicy(url))
      .defaultRequestHeaders(headers)
      .sensitiveHeaderGuards()
      .build()
  }

  /**
   * Header values are attached here, not by a mutable global interceptor. The
   * redirect policy reuses the original request and therefore cannot acquire a
   * header from another stream.
   */
  private fun OkHttpClient.Builder.defaultRequestHeaders(
    headers: Map<String, String>,
  ): OkHttpClient.Builder {
    if (headers.isEmpty()) {
      return this
    }
    return addInterceptor { chain ->
      val builder = chain.request().newBuilder()
      headers.forEach { (name, value) -> builder.header(name, value) }
      chain.proceed(builder.build())
    }
  }

  private fun OkHttpClient.Builder.sensitiveHeaderGuards(): OkHttpClient.Builder {
    val guard = Interceptor { chain ->
      val request = chain.request().newBuilder()
        .removeHeader("Authorization")
        .removeHeader("Cookie")
        .removeHeader("Proxy-Authorization")
        .build()
      chain.proceed(request)
    }
    return addInterceptor(guard).addNetworkInterceptor(guard)
  }
}

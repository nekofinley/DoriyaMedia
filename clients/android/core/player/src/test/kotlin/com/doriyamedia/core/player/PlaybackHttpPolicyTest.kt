package com.doriyamedia.core.player

import com.doriyamedia.core.network.PlaybackStream
import com.doriyamedia.core.network.PlaybackStreamRole
import com.doriyamedia.core.network.PlaybackTransportKind
import java.io.IOException
import java.net.InetAddress
import java.net.Proxy
import java.net.UnknownHostException
import java.util.concurrent.TimeUnit
import okhttp3.CookieJar
import okhttp3.Dns
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import okhttp3.tls.HandshakeCertificates
import okhttp3.tls.HeldCertificate
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class PlaybackHttpPolicyTest {
  private lateinit var server: HttpsFixture
  private lateinit var redirectTarget: HttpsFixture

  @Before
  fun setUp() {
    server = HttpsFixture()
  }

  @After
  fun tearDown() {
    server.close()
    if (::redirectTarget.isInitialized) {
      redirectTarget.close()
    }
  }

  @Test
  fun allowlistedHeadersAreCanonicalizedAndSensitiveNamesAreRejected() {
    val headers =
      PlaybackHeaders.sanitize(
        linkedMapOf(
          "referer" to "https://player.example/watch?a=1",
          "ORIGIN" to "https://player.example",
          "user-agent" to "DoriyaMedia/1.0",
          "accept" to "*/*",
          "accept-language" to "zh-CN, en",
        ),
      )

    assertEquals(
      listOf("Referer", "Origin", "User-Agent", "Accept", "Accept-Language"),
      headers.keys.toList(),
    )
    listOf("Authorization", "Cookie", "Proxy-Authorization", "X-Source-Token").forEach {
      val failure =
        assertThrows(PlaybackHeaderException::class.java) {
          PlaybackHeaders.sanitize(mapOf(it to "secret-value"))
        }
      assertFalse(failure.message.orEmpty().contains("secret-value"))
    }
  }

  @Test
  fun unsafeHeaderValuesAndDuplicatesFailClosedWithoutEcho() {
    val cases =
      listOf(
        mapOf("Referer" to "https://player.example/中文"),
        mapOf("Origin" to "https://player.example/path"),
        mapOf("User-Agent" to "ok\r\nX-Injected: secret"),
        mapOf("Accept" to ""),
        mapOf("Accept" to "a".repeat(513)),
        linkedMapOf("Referer" to "https://a.example", "referer" to "https://b.example"),
      )
    cases.forEach { headers ->
      val failure =
        assertThrows(PlaybackHeaderException::class.java) {
          PlaybackHeaders.sanitize(headers)
        }
      assertFalse(failure.message.orEmpty().contains("secret"))
      assertFalse(failure.message.orEmpty().contains("http"))
    }
  }

  @Test
  fun productionClientDisablesCookiesProxyAndAutomaticRedirects() {
    val client =
      PlaybackHttpClientFactory.create(
        stream("https://media.example/video.mp4"),
        PlaybackTransportKind.DIRECT_HTTP,
      )

    assertSame(CookieJar.NO_COOKIES, client.cookieJar)
    assertSame(Proxy.NO_PROXY, client.proxy)
    assertFalse(client.followRedirects)
    assertFalse(client.followSslRedirects)
    assertFalse(client.retryOnConnectionFailure)
  }

  @Test
  fun sameOriginRedirectKeepsHeadersAndDropsInjectedCredentialHeaders() {
    server.server.enqueue(
      MockResponse()
        .setResponseCode(302)
        .setHeader("Location", "/final")
        .setHeader("Set-Cookie", "session=must-not-leak; Secure; Path=/"),
    )
    server.server.enqueue(MockResponse().setResponseCode(200).setBody("ok"))
    val url = server.url("/start").toString()
    val headers =
      mapOf(
        "Referer" to "https://player.example/watch",
        "Origin" to "https://player.example",
        "User-Agent" to "DoriyaMedia/1.0",
        "Accept" to "video/mp4",
        "Accept-Language" to "zh-CN",
      )
    val client =
      PlaybackHttpClientFactory.create(
        stream(url, headers),
        PlaybackTransportKind.SERVER_PROXY,
        server.trustedClientBuilder(),
        Dns.SYSTEM,
      )

    client.newCall(
      Request.Builder()
        .url(url)
        .header("Authorization", "Bearer must-not-leak")
        .header("Cookie", "must-not-leak=1")
        .get()
        .build(),
    ).execute().use {
      assertEquals(200, it.code)
    }

    val first = requireRequest(server.server)
    val second = requireRequest(server.server)
    assertEquals("/start", first.path)
    assertEquals("/final", second.path)
    headers.forEach { (name, value) ->
      assertEquals(value, second.getHeader(name))
    }
    assertNull(second.getHeader("Authorization"))
    assertNull(second.getHeader("Cookie"))
    assertNull(second.getHeader("Set-Cookie"))
  }

  @Test
  fun crossOriginRedirectIsRejectedBeforeTheTargetReceivesARequest() {
    redirectTarget = HttpsFixture()
    try {
      redirectTarget.server.enqueue(
        MockResponse().setResponseCode(200).setBody("must-not-be-reached"),
      )
      server.server.enqueue(
        MockResponse()
          .setResponseCode(302)
          .setHeader("Location", redirectTarget.url("/sink")),
      )
      val url = server.url("/start").toString()
      val client =
        PlaybackHttpClientFactory.create(
          stream(url),
          PlaybackTransportKind.SERVER_PROXY,
          server.trustedClientBuilder(),
          Dns.SYSTEM,
        )

      val failure =
        assertThrows(IOException::class.java) {
          client.newCall(Request.Builder().url(url).build()).execute().close()
        }

      assertEquals(SameOriginRedirectPolicy.REDIRECT_REJECTED, failure.message)
      assertEquals(1, server.server.requestCount)
      assertEquals(0, redirectTarget.server.requestCount)
    } finally {
      redirectTarget.close()
    }
  }

  @Test
  fun directHttpRejectsNonHttpsUserinfoAndPrivateDns() {
    listOf(
      "http://media.example/video.mp4",
      "https://user:pass@media.example/video.mp4",
      "https://127.0.0.1/video.mp4",
      "https://[::1]/video.mp4",
    ).forEach { url ->
      assertThrows(IllegalArgumentException::class.java) {
        PlaybackHttpClientFactory.create(
          stream(url),
          PlaybackTransportKind.DIRECT_HTTP,
          OkHttpClient.Builder(),
          Dns.SYSTEM,
        )
      }
    }

    val resolver =
      PlaybackDns.publicOnly(
        dnsReturning(
          listOf(
            InetAddress.getByName("8.8.8.8"),
            InetAddress.getByName("10.0.0.1"),
          ),
        ),
      )
    assertThrows(UnknownHostException::class.java) {
      resolver.lookup("media.example")
    }
  }

  @Test
  fun serverTransportsMayUseLanHostsButDirectMayNot() {
    val lan = "https://192.168.1.20/video.mp4"
    PlaybackUrlPolicy.validate(lan, PlaybackTransportKind.SERVER_PROXY)
    PlaybackUrlPolicy.validate(lan, PlaybackTransportKind.SERVER_HLS)
    assertThrows(PlaybackUrlException::class.java) {
      PlaybackUrlPolicy.validate(lan, PlaybackTransportKind.DIRECT_HTTP)
    }
    assertThrows(PlaybackUrlException::class.java) {
      PlaybackUrlPolicy.validate(lan, PlaybackTransportKind.DIRECT_DASH)
    }
  }

  @Test
  fun invalidDirectDashAndNonMuxedTransportsAreRejectedBySourceFactory() {
    val factory = PlaybackMediaSourceFactory { _, _ -> throw AssertionError("must not be used") }
    assertThrows(PlaybackSourceException::class.java) {
      factory.create(
        transport(
          kind = PlaybackTransportKind.DIRECT_DASH,
          streams = listOf(streamSpec("https://video.example/v.mp4", PlaybackStreamRole.VIDEO)),
        ),
      )
    }
    assertThrows(PlaybackSourceException::class.java) {
      factory.create(
        transport(
          streams = listOf(streamSpec("https://video.example/v.mp4", PlaybackStreamRole.VIDEO)),
        ),
      )
    }
  }

  private fun stream(url: String, headers: Map<String, String> = emptyMap()) =
    streamSpec(url, PlaybackStreamRole.MUXED, headers)

  private fun requireRequest(mock: MockWebServer): RecordedRequest =
    checkNotNull(mock.takeRequest(2, TimeUnit.SECONDS)) { "Expected request" }

  private fun dnsReturning(addresses: List<InetAddress>): Dns =
    object : Dns {
      override fun lookup(hostname: String): List<InetAddress> = addresses
    }
}

private class HttpsFixture : AutoCloseable {
  private val certificate =
    HeldCertificate.Builder()
      .commonName("127.0.0.1")
      .addSubjectAlternativeName("127.0.0.1")
      .build()

  val server =
    MockWebServer().also {
      val certificates =
        HandshakeCertificates.Builder()
          .heldCertificate(certificate)
          .build()
      it.useHttps(certificates.sslSocketFactory(), false)
      it.start()
    }

  fun url(path: String): okhttp3.HttpUrl =
    server.url(path).newBuilder().host("127.0.0.1").build()

  fun trustedClientBuilder(): OkHttpClient.Builder {
    val certificates =
      HandshakeCertificates.Builder()
        .addTrustedCertificate(certificate.certificate)
        .build()
    return OkHttpClient.Builder()
      .sslSocketFactory(certificates.sslSocketFactory(), certificates.trustManager)
      .connectTimeout(5, TimeUnit.SECONDS)
      .readTimeout(5, TimeUnit.SECONDS)
      .writeTimeout(5, TimeUnit.SECONDS)
  }

  override fun close() {
    server.shutdown()
  }
}

internal fun streamSpec(
  url: String,
  role: PlaybackStreamRole = PlaybackStreamRole.MUXED,
  headers: Map<String, String> = emptyMap(),
  mime: String = if (url.endsWith(".m3u8")) {
    "application/vnd.apple.mpegurl"
  } else {
    "video/mp4"
  },
  range: Boolean = true,
): PlaybackStream =
  PlaybackStream(
    role = role,
    url = url,
    mime = mime,
    headers = headers,
    range = range,
  )


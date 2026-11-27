package com.doriyamedia.core.player

import android.content.Context
import androidx.media3.datasource.HttpDataSource
import java.util.concurrent.TimeUnit
import okhttp3.Dns
import okhttp3.HttpUrl
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockWebServer
import okhttp3.tls.HandshakeCertificates
import okhttp3.tls.HeldCertificate

internal class PlayerHttpsFixture : AutoCloseable {
  private val certificate =
    HeldCertificate.Builder()
      .commonName("127.0.0.1")
      .addSubjectAlternativeName("127.0.0.1")
      .addSubjectAlternativeName("video.example")
      .addSubjectAlternativeName("audio.example")
      .addSubjectAlternativeName("media.example")
      .build()

  val server: MockWebServer =
    MockWebServer().also {
      val certificates =
        HandshakeCertificates.Builder()
          .heldCertificate(certificate)
          .build()
      it.useHttps(certificates.sslSocketFactory(), false)
      it.start()
    }

  fun url(path: String): HttpUrl =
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

  fun httpDataSource(
    context: Context,
    stream: com.doriyamedia.core.network.PlaybackStream,
    kind: com.doriyamedia.core.network.PlaybackTransportKind =
      com.doriyamedia.core.network.PlaybackTransportKind.SERVER_PROXY,
    vararg fixtures: PlayerHttpsFixture,
  ): HttpDataSource {
    val factory =
      PlaybackDataSourceFactory(context) { request, transportKind ->
        PlaybackHttpClientFactory.create(
          request,
          transportKind,
          trustedClientBuilder(*fixtures),
          Dns.SYSTEM,
        )
      }
    return factory.createHttp(stream, kind).createDataSource()
  }

  fun trustedClientBuilder(vararg extras: PlayerHttpsFixture): OkHttpClient.Builder {
    val builder = trustedClientBuilder()
    // The base builder trusts this fixture; extra certificates are needed when
    // a redirect fixture points at a second server with a different key.
    val certificates =
      HandshakeCertificates.Builder()
        .addTrustedCertificate(certificate.certificate)
        .apply {
          extras.forEach { addTrustedCertificate(it.certificate.certificate) }
        }
        .build()
    return builder.sslSocketFactory(certificates.sslSocketFactory(), certificates.trustManager)
  }

  override fun close() {
    server.shutdown()
  }
}

internal fun assertPlaybackCredentialHeadersAbsent(
  request: okhttp3.mockwebserver.RecordedRequest,
) {
  org.junit.Assert.assertNull(request.getHeader("Authorization"))
  org.junit.Assert.assertNull(request.getHeader("Cookie"))
  org.junit.Assert.assertNull(request.getHeader("Proxy-Authorization"))
}

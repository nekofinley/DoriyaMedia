package com.doriyamedia.core.player

import android.content.Context
import android.net.Uri
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.HttpDataSource
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.doriyamedia.core.network.PlaybackStream
import com.doriyamedia.core.network.PlaybackStreamRole
import com.doriyamedia.core.network.PlaybackTransportKind
import java.io.IOException
import java.util.concurrent.TimeUnit
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.RecordedRequest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class PlaybackHttpDataSourceInstrumentedTest {
  private val context: Context = InstrumentationRegistry.getInstrumentation().context

  @Test
  fun allowlistedHeadersRangeAndSensitiveHeaderIsolation() {
    PlayerHttpsFixture().use { fixture ->
      fixture.server.enqueue(
        MockResponse()
          .setResponseCode(206)
          .setHeader("Content-Type", "video/mp4")
          .setHeader("Content-Range", "bytes 2-5/6")
          .setHeader("Set-Cookie", "session=must-not-leak; Secure; Path=/")
          .setBody("cdef"),
      )
      val stream =
        PlaybackStream(
          role = PlaybackStreamRole.MUXED,
          url = fixture.url("/range.bin").toString(),
          mime = "video/mp4",
          headers =
            mapOf(
              "Referer" to "https://player.example/watch",
              "Origin" to "https://player.example",
              "User-Agent" to "DoriyaMedia-Android/0.1",
              "Accept" to "video/mp4",
              "Accept-Language" to "zh-CN, en",
            ),
          range = true,
        )
      val source =
        fixture.httpDataSource(context, stream, PlaybackTransportKind.SERVER_PROXY, fixture)
      try {
        source.open(
          DataSpec.Builder()
            .setUri(stream.url)
            .setPosition(2)
            .setLength(4)
            .setHttpRequestHeaders(mapOf("Authorization" to "Bearer must-not-leak"))
            .build(),
        )
        val output = java.io.ByteArrayOutputStream()
        val buffer = ByteArray(16)
        while (true) {
          val read = source.read(buffer, 0, buffer.size)
          if (read < 0) break
          output.write(buffer, 0, read)
        }
        assertEquals(206, source.responseCode)
        assertEquals(
          "bytes 2-5/6",
          source.responseHeaders["Content-Range"]?.singleOrNull(),
        )
        assertArrayEquals("cdef".toByteArray(), output.toByteArray())
      } finally {
        source.close()
      }

      val request = requireRequest(fixture)
      assertEquals("GET", request.method)
      assertEquals("bytes=2-5", request.getHeader("Range"))
      assertEquals(
        "https://player.example/watch",
        request.getHeader("Referer"),
      )
      assertEquals("https://player.example", request.getHeader("Origin"))
      assertEquals("DoriyaMedia-Android/0.1", request.getHeader("User-Agent"))
      assertEquals("video/mp4", request.getHeader("Accept"))
      assertEquals("zh-CN, en", request.getHeader("Accept-Language"))
      assertPlaybackCredentialHeadersAbsent(request)
    }
  }

  @Test
  fun sameOriginRedirectKeepsHeadersAndCrossOriginNeverReachesTarget() {
    PlayerHttpsFixture().use { origin ->
      PlayerHttpsFixture().use { target ->
        origin.server.enqueue(
          MockResponse()
            .setResponseCode(302)
            .setHeader("Location", origin.url("/final.bin"))
            .setHeader("Set-Cookie", "session=must-not-leak; Secure; Path=/"),
        )
        origin.server.enqueue(MockResponse().setResponseCode(206).setBody("ok"))
        target.server.enqueue(MockResponse().setResponseCode(200).setBody("unexpected"))
        val stream =
          PlaybackStream(
            role = PlaybackStreamRole.MUXED,
            url = origin.url("/start.bin").toString(),
            mime = "video/mp4",
            headers = mapOf("Referer" to "https://player.example/watch"),
            range = true,
          )
        val source =
          origin.httpDataSource(
            context,
            stream,
            PlaybackTransportKind.SERVER_PROXY,
            origin,
            target,
          )
        try {
          source.open(DataSpec.Builder().setUri(stream.url).build())
        } finally {
          source.close()
        }
        assertEquals(2, origin.server.requestCount)
        assertEquals(0, target.server.requestCount)
        val initial = requireRequest(origin)
        val redirected = requireRequest(origin)
        assertEquals("/start.bin", initial.path)
        assertEquals("/final.bin", redirected.path)
        assertEquals("https://player.example/watch", redirected.getHeader("Referer"))
        assertPlaybackCredentialHeadersAbsent(redirected)
      }
    }
  }

  @Test
  fun strictDataSourceRejectsNestedNonHttpsAndUserinfoUris() {
    val targetContext = InstrumentationRegistry.getInstrumentation().targetContext
    val stream =
      PlaybackStream(
        role = PlaybackStreamRole.MUXED,
        url = "https://media.example/video.m3u8",
        mime = "application/vnd.apple.mpegurl",
        headers = emptyMap(),
        range = false,
      )
    listOf(
      "file:///data/local/tmp/must-not-open",
      "content://com.example.private/secret",
      "udp://127.0.0.1:9999",
      "data:text/plain,secret",
      "https://user:{{PASSWORD_abc12345}}@media.example/video.bin",
    ).forEach { rawUri ->
      PlayerHttpsFixture().use { fixture ->
        val source =
          PlaybackDataSourceFactory(targetContext) { request, kind ->
            PlaybackHttpClientFactory.create(
              request,
              kind,
              fixture.trustedClientBuilder(),
              okhttp3.Dns.SYSTEM,
            )
          }.create(stream, PlaybackTransportKind.SERVER_HLS).createDataSource()
        try {
          val failure =
            assertThrows(IOException::class.java) {
              source.open(DataSpec.Builder().setUri(Uri.parse(rawUri)).build())
            }
          assertEquals("Playback data source requires HTTPS", failure.message)
        } finally {
          source.close()
        }
        assertEquals(0, fixture.server.requestCount)
      }
    }
  }

  private fun requireRequest(fixture: PlayerHttpsFixture): RecordedRequest =
    checkNotNull(fixture.server.takeRequest(2, TimeUnit.SECONDS)) {
      "Expected request was not received"
    }
}

package com.doriyamedia.core.network

import kotlinx.coroutines.test.runTest
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class ApiClientTest {
  private lateinit var server: MockWebServer
  private lateinit var client: ApiClient

  @Before
  fun setUp() {
    server = MockWebServer()
    server.start()
    client = ApiClient(ServerEndpoint.parse("http://127.0.0.1:${server.port}/", allowDevHttp = true))
  }

  @After
  fun tearDown() {
    server.shutdown()
  }

  @Test
  fun metaParsesFixture() = runTest {
    server.enqueue(json(FIXTURES.getValue("meta.json")))
    val meta = client.meta()
    assertEquals(1, meta.contractVersion)
    assertEquals("dev", meta.serverVersion)
    assertEquals("0.1.0", meta.minimumAndroidVersion)
    assertEquals(false, meta.features["device_auth_enabled"])
    assertEquals(10, meta.features.size)
    assertEquals("/api/v1/meta", server.takeRequest().path)
  }

  @Test
  fun homeParsesFixtureAndSendsBearer() = runTest {
    server.enqueue(json(FIXTURES.getValue("v1-home.json")))
    val home = client.home("a".repeat(32))
    assertEquals(1, home.continueWatching.size)
    assertEquals(502, home.continueWatching.first().fileId)
    assertEquals(62.5, home.continueWatching.first().percent, 0.0001)
    assertEquals(2, home.libraries.size)
    val request = server.takeRequest()
    assertEquals("Bearer ${"a".repeat(32)}", request.getHeader("Authorization"))
  }

  @Test
  fun detailParsesFilesSeasonsAndSubtitles() = runTest {
    server.enqueue(json(FIXTURES.getValue("v1-item-detail.json")))
    val detail = client.item("t".repeat(32), 101)
    assertEquals("Example Movie", detail.item.name)
    assertEquals("Movies", detail.library?.name)
    assertEquals(501, detail.files.single().id)
    assertEquals("hevc", detail.files.single().videoCodec)
    assertEquals(listOf("zh"), detail.files.single().subtitleLanguages)
  }

  @Test
  fun seasonDetailParsesNestedEpisodes() = runTest {
    server.enqueue(json(FIXTURES.getValue("v1-item-detail-season.json")))
    val detail = client.item("t".repeat(32), 301)
    assertTrue(detail.episodes.isNotEmpty())
    assertTrue(!detail.episodes.first().item.name.isBlank())
    assertEquals(502L, detail.episodes.first().fileId)
    assertEquals(502L, detail.episodes.first().versions.single().id)
    assertEquals("Example Show", detail.show?.name)
  }

  @Test
  fun showDetailParsesSeasons() = runTest {
    server.enqueue(json(FIXTURES.getValue("v1-item-detail-show.json")))
    val detail = client.item("t".repeat(32), 201)
    assertEquals(1, detail.seasons.size)
    assertEquals(203, detail.seasons.single().episodes.single().id)
  }

  @Test
  fun itemsBuildsClosedQuery() = runTest {
    server.enqueue(json(FIXTURES.getValue("v1-items.json")))
    val page = client.items("t".repeat(32), libraryId = 1, type = "movie", search = "例", limit = 60)
    assertEquals(1, page.total)
    val path = server.takeRequest().path.orEmpty()
    assertTrue(path.startsWith("/api/v1/items?"))
    assertTrue(path.contains("library_id=1"))
    assertTrue(path.contains("type=movie"))
    assertTrue(path.contains("limit=60"))
    assertTrue(path.contains("offset=0"))
  }

  @Test
  fun deviceAuthorizationStartParsesFixtureAndSendsPkce() = runTest {
    server.enqueue(json(FIXTURES.getValue("device-auth-start.json")).setResponseCode(201))
    val start = client.startDeviceAuthorization("Pixel", Pkce.challengeS256(Pkce.generateVerifier()))
    assertEquals("EXAM2-PQR22", start.userCode)
    assertEquals(600, start.expiresInSeconds)
    assertEquals(5, start.intervalSeconds)
    val request = server.takeRequest()
    assertEquals("POST", request.method)
    val body = request.body.readUtf8()
    assertTrue(body.contains("\"platform\":\"android\""))
    assertTrue(body.contains("\"code_challenge_method\":\"S256\""))
    assertTrue(body.contains("\"client_version\":\"${ApiClient.CLIENT_VERSION}\""))
  }

  @Test
  fun deviceTokenPendingReturns202() = runTest {
    server.enqueue(json(FIXTURES.getValue("device-auth-token-pending.json")).setResponseCode(202))
    val result = client.deviceToken("d".repeat(40), "v".repeat(43))
    val pending = result as DeviceTokenResult.Pending
    assertEquals("pending", pending.state)
    assertEquals(5, pending.retryAfterSeconds)
  }

  @Test
  fun deviceTokenReturnsPair() = runTest {
    server.enqueue(json(FIXTURES.getValue("device-auth-token.json")))
    val pair = (client.deviceToken("d".repeat(40), "v".repeat(43)) as DeviceTokenResult.Tokens).pair
    assertEquals(900, pair.expiresInSeconds)
    assertEquals("Example Windows Desktop", pair.device.name)
    assertEquals("example-user", pair.user.name)
  }

  @Test
  fun errorEnvelopeIsMappedToStableCode() = runTest {
    server.enqueue(json(FIXTURES.getValue("error-device-revoked.json")).setResponseCode(401))
    val error = suspendThrows { client.home("t".repeat(32)) }
    assertEquals("device_revoked", error.code)
    assertTrue(error.isReauthRequired)
    assertNull(error.retryAfterSeconds)
  }

  @Test
  fun retryAfterIsParsedFromRateLimit() = runTest {
    server.enqueue(
      json(FIXTURES.getValue("error-rate-limited.json"))
        .setResponseCode(429)
        .setHeader("Retry-After", "7"),
    )
    val error = suspendThrows { client.meta() }
    assertEquals(ApiException.RATE_LIMITED, error.code)
    assertEquals(7, error.retryAfterSeconds)
  }

  @Test
  fun progressWriteUsesPutAndValidatesRange() = runTest {
    server.enqueue(json(FIXTURES.getValue("v1-progress-write-response.json")))
    client.writeProgress("t".repeat(32), 501, position = 10.0, duration = 100.0)
    val request = server.takeRequest()
    assertEquals("PUT", request.method)
    assertEquals("/api/v1/progress/501", request.path)
    val error = assertThrows(IllegalArgumentException::class.java) {
      kotlinx.coroutines.runBlocking {
        client.writeProgress("t".repeat(32), 501, 101.0, 100.0)
      }
    }
    assertEquals("Progress values are outside the valid range.", error.message)
  }

  @Test
  fun playbackTicketCreate201ParsesDirectTransportAndSendsAndroidCapabilities() = runTest {
    server.enqueue(
      json(FIXTURES.getValue("ticket-direct-http.json")).setResponseCode(201),
    )
    val response =
      client.createPlaybackTicket(
        accessToken = "t".repeat(32),
        fileId = 123,
        deviceId = "dev_example_android_0001",
        capabilities = PlaybackClientCapabilities(supportsDashMerge = false),
        preferredTransports = PlaybackTransportKind.SUPPORTED.map { it.wireName },
      )

    assertEquals("pt_example_direct_http", response.issuance.ticketId)
    assertEquals(PlaybackTicketState.CONSUMING, response.issuance.state)
    assertEquals(PlaybackTransportKind.DIRECT_HTTP, response.issuance.transport?.kind)
    assertEquals(
      listOf(PlaybackTransportKind.SERVER_PROXY, PlaybackTransportKind.SERVER_HLS),
      response.issuance.remainingTransports,
    )
    val subtitles = response.issuance.transport?.subtitles.orEmpty()
    assertEquals(listOf("sub_61", "sub_62"), subtitles.map { it.id })
    assertEquals("vtt", subtitles.first().format)
    assertNull(subtitles.last().url)

    val request = server.takeRequest()
    assertEquals("POST", request.method)
    assertEquals("/api/v1/playback/tickets", request.path)
    assertEquals("Bearer ${"t".repeat(32)}", request.getHeader("Authorization"))
    val body = request.body.readUtf8()
    assertTrue(body.contains("\"file_id\":123"))
    assertTrue(body.contains("\"device_id\":\"dev_example_android_0001\""))
    assertTrue(body.contains("\"platform\":\"android\""))
    assertTrue(body.contains("\"engine\":\"media3\""))
    assertTrue(body.contains("\"supports_dash_merge\":false"))
    assertTrue(body.contains("\"preferred_transports\":[\"direct-http\",\"server-proxy\",\"server-hls\"]"))
  }

  @Test
  fun playbackTicketCreate202RequiresStatusPollingAndHonorsRetryAfter() = runTest {
    server.enqueue(
      json(FIXTURES.getValue("ticket-probing.json"))
        .setResponseCode(202)
        .setHeader("Retry-After", "9")
        .setHeader("Location", "/api/v1/playback/tickets/pt_example_probing"),
    )
    val response =
      client.createPlaybackTicket(
        "t".repeat(32),
        123,
        "dev_example_android_0001",
        PlaybackClientCapabilities(),
        listOf("direct-http"),
      )

    assertEquals(PlaybackTicketState.PROBING, response.issuance.state)
    assertNull(response.issuance.transport)
    assertEquals(9, response.retryAfterSeconds)
    assertEquals("/api/v1/playback/tickets/pt_example_probing", response.statusPath)
  }

  @Test
  fun playbackStatusIsGetOnlyAndRejectsLeakedTransportMaterial() = runTest {
    server.enqueue(json(FIXTURES.getValue("ticket-ready.json")))
    val status = client.playbackTicketStatus("t".repeat(32), "pt_example_ready")

    assertEquals(PlaybackTicketState.READY, status.state)
    assertEquals(1440.0, status.media?.durationSeconds ?: 0.0, 0.0001)
    assertEquals(PlaybackTransportKind.SUPPORTED, status.remainingTransports)
    val request = server.takeRequest()
    assertEquals("GET", request.method)
    assertEquals("/api/v1/playback/tickets/pt_example_ready", request.path)
    assertEquals("Bearer ${"t".repeat(32)}", request.getHeader("Authorization"))

    server.enqueue(json(FIXTURES.getValue("ticket-direct-http.json")))
    assertThrows(ProtocolException::class.java) {
      kotlinx.coroutines.runBlocking {
        client.playbackTicketStatus("t".repeat(32), "pt_example_direct_http")
      }
    }
  }

  @Test
  fun playbackRefreshUsesEmptyPostAndParsesTheNextOneTimeTransport() = runTest {
    server.enqueue(json(FIXTURES.getValue("ticket-server-proxy.json")))
    val response = client.refreshPlaybackTicket("t".repeat(32), "pt_example_server_proxy")

    assertEquals("pt_example_server_proxy", response.issuance.ticketId)
    assertEquals(PlaybackTransportKind.SERVER_PROXY, response.issuance.transport?.kind)
    val request = server.takeRequest()
    assertEquals("POST", request.method)
    assertEquals("/api/v1/playback/tickets/pt_example_server_proxy/refresh", request.path)
    assertEquals(0L, request.bodySize)
    assertNull(request.getHeader("Content-Type"))
    assertEquals("Bearer ${"t".repeat(32)}", request.getHeader("Authorization"))
  }

  @Test
  fun playbackTicketErrorsPreserveStatusAndActionDetails() = runTest {
    data class Case(
      val fixture: String,
      val status: Int,
      val code: String,
      val action: String,
    )

    val cases =
      listOf(
        Case("error-ticket-revoked.json", 403, "forbidden", "reauthorize"),
        Case("error-ticket-expired.json", 410, "ticket_expired", "request_new_ticket"),
        Case("error-ticket-probing.json", 409, "invalid_request", "status"),
      )
    cases.forEach { case ->
      server.enqueue(
        json(FIXTURES.getValue(case.fixture)).setResponseCode(case.status),
      )
      val error =
        suspendThrows {
          client.refreshPlaybackTicket("t".repeat(32), "pt_example_refresh")
        }
      assertEquals(case.status, error.httpStatus)
      assertEquals(case.code, error.code)
      assertEquals(case.action, error.details["action"])
    }
  }

  @Test
  fun oversizedJsonIsRejected() {
    server.enqueue(
      MockResponse()
        .setResponseCode(200)
        .setBody("{\"items\":[],\"total\":0}" + " ".repeat(4 * 1024 * 1024)),
    )
    val error = assertThrows(ApiException::class.java) {
      kotlinx.coroutines.runBlocking { client.libraries("t".repeat(32)) }
    }
    assertEquals("response_too_large", error.code)
  }

  private fun json(raw: String): MockResponse = MockResponse()
    .setResponseCode(200)
    .setHeader("Content-Type", "application/json")
    .setBody(raw)

  private suspend fun suspendThrows(block: suspend () -> Unit): ApiException {
    try {
      block()
    } catch (error: ApiException) {
      return error
    }
    throw AssertionError("Expected an ApiException.")
  }

  companion object {
    private val FIXTURES: Map<String, String> = listOf(
      "meta.json",
      "v1-home.json",
      "v1-items.json",
      "v1-item-detail.json",
      "v1-item-detail-season.json",
      "v1-item-detail-show.json",
      "v1-libraries.json",
      "v1-progress.json",
      "v1-progress-list.json",
      "v1-progress-write-request.json",
      "v1-progress-write-response.json",
      "ticket-direct-http.json",
      "ticket-probing.json",
      "ticket-ready.json",
      "ticket-server-proxy.json",
      "ticket-consuming-status.json",
      "device-auth-start.json",
      "device-auth-token.json",
      "device-auth-token-pending.json",
      "error-device-revoked.json",
      "error-ticket-expired.json",
      "error-ticket-probing.json",
      "error-ticket-revoked.json",
      "error-rate-limited.json",
    ).associateWith { name ->
      fixtureFile(name).readText()
    }

    private fun fixtureFile(name: String): java.io.File {
      var dir: java.io.File? = java.io.File(System.getProperty("user.dir")).absoluteFile
      while (dir != null) {
        val candidate = java.io.File(dir, "protocol/fixtures/$name")
        if (candidate.exists()) return candidate
        dir = dir.parentFile
      }
      throw IllegalStateException(
        "Missing fixture $name (cwd=${System.getProperty("user.dir")})",
      )
    }
  }
}

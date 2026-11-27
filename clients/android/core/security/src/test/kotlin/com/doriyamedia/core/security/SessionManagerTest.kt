package com.doriyamedia.core.security

import com.doriyamedia.core.network.ApiClient
import com.doriyamedia.core.network.ApiException
import com.doriyamedia.core.network.Device
import com.doriyamedia.core.network.ServerEndpoint
import com.doriyamedia.core.network.TokenPair
import com.doriyamedia.core.network.UserSummary
import kotlinx.coroutines.test.runTest
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class SessionManagerTest {
  private lateinit var server: MockWebServer
  private lateinit var endpoint: ServerEndpoint
  private lateinit var storage: FakeSessionStorage
  private var clock = 1_800_000_000L

  @Before
  fun setUp() {
    server = MockWebServer()
    server.start()
    endpoint = ServerEndpoint.parse("http://127.0.0.1:${server.port}/", allowDevHttp = true)
    storage = FakeSessionStorage()
  }

  @After
  fun tearDown() {
    server.shutdown()
  }

  @Test
  fun adoptsPairAndPersistsOnlyAfterServerMatch() = runTest {
    val manager = manager()
    manager.bindServer(endpoint)
    assertEquals(SessionState.SIGNED_OUT, manager.view().state)
    manager.adopt(pair())
    assertEquals(SessionState.AUTHENTICATED, manager.view().state)
    assertEquals("example-user", manager.view().userName)
    assertEquals(1, storage.writes)
    assertEquals(endpoint.display, storage.stored?.serverBaseUrl)
  }

  @Test
  fun expiredAccessTokenRefreshesBeforeUse() = runTest {
    val manager = manager()
    manager.bindServer(endpoint)
    manager.adopt(pair(expiresIn = 10))
    server.enqueue(json(TOKEN_PAIR).setResponseCode(200))
    val token = manager.withAccessToken { token, _ -> token }
    assertEquals(REFRESHED_ACCESS, token)
    val request = server.takeRequest()
    assertEquals("/api/v1/auth/refresh", request.path)
    assertTrue(request.body.readUtf8().contains("r".repeat(48)))
    assertEquals(REFRESHED_REFRESH, storage.stored?.refreshToken)
  }

  @Test
  fun unauthorizedTriggersSingleRefreshAndRetry() = runTest {
    val manager = manager()
    manager.bindServer(endpoint)
    manager.adopt(pair())
    server.enqueue(json("""{"error":{"code":"unauthenticated","message":"expired"}}""").setResponseCode(401))
    server.enqueue(json(TOKEN_PAIR))
    server.enqueue(json(FIXTURE_HOME))
    var calls = 0
    val home = manager.withAccessToken { token, api ->
      calls++
      if (calls == 1) {
        assertEquals("a".repeat(48), token)
      } else {
        assertEquals(REFRESHED_ACCESS, token)
      }
      api.home(token)
    }
    assertEquals(2, calls)
    assertEquals(1, home.recentMovies.size)
    assertEquals("/api/v1/home", server.takeRequest().path)
    assertEquals("/api/v1/auth/refresh", server.takeRequest().path)
    assertEquals("/api/v1/home", server.takeRequest().path)
  }

  @Test
  fun terminalRefreshClearsSessionAndAsksForReauth() = runTest {
    val manager = manager()
    manager.bindServer(endpoint)
    manager.adopt(pair(expiresIn = 10))
    server.enqueue(json("""{"error":{"code":"refresh_token_invalid","message":"bad"}}""").setResponseCode(401))
    val error = runCatching {
      manager.withAccessToken { token, _ -> token }
    }.exceptionOrNull()
    assertTrue(error is ApiException)
    assertEquals(SessionState.BLOCKED, manager.view().state)
    assertTrue(manager.view().notice?.askReauth == true)
    assertNull(storage.stored)
    assertEquals(1, storage.clears)
  }

  @Test
  fun deviceRevokedMarksSessionBlocked() = runTest {
    val manager = manager()
    manager.bindServer(endpoint)
    manager.adopt(pair())
    runCatching {
      manager.withAccessToken { _, _ ->
        throw ApiException(ApiException.DEVICE_REVOKED, "revoked", 401)
      }
    }
    assertEquals(SessionState.BLOCKED, manager.view().state)
    assertEquals("device_revoked", manager.view().notice?.code)
  }

  @Test
  fun corruptStorageIsQuarantinedWithoutCrash() = runTest {
    storage.readError = SecureStorageException("corrupt")
    val manager = manager()
    manager.bindServer(endpoint)
    assertEquals(SessionState.SIGNED_OUT, manager.view().state)
    assertEquals("secure_storage_corrupt", manager.view().notice?.code)
    assertEquals(1, storage.clears)
  }

  @Test
  fun differentServerClearsPreviousSession() = runTest {
    storage.stored = storedSession(serverBaseUrl = "https://other.example")
    val manager = manager()
    manager.bindServer(endpoint)
    assertEquals(SessionState.SIGNED_OUT, manager.view().state)
    assertEquals(1, storage.clears)
  }

  @Test
  fun logoutClearsLocalBeforeServerCall() = runTest {
    val manager = manager()
    manager.bindServer(endpoint)
    manager.adopt(pair())
    server.enqueue(MockResponse().setResponseCode(204))
    manager.logout()
    assertEquals(SessionState.SIGNED_OUT, manager.view().state)
    assertNull(storage.stored)
    assertEquals("Bearer ${"a".repeat(48)}", server.takeRequest().getHeader("Authorization"))
  }

  @Test
  fun networkFailureMarksOfflineButKeepsSession() = runTest {
    val manager = manager()
    manager.bindServer(endpoint)
    manager.adopt(pair())
    manager.markOffline("网络不可用")
    assertEquals(SessionState.OFFLINE, manager.view().state)
    assertNotNull(storage.stored)
    assertTrue(manager.view().notice?.askReauth == false)
  }

  private fun manager() = SessionManager(
    storage = storage,
    endpoint = { endpoint },
    client = { ApiClient(endpoint) },
    nowSeconds = { clock },
  )

  private fun pair(expiresIn: Int = 900) = TokenPair(
    accessToken = "a".repeat(48),
    refreshToken = "r".repeat(48),
    expiresInSeconds = expiresIn,
    refreshExpiresInSeconds = 2_592_000,
    device = Device(
      id = "dev_example_android_0001",
      name = "Pixel",
      platform = "android",
      clientVersion = "0.1.0",
      createdAt = null,
      lastSeenAt = null,
      revokedAt = null,
    ),
    user = UserSummary(42, "example-user", "user"),
  )

  private fun storedSession(serverBaseUrl: String) = com.doriyamedia.core.network.StoredSession(
    schemaVersion = 1,
    serverBaseUrl = serverBaseUrl,
    accessToken = "a".repeat(48),
    accessExpiresAtEpochSeconds = clock + 900,
    refreshToken = "r".repeat(48),
    deviceId = "dev_example_android_0001",
    deviceName = "Pixel",
    userName = "example-user",
    userId = 42,
  )

  private fun json(raw: String) = MockResponse()
    .setHeader("Content-Type", "application/json")
    .setBody(raw)

  private companion object {
    val REFRESHED_ACCESS = "b".repeat(48)
    val REFRESHED_REFRESH = "s".repeat(48)
    val TOKEN_PAIR = """
      {
        "access_token": "$REFRESHED_ACCESS",
        "token_type": "Bearer",
        "expires_in": 900,
        "refresh_token": "$REFRESHED_REFRESH",
        "refresh_expires_in": 2592000,
        "device": {
          "id": "dev_example_android_0001",
          "name": "Pixel",
          "platform": "android",
          "client_version": "0.1.0",
          "created_at": "2026-10-26T10:00:00Z",
          "last_seen_at": "2026-10-26T10:00:00Z",
          "revoked_at": null
        },
        "user": {"id": 42, "name": "example-user"}
      }
    """.trimIndent()
    val FIXTURE_HOME: String = run {
      var dir: java.io.File? = java.io.File(System.getProperty("user.dir")).absoluteFile
      while (dir != null) {
        val candidate = java.io.File(dir, "protocol/fixtures/v1-home.json")
        if (candidate.exists()) return@run candidate.readText()
        dir = dir.parentFile
      }
      error("missing v1-home fixture")
    }
  }
}

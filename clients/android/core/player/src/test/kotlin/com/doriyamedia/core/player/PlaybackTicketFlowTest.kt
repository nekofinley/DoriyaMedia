package com.doriyamedia.core.player

import com.doriyamedia.core.network.ApiException
import com.doriyamedia.core.network.PlaybackTicketState
import com.doriyamedia.core.network.PlaybackTransport
import com.doriyamedia.core.network.PlaybackTransportKind
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class PlaybackTicketFlowTest {
  @Test
  fun createConsumingReturnsTransportWithoutRefresh() = runTest {
    val api = FakePlaybackTicketApi().apply {
      onCreate(issuance(ticket("pt_direct_1", PlaybackTicketState.CONSUMING, fakeTransport())))
    }
    val flow = PlaybackTicketFlow(api, pollDelayMillis = 1)

    val result = flow.acquire(123, "dev_example_android_0001")

    assertEquals("pt_direct_1", result.ticketId)
    assertEquals(PlaybackTransportKind.SERVER_PROXY, result.transport.kind)
    assertEquals(0, api.refreshCalls)
    assertEquals(123L, api.createCalls.single().first)
    assertEquals(listOf(PlaybackTransportKind.DIRECT_HTTP, PlaybackTransportKind.SERVER_PROXY, PlaybackTransportKind.SERVER_HLS), api.createCalls.single().third)
  }

  @Test
  fun probingPollsStatusAndRefreshesOnReady() = runTest {
    val api = FakePlaybackTicketApi().apply {
      onCreate(issuance(ticket(state = PlaybackTicketState.PROBING), retryAfter = 1))
      onStatus(statusTicket(state = PlaybackTicketState.READY))
      onRefresh(issuance(ticket("pt_abcdefgh", PlaybackTicketState.CONSUMING, fakeTransport())))
    }
    val flow = PlaybackTicketFlow(api, pollDelayMillis = 1)

    val result = flow.acquire(123, "dev_example_android_0001")

    assertEquals(1, api.statusCalls)
    assertEquals(1, api.refreshCalls)
    assertEquals(PlaybackTransportKind.SERVER_PROXY, result.transport.kind)
  }

  @Test
  fun probing409StatusActionIsMapped() = runTest {
    val api = FakePlaybackTicketApi().apply {
      onCreate(
        issuance(
          ticket(
            state = PlaybackTicketState.CONSUMING,
            transport = fakeTransport(),
          ),
        ),
      )
      onRefreshError(
        ApiException(
          code = "invalid_request",
          message = "still probing",
          httpStatus = 409,
          details = mapOf("action" to "status"),
        ),
      )
    }

  @Test
  fun directDashIsAcceptedOnlyWhenTheMergeCapabilityIsDeclared() = runTest {
    val dash =
      PlaybackTransport(
        kind = PlaybackTransportKind.DIRECT_DASH,
        streams =
          listOf(
            streamSpec(
              "https://video.example/video.mp4",
              com.doriyamedia.core.network.PlaybackStreamRole.VIDEO,
              mime = "video/mp4",
              range = false,
            ),
            streamSpec(
              "https://audio.example/audio.mp4",
              com.doriyamedia.core.network.PlaybackStreamRole.AUDIO,
              mime = "audio/mp4",
              range = false,
            ),
          ),
        subtitles = emptyList(),
      )
    val enabledApi = FakePlaybackTicketApi().apply {
      onCreate(issuance(ticket("pt_dash_enabled", PlaybackTicketState.CONSUMING, dash)))
    }
    val enabled =
      PlaybackTicketFlow(
        enabledApi,
        capabilities =
          com.doriyamedia.core.network.PlaybackClientCapabilities(
            supportsDashMerge = true,
          ),
        pollDelayMillis = 1,
      )
    val acquired =
      enabled.acquire(
        fileId = 123,
        deviceId = "dev_example_android_0001",
        preferredTransports =
          listOf(
            PlaybackTransportKind.DIRECT_HTTP,
            PlaybackTransportKind.DIRECT_DASH,
            PlaybackTransportKind.SERVER_HLS,
          ),
      )
    assertEquals(PlaybackTransportKind.DIRECT_DASH, acquired.transport.kind)

    val disabledApi = FakePlaybackTicketApi().apply {
      onCreate(issuance(ticket("pt_dash_disabled", PlaybackTicketState.CONSUMING, dash)))
    }
    val disabled = PlaybackTicketFlow(disabledApi, pollDelayMillis = 1)
    val error = assertThrows(PlaybackException::class.java) {
      kotlinx.coroutines.runBlocking {
        disabled.acquire(
          fileId = 123,
          deviceId = "dev_example_android_0001",
          preferredTransports = listOf(PlaybackTransportKind.DIRECT_DASH),
        )
      }
    }
    assertEquals("unsupported_media", error.code)
  }
    val flow = PlaybackTicketFlow(api, pollDelayMillis = 1)
    val error = assertThrows(PlaybackException::class.java) {
      kotlinx.coroutines.runBlocking { flow.refresh("pt_abcdefgh") }
    }
    assertEquals("playback_probing", error.code)
  }

  @Test
  fun refresh403MapsToReauth() = runTest {
    val api = FakePlaybackTicketApi().apply {
      onRefreshError(
        ApiException("forbidden", "revoked", 403, details = mapOf("action" to "reauthorize")),
      )
    }
    val flow = PlaybackTicketFlow(api, pollDelayMillis = 1)

    val error = assertThrows(PlaybackException::class.java) {
      kotlinx.coroutines.runBlocking { flow.refresh("pt_abcdefgh") }
    }
    assertTrue(error.reauthRequired)
    assertEquals("playback_revoked", error.code)
  }

  @Test
  fun refresh410RequestsNewTicket() = runTest {
    val api = FakePlaybackTicketApi().apply {
      onRefreshError(
        ApiException("ticket_expired", "expired", 410, details = mapOf("action" to "request_new_ticket")),
      )
    }
    val flow = PlaybackTicketFlow(api, pollDelayMillis = 1)

    val error = assertThrows(PlaybackException::class.java) {
      kotlinx.coroutines.runBlocking { flow.refresh("pt_abcdefgh") }
    }
    assertTrue(error.requestNewTicket)
    assertEquals("playback_ticket_expired", error.code)
  }

  @Test
  fun changedTicketIdentityIsRejected() = runTest {
    val api = FakePlaybackTicketApi().apply {
      onRefresh(
        issuance(ticket("pt_other_ticket", PlaybackTicketState.CONSUMING, fakeTransport())),
      )
    }
    val flow = PlaybackTicketFlow(api, pollDelayMillis = 1)

    val error = assertThrows(PlaybackException::class.java) {
      kotlinx.coroutines.runBlocking { flow.refresh("pt_abcdefgh") }
    }
    assertEquals("protocol_error", error.code)
  }

  @Test
  fun refreshIsSingleFlight() = runTest {
    val api = FakePlaybackTicketApi().apply {
      refreshDelayMillis = 20
      onRefresh(issuance(ticket("pt_abcdefgh", PlaybackTicketState.CONSUMING, fakeTransport())))
    }
    val flow = PlaybackTicketFlow(api, pollDelayMillis = 1)

    val results = listOf(
      async { flow.refresh("pt_abcdefgh") },
      async { flow.refresh("pt_abcdefgh") },
    ).awaitAll()

    assertEquals(1, api.refreshCalls)
    assertEquals(1, results.map { it.ticketId }.distinct().size)
  }

  @Test
  fun refreshAfterCompletionRequestsTheNextTransport() = runTest {
    val api = FakePlaybackTicketApi().apply {
      onRefresh(
        issuance(
          ticket(
            "pt_abcdefgh",
            PlaybackTicketState.CONSUMING,
            fakeTransport(PlaybackTransportKind.SERVER_PROXY),
          ),
        ),
        issuance(
          ticket(
            "pt_abcdefgh",
            PlaybackTicketState.CONSUMING,
            fakeTransport(PlaybackTransportKind.SERVER_HLS),
          ),
        ),
      )
    }
    val flow = PlaybackTicketFlow(api, pollDelayMillis = 1)

    val first = flow.refresh("pt_abcdefgh")
    val second = flow.refresh("pt_abcdefgh")

    assertEquals(PlaybackTransportKind.SERVER_PROXY, first.transport.kind)
    assertEquals(PlaybackTransportKind.SERVER_HLS, second.transport.kind)
    assertEquals(2, api.refreshCalls)
  }

  @Test
  fun concurrentRefreshWaitersShareOneResultAndASubsequentCallRefreshesAgain() = runTest {
    val api = FakePlaybackTicketApi().apply {
      refreshDelayMillis = 20
      onRefresh(
        issuance(ticket("pt_abcdefgh", PlaybackTicketState.CONSUMING, fakeTransport())),
        issuance(
          ticket(
            "pt_abcdefgh",
            PlaybackTicketState.CONSUMING,
            fakeTransport(PlaybackTransportKind.SERVER_HLS),
          ),
        ),
      )
    }
    val flow = PlaybackTicketFlow(api, pollDelayMillis = 1)

    val pair =
      listOf(
        async { flow.refresh("pt_abcdefgh") },
        async { flow.refresh("pt_abcdefgh") },
      ).awaitAll()

    assertEquals(1, api.refreshCalls)
    assertEquals(pair.first().transport, pair.last().transport)

    val third = flow.refresh("pt_abcdefgh")
    assertEquals(PlaybackTransportKind.SERVER_HLS, third.transport.kind)
    assertEquals(2, api.refreshCalls)
  }

  @Test
  fun fallbackAdvancesOnlyToAdvertisedTransportAndNeverRepeats() = runTest {
    val flowApi = FakePlaybackTicketApi().apply {
      onRefresh(
        issuance(
          ticket(
            "pt_abcdefgh",
            PlaybackTicketState.CONSUMING,
            fakeTransport(PlaybackTransportKind.SERVER_PROXY),
            remaining = listOf(PlaybackTransportKind.SERVER_HLS),
          ),
        ),
      )
    }
    val flow = PlaybackTicketFlow(flowApi, pollDelayMillis = 1)
    val current = AcquiredPlayback(
      ticketId = "pt_abcdefgh",
      transport = fakeTransport(PlaybackTransportKind.DIRECT_HTTP),
      durationSeconds = 10.0,
      remainingTransports = listOf(PlaybackTransportKind.SERVER_PROXY),
    )

    val next = PlaybackTransportFallback { flow.refresh(it) }.next(
      current,
      PlaybackTransportKind.DIRECT_HTTP,
    )
    assertEquals(PlaybackTransportKind.SERVER_PROXY, next.transport.kind)
  }

  @Test
  fun fallbackRejectsRepeatedOrUnadvertisedTransport() = runTest {
    val api = FakePlaybackTicketApi().apply {
      onRefresh(
        issuance(
          ticket(
            "pt_abcdefgh",
            PlaybackTicketState.CONSUMING,
            fakeTransport(PlaybackTransportKind.SERVER_PROXY),
            remaining = listOf(PlaybackTransportKind.SERVER_PROXY),
          ),
        ),
      )
    }
    val flow = PlaybackTicketFlow(api, pollDelayMillis = 1)
    val current = AcquiredPlayback(
      ticketId = "pt_abcdefgh",
      transport = fakeTransport(PlaybackTransportKind.DIRECT_HTTP),
      durationSeconds = 10.0,
      remainingTransports = listOf(PlaybackTransportKind.SERVER_PROXY),
    )

    val error = assertThrows(PlaybackException::class.java) {
      kotlinx.coroutines.runBlocking {
        PlaybackTransportFallback { flow.refresh(it) }.next(
          current,
          PlaybackTransportKind.SERVER_PROXY,
        )
      }
    }
    assertEquals("protocol_error", error.code)
  }
}

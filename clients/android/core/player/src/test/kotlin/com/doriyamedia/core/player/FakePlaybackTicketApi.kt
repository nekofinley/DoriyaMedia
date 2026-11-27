package com.doriyamedia.core.player

import com.doriyamedia.core.network.PlaybackClientCapabilities
import com.doriyamedia.core.network.PlaybackTicketIssuance
import com.doriyamedia.core.network.PlaybackTicketResponse
import com.doriyamedia.core.network.PlaybackTicketState
import com.doriyamedia.core.network.PlaybackTicketStatus
import com.doriyamedia.core.network.PlaybackTransportKind
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

class FakePlaybackTicketApi(
  private val createResponses: MutableList<PlaybackTicketResponse> = mutableListOf(),
  private val statusResponses: MutableList<PlaybackTicketStatus> = mutableListOf(),
  private val refreshResponses: MutableList<PlaybackTicketResponse> = mutableListOf(),
) : PlaybackTicketApi {
  val createCalls = mutableListOf<Triple<Long, String, List<PlaybackTransportKind>>>()
  var statusCalls = 0
    private set
  var refreshCalls = 0
    private set
  var refreshDelayMillis: Long = 0
  private var refreshError: Throwable? = null
  private val mutex = Mutex()

  fun onCreate(response: PlaybackTicketResponse) {
    createResponses += response
  }

  fun onStatus(vararg responses: PlaybackTicketStatus) {
    statusResponses += responses
  }

  fun onRefresh(vararg responses: PlaybackTicketResponse) {
    refreshResponses += responses
  }

  fun onRefreshError(error: Throwable) {
    refreshError = error
  }

  override suspend fun create(
    fileId: Long,
    deviceId: String,
    capabilities: PlaybackClientCapabilities,
    preferredTransports: List<PlaybackTransportKind>,
  ): PlaybackTicketResponse {
    createCalls += Triple(fileId, deviceId, preferredTransports)
    return mutex.withLock {
      createResponses.removeFirstOrNull()
        ?: error("No queued create response.")
    }
  }

  override suspend fun status(ticketId: String): PlaybackTicketStatus {
    statusCalls++
    delay(1)
    val result = mutex.withLock {
      statusResponses.removeFirstOrNull()
        ?: error("No queued status response.")
    }
    if (result.state == PlaybackTicketState.PROBING) {
      delay(1)
    }
    return result
  }

  override suspend fun refresh(ticketId: String): PlaybackTicketResponse {
    refreshCalls++
    if (refreshDelayMillis > 0) delay(refreshDelayMillis)
    refreshError?.let { throw it }
    return mutex.withLock {
      refreshResponses.removeFirstOrNull()
        ?: error("No queued refresh response.")
    }
  }
}

fun ticket(
  id: String = "pt_abcdefgh",
  state: PlaybackTicketState,
  transport: com.doriyamedia.core.network.PlaybackTransport? = null,
  remaining: List<PlaybackTransportKind> = emptyList(),
  media: com.doriyamedia.core.network.PlaybackMediaSummary? = null,
) = PlaybackTicketIssuance(
  ticketId = id,
  state = state,
  expiresAt = "2026-11-28T12:05:00Z",
  media = media ?: fakeMedia(),
  transport = transport,
  remainingTransports = remaining,
  message = null,
  failureCode = null,
)

fun issuance(response: PlaybackTicketIssuance, retryAfter: Int? = null) =
  PlaybackTicketResponse(response, retryAfter, null)

fun statusTicket(
  id: String = "pt_abcdefgh",
  state: PlaybackTicketState,
  remaining: List<PlaybackTransportKind> = emptyList(),
) = PlaybackTicketStatus(
  ticketId = id,
  state = state,
  expiresAt = "2026-11-28T12:05:00Z",
  media = if (state == PlaybackTicketState.PROBING) null else fakeMedia(),
  remainingTransports = remaining,
  message = null,
  failureCode = null,
)

fun fakeTransport(kind: PlaybackTransportKind = PlaybackTransportKind.SERVER_PROXY) =
  com.doriyamedia.core.network.PlaybackTransport(
    kind = kind,
    streams = listOf(
      com.doriyamedia.core.network.PlaybackStream(
        role = com.doriyamedia.core.network.PlaybackStreamRole.MUXED,
        url = when (kind) {
          PlaybackTransportKind.SERVER_HLS ->
            "https://media.example/api/v1/playback/media-sessions/ms_example_hls_not_a_real_capability/index.m3u8"
          else ->
            "https://media.example/api/v1/playback/media-sessions/ms_example_proxy_not_a_real_capability/stream"
        },
        mime = if (kind == PlaybackTransportKind.SERVER_HLS) {
          "application/vnd.apple.mpegurl"
        } else {
          "video/mp4"
        },
        headers = emptyMap(),
        range = kind != PlaybackTransportKind.SERVER_HLS,
      ),
    ),
    subtitles = emptyList(),
  )

fun fakeMedia() = com.doriyamedia.core.network.PlaybackMediaSummary(
  container = "mp4",
  durationSeconds = 1440.0,
  videoCodec = "h264",
  width = 1920,
  height = 1080,
  bitDepth = 8,
  audio = emptyList(),
)

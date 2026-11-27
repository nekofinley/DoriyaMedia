package com.doriyamedia.core.player

import com.doriyamedia.core.network.ApiException
import com.doriyamedia.core.network.PlaybackClientCapabilities
import com.doriyamedia.core.network.PlaybackTicketIssuance
import com.doriyamedia.core.network.PlaybackTicketResponse
import com.doriyamedia.core.network.PlaybackTicketState
import com.doriyamedia.core.network.PlaybackTicketStatus
import com.doriyamedia.core.network.PlaybackTransport
import com.doriyamedia.core.network.PlaybackTransportKind
import com.doriyamedia.core.security.SessionManager
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/**
 * Narrow seam for the ticket API so the state machine can be tested without
 * exposing bearer tokens or network clients to the player feature.
 */
interface PlaybackTicketApi {
  suspend fun create(
    fileId: Long,
    deviceId: String,
    capabilities: PlaybackClientCapabilities,
    preferredTransports: List<PlaybackTransportKind>,
  ): PlaybackTicketResponse

  suspend fun status(ticketId: String): PlaybackTicketStatus

  suspend fun refresh(ticketId: String): PlaybackTicketResponse
}

class SessionPlaybackTicketApi(
  private val session: SessionManager,
) : PlaybackTicketApi {
  override suspend fun create(
    fileId: Long,
    deviceId: String,
    capabilities: PlaybackClientCapabilities,
    preferredTransports: List<PlaybackTransportKind>,
  ): PlaybackTicketResponse = session.withAccessToken { token, api ->
    api.createPlaybackTicket(
      accessToken = token,
      fileId = fileId,
      deviceId = deviceId,
      capabilities = capabilities,
      preferredTransports = preferredTransports.map { it.wireName },
    )
  }

  override suspend fun status(ticketId: String): PlaybackTicketStatus =
    session.withAccessToken { token, api ->
      api.playbackTicketStatus(token, ticketId)
    }

  override suspend fun refresh(ticketId: String): PlaybackTicketResponse =
    session.withAccessToken { token, api ->
      api.refreshPlaybackTicket(token, ticketId)
    }
}

class PlaybackException(
  val code: String,
  override val message: String,
  val reauthRequired: Boolean = false,
  val requestNewTicket: Boolean = false,
  cause: Throwable? = null,
) : Exception(message, cause)

data class AcquiredPlayback(
  val ticketId: String,
  val transport: PlaybackTransport,
  val durationSeconds: Double,
  val remainingTransports: List<PlaybackTransportKind>,
)

/**
 * Owns one playback ticket. Refresh is single-flight and the ticket identity
 * is immutable for the lifetime of the object.
 */
class PlaybackTicketFlow(
  private val api: PlaybackTicketApi,
  private val capabilities: PlaybackClientCapabilities = PlaybackClientCapabilities(),
  private val probeTimeoutMillis: Long = 90_000,
  private val pollDelayMillis: Long = 1_000,
) {
  private val refreshMutex = Mutex()
  private var refreshInFlight: RefreshBatch? = null

  private class RefreshBatch(val ticketId: String) {
    val result = CompletableDeferred<Result<PlaybackTicketResponse>>()
  }

  suspend fun acquire(
    fileId: Long,
    deviceId: String,
    preferredTransports: List<PlaybackTransportKind> = PlaybackTransportKind.SUPPORTED,
  ): AcquiredPlayback {
    if (PlaybackTransportKind.DIRECT_DASH in preferredTransports &&
      !capabilities.supportsDashMerge
    ) {
      throw PlaybackException(
        code = "unsupported_media",
        message = "当前播放器未启用 direct-dash 合流。",
      )
    }
    val initial = try {
      api.create(fileId, deviceId, capabilities, preferredTransports)
    } catch (error: ApiException) {
      throw mapApiError(error)
    }
    val resolved = resolveCreation(initial)
    return resolved
  }

  suspend fun refresh(ticketId: String): AcquiredPlayback {
    var leader = false
    val batch =
      refreshMutex.withLock {
        val existing = refreshInFlight
        if (existing != null && existing.ticketId == ticketId) {
          existing
        } else {
          leader = true
          RefreshBatch(ticketId).also { refreshInFlight = it }
        }
      }

    if (leader) {
      val outcome =
        try {
          Result.success(api.refresh(ticketId))
        } catch (error: ApiException) {
          Result.failure(mapRefreshError(error))
        } catch (error: CancellationException) {
          Result.failure(error)
        } catch (error: Throwable) {
          Result.failure(error)
        }
      // Clear the in-flight slot before publishing completion. A caller that
      // arrives after this point must obtain the next one-time transport, not
      // replay an already-consumed response. Callers already waiting on this
      // batch still receive the same result.
      withContext(NonCancellable) {
        refreshMutex.withLock {
          if (refreshInFlight === batch) {
            refreshInFlight = null
          }
        }
        batch.result.complete(outcome)
      }
    }
    val response = batch.result.await().getOrThrow()
    val issuance = response.issuance
    if (issuance.ticketId != ticketId) {
      throw PlaybackException(
        code = "protocol_error",
        message = "播放票据身份发生变化，请重新播放。",
      )
    }
    if (issuance.state != PlaybackTicketState.CONSUMING) {
      throw stateError(issuance.state)
    }
    val transport = issuance.transport
      ?: throw PlaybackException(
        code = "protocol_error",
        message = "播放票据未包含传输方式。",
      )
    requireMergeCapability(transport)
    return AcquiredPlayback(
      ticketId = issuance.ticketId,
      transport = transport,
      durationSeconds = issuance.media?.durationSeconds ?: 0.0,
      remainingTransports = issuance.remainingTransports,
    )
  }

  private suspend fun resolveCreation(response: PlaybackTicketResponse): AcquiredPlayback {
    val issuance = response.issuance
    if (issuance.state == PlaybackTicketState.CONSUMING) {
      return consuming(issuance)
    }
    if (issuance.state != PlaybackTicketState.PROBING) {
      throw stateError(issuance.state)
    }

    var delayMillis =
      ((response.retryAfterSeconds ?: 5) * 1000L).coerceAtLeast(pollDelayMillis)
    val deadline = System.currentTimeMillis() + probeTimeoutMillis
    var current: PlaybackTicketStatus = try {
      api.status(issuance.ticketId)
    } catch (error: ApiException) {
      throw mapApiError(error)
    }
    while (true) {
          when (current.state) {
            PlaybackTicketState.READY,
            PlaybackTicketState.CONSUMING,
            -> {
              try {
                return refresh(issuance.ticketId)
              } catch (error: PlaybackException) {
                // A concurrent claim may have moved the ticket to probing or
                // returned the retry action. Poll again instead of treating it
                // as a terminal playback failure.
                if (error.code != "playback_probing" &&
                  error.code != "playback_refresh_retry"
                ) {
                  throw error
                }
              }
            }
        PlaybackTicketState.PROBING -> Unit
        else -> throw stateError(current.state)
      }
      if (System.currentTimeMillis() >= deadline) {
        throw PlaybackException(
          code = "probe_timeout",
          message = "媒体准备超时，请稍后重试。",
        )
      }
      delay(delayMillis.coerceAtLeast(pollDelayMillis))
      delayMillis = pollDelayMillis
      current = try {
        api.status(issuance.ticketId)
      } catch (error: ApiException) {
        throw mapApiError(error)
      }
    }
  }

  private fun consuming(issuance: PlaybackTicketIssuance): AcquiredPlayback {
    val transport = issuance.transport ?: throw PlaybackException(
      code = "protocol_error",
      message = "播放票据未包含传输方式。",
    )
    val checkedTransport: PlaybackTransport = transport
    requireMergeCapability(checkedTransport)
    return AcquiredPlayback(
      ticketId = issuance.ticketId,
      transport = checkedTransport,
      durationSeconds = issuance.media?.durationSeconds ?: 0.0,
      remainingTransports = issuance.remainingTransports,
    )
  }

  private fun stateError(state: PlaybackTicketState): PlaybackException = when (state) {
    PlaybackTicketState.UNSUPPORTED -> PlaybackException(
      code = "unsupported_media",
      message = "服务器不支持该媒体的播放格式。",
    )
    PlaybackTicketState.REVOKED -> PlaybackException(
      code = "playback_revoked",
      message = "播放授权已失效，请重新授权。",
      reauthRequired = true,
    )
    PlaybackTicketState.EXPIRED,
    PlaybackTicketState.EXHAUSTED,
    PlaybackTicketState.FAILED,
    -> PlaybackException(
      code = "playback_ticket_expired",
      message = "播放票据已失效，请重试。",
      requestNewTicket = true,
    )
    PlaybackTicketState.PROBING -> PlaybackException(
      code = "playback_probing",
      message = "媒体仍在准备中。",
    )
    PlaybackTicketState.READY -> PlaybackException(
      code = "playback_not_consumed",
      message = "播放传输尚未签发，请重试。",
      requestNewTicket = true,
    )
    PlaybackTicketState.CONSUMING -> PlaybackException(
      code = "protocol_error",
      message = "播放票据状态无效。",
    )
  }

  private fun mapRefreshError(error: ApiException): PlaybackException {
    val action = error.details["action"]?.toString()
    return when {
      error.httpStatus == 403 || action == "reauthorize" -> PlaybackException(
        code = "playback_revoked",
        message = "播放授权已失效，请重新授权。",
        reauthRequired = true,
        cause = error,
      )
      error.httpStatus == 410 || action == "request_new_ticket" -> PlaybackException(
        code = "playback_ticket_expired",
        message = "播放票据已失效，请重试。",
        requestNewTicket = true,
        cause = error,
      )
      error.httpStatus == 409 && action == "status" -> PlaybackException(
        code = "playback_probing",
        message = "媒体仍在准备中，请稍后重试。",
        cause = error,
      )
      error.httpStatus == 409 && action == "retry" -> PlaybackException(
        code = "playback_refresh_retry",
        message = "播放授权正在刷新，请重试。",
        cause = error,
      )
      else -> mapApiError(error)
    }
  }

  private fun mapApiError(error: ApiException): PlaybackException = when {
    error.isReauthRequired -> PlaybackException(
      code = error.code,
      message = "登录已失效，请重新授权。",
      reauthRequired = true,
      cause = error,
    )
    error.code == ApiException.FEATURE_DISABLED -> PlaybackException(
      code = error.code,
      message = "服务器已关闭原生播放。",
      cause = error,
    )
    error.httpStatus == 410 -> PlaybackException(
      code = "playback_ticket_expired",
      message = "播放票据已失效，请重试。",
      requestNewTicket = true,
      cause = error,
    )
    error.code == "src_not_found" || error.code == ApiException.NOT_FOUND -> PlaybackException(
      code = "playback_not_found",
      message = "找不到可播放的文件。",
      cause = error,
    )
    else -> PlaybackException(
      code = error.code,
      message = error.message,
      cause = error,
    )
  }

  private fun requireMergeCapability(transport: PlaybackTransport) {
    if (
      transport.kind == PlaybackTransportKind.DIRECT_DASH &&
        !capabilities.supportsDashMerge
    ) {
      throw PlaybackException(
        code = "unsupported_media",
        message = "当前播放器未启用 direct-dash 合流。",
      )
    }
  }
}

/**
 * The transport fallback order is exactly the v1 order. A failed transport is
 * never selected twice in one call chain.
 */
class PlaybackTransportFallback(
  private val refresh: suspend (String) -> AcquiredPlayback,
) {
  suspend fun next(
    current: AcquiredPlayback,
    failedKind: PlaybackTransportKind,
  ): AcquiredPlayback {
    if (current.remainingTransports.isEmpty()) {
      throw PlaybackException(
        code = "playback_exhausted",
        message = "所有播放方式均不可用。",
      )
    }
    val next = refresh(current.ticketId)
    if (next.ticketId != current.ticketId) {
      throw PlaybackException(
        code = "protocol_error",
        message = "播放票据身份发生变化，请重新播放。",
      )
    }
    if (
      next.transport.kind == failedKind ||
        next.transport.kind !in current.remainingTransports ||
        !PlaybackTransportPolicy.isAllowedFallback(failedKind, next.transport.kind)
    ) {
      throw PlaybackException(
        code = "protocol_error",
        message = "回退播放方式没有前进。",
      )
    }
    return next
  }
}

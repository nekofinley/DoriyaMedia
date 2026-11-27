package com.doriyamedia.core.player

import com.doriyamedia.core.network.PlaybackStream
import com.doriyamedia.core.network.PlaybackStreamRole
import com.doriyamedia.core.network.PlaybackSubtitle
import com.doriyamedia.core.network.PlaybackTransport
import com.doriyamedia.core.network.PlaybackTransportKind

/**
 * Product-facing alias for the protocol transport. Keeping one model avoids
 * copying URLs, capabilities or headers between layers just to change a name.
 */
typealias StreamSpec = PlaybackStream
typealias PlaybackTransportSpec = PlaybackTransport
typealias SubtitleSpec = PlaybackSubtitle

enum class PlaybackFailureCode {
  TICKET_REFRESH_FAILED,
  TICKET_REFRESH_UNAVAILABLE,
  RECOVERY_EXHAUSTED,
  RETRY_SUPPRESSED,
  UNSUPPORTED_TRANSPORT,
  INVALID_SOURCE,
  SOURCE_SETUP_FAILED,
}

sealed interface PlaybackRecoveryResult {
  data class Retrying(
    val transport: PlaybackTransportSpec,
    val positionMs: Long,
    val usedFallback: Boolean,
  ) : PlaybackRecoveryResult

  data class Failed(
    val code: PlaybackFailureCode,
    val cause: Throwable? = null,
    val reauthRequired: Boolean = false,
    val requestNewTicket: Boolean = false,
  ) : PlaybackRecoveryResult
}

data class AudioTrackOption(
  val id: String,
  val label: String,
  val language: String?,
  val codec: String?,
  val channels: Int,
  val selected: Boolean,
)

/**
 * A currently available audio track. [id] is an opaque index generated from
 * the live Tracks snapshot, never a URL, header value or capability.
 */
data class AudioTrackSelection(
  val option: AudioTrackOption,
  internal val trackGroup: androidx.media3.common.TrackGroup,
  internal val trackIndex: Int,
)

internal data class ValidatedTransport(
  val source: PlaybackTransportSpec,
  val kind: PlaybackTransportKind,
  val muxed: StreamSpec,
  val subtitles: List<SubtitleSpec>,
)

internal fun PlaybackTransportSpec.validatedForPlayer(): ValidatedTransport {
  require(kind != PlaybackTransportKind.DIRECT_DASH) {
    "direct-dash is not supported by the A2 single-stream player"
  }
  require(streams.isNotEmpty()) { "Playback transport has no stream" }

  val muxed = streams.singleOrNull { it.role == PlaybackStreamRole.MUXED }
    ?: throw IllegalArgumentException("Playback transport requires one muxed stream")

  return ValidatedTransport(
    source = this,
    kind = kind,
    muxed = muxed,
    subtitles = subtitles,
  )
}

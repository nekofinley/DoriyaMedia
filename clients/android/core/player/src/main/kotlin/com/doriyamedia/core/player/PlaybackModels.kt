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
  FALLBACK_UNAVAILABLE,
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
  val muxed: StreamSpec?,
  val video: StreamSpec?,
  val audio: StreamSpec?,
  val subtitles: List<SubtitleSpec>,
) {
  val primary: StreamSpec
    get() = muxed ?: checkNotNull(video)
}

internal fun PlaybackTransportSpec.validatedForPlayer(): ValidatedTransport {
  require(streams.isNotEmpty()) { "Playback transport has no stream" }

  if (kind == PlaybackTransportKind.DIRECT_DASH) {
    require(streams.size == 2) {
      "direct-dash requires exactly one video and one audio stream"
    }
    val video = streams.singleOrNull { it.role == PlaybackStreamRole.VIDEO }
      ?: throw IllegalArgumentException("direct-dash requires exactly one video stream")
    val audio = streams.singleOrNull { it.role == PlaybackStreamRole.AUDIO }
      ?: throw IllegalArgumentException("direct-dash requires exactly one audio stream")
    require(streams.none { it.role == PlaybackStreamRole.MUXED }) {
      "direct-dash must not contain a muxed stream"
    }
    require(normalizedMime(video.mime) == "video/mp4") {
      "direct-dash video stream must be video/mp4"
    }
    require(normalizedMime(audio.mime) == "audio/mp4") {
      "direct-dash audio stream must be audio/mp4"
    }
    require(!video.range && !audio.range) {
      "direct-dash streams must not claim range support"
    }
    return ValidatedTransport(
      source = this,
      kind = kind,
      muxed = null,
      video = video,
      audio = audio,
      subtitles = subtitles,
    )
  }

  val muxed = streams.singleOrNull { it.role == PlaybackStreamRole.MUXED }
    ?: throw IllegalArgumentException("Playback transport requires one muxed stream")
  require(streams.size == 1) {
    "A single-stream transport must not contain extra streams"
  }

  return ValidatedTransport(
    source = this,
    kind = kind,
    muxed = muxed,
    video = null,
    audio = null,
    subtitles = subtitles,
  )
}

private fun normalizedMime(raw: String): String =
  raw.substringBefore(';').trim().lowercase()

package com.doriyamedia.feature.player

import com.doriyamedia.core.network.PlaybackSubtitle
import com.doriyamedia.core.network.PlaybackTransportKind
import com.doriyamedia.core.player.TextTrackOption

enum class PlayerPhase { IDLE, PREPARING, READY, BUFFERING, PAUSED, ERROR }

data class TrackOption(
  val id: String,
  val label: String,
  val language: String?,
  val selected: Boolean,
)

data class SubtitleOption(
  val id: String,
  val label: String,
  val language: String,
  val selectable: Boolean,
)

data class PlayerUiState(
  val phase: PlayerPhase = PlayerPhase.IDLE,
  val engine: PlaybackEngine = PlaybackEngine.MEDIA3,
  val engineFallbackReason: String? = null,
  val playing: Boolean = false,
  val positionMs: Long = 0,
  val durationMs: Long = 0,
  val transport: PlaybackTransportKind? = null,
  val errorCode: String? = null,
  val errorMessage: String? = null,
  val reauthRequired: Boolean = false,
  val canRetry: Boolean = false,
  val audioTracks: List<TrackOption> = emptyList(),
  val selectedAudioTrack: String? = null,
  val subtitleTracks: List<SubtitleOption> = emptyList(),
  val selectedSubtitle: String? = null,
)

fun PlaybackSubtitle.toOption(): SubtitleOption = SubtitleOption(
  id = id,
  label = label,
  language = language,
  selectable = format.equals("vtt", ignoreCase = true) && !url.isNullOrBlank(),
)

/**
 * Media3 prefixes track IDs with the merged child index (for example
 * `1:subtitle-a`). Ticket IDs stay unprefixed, so both forms must resolve to
 * the same user-facing track.
 */
internal fun subtitleIdMatches(actualId: String, expectedId: String): Boolean =
  actualId == expectedId || actualId.endsWith(":$expectedId")

internal fun reconcileSubtitleTracks(
  ticketTracks: List<SubtitleOption>,
  actualTracks: List<TextTrackOption>,
): List<SubtitleOption> {
  if (actualTracks.isEmpty()) return ticketTracks
  return actualTracks.map { actual ->
    val ticket = ticketTracks.firstOrNull { subtitleIdMatches(actual.id, it.id) }
    SubtitleOption(
      id = actual.id,
      label = actual.label,
      language = actual.language ?: ticket?.language.orEmpty(),
      selectable = true,
    )
  }
}

internal fun resolveSelectedSubtitle(
  actualTracks: List<TextTrackOption>,
  requestedId: String?,
): String? {
  if (requestedId != null) {
    actualTracks.firstOrNull { subtitleIdMatches(it.id, requestedId) }?.let { return it.id }
  }
  return actualTracks.firstOrNull { it.selected }?.id
}

internal fun subtitleFailureIds(
  failedUrl: String?,
  parserFailure: Boolean,
  subtitles: List<PlaybackSubtitle>,
  alreadyFailed: Set<String>,
): Set<String> {
  val remaining = subtitles.filterNot { subtitle -> subtitle.id in alreadyFailed }
  if (remaining.isEmpty()) return emptySet()
  remaining.firstOrNull { subtitle -> subtitle.url != null && subtitle.url == failedUrl }
    ?.let { return setOf(it.id) }
  return if (parserFailure) {
    remaining.map { subtitle -> subtitle.id }.toSet()
  } else {
    emptySet()
  }
}

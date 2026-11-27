package com.doriyamedia.core.player

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.Tracks
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.trackselection.DefaultTrackSelector
import java.util.Locale

internal data class AudioFormatSnapshot(
  val label: String?,
  val language: String?,
  val sampleMimeType: String?,
  val channelCount: Int,
  val selected: Boolean,
)

internal data class TextFormatSnapshot(
  val id: String?,
  val label: String?,
  val language: String?,
  val selected: Boolean,
)

data class TextTrackOption(
  val id: String,
  val label: String,
  val language: String?,
  val selected: Boolean,
)

internal fun mapAudioOptions(formats: List<AudioFormatSnapshot>): List<AudioTrackOption> =
  formats.mapIndexed { index, format ->
    val language = format.language?.takeIf { it.isNotBlank() }
    val codec =
      format.sampleMimeType
        ?.substringBefore(';')
        ?.substringAfterLast('/')
        ?.trim()
        ?.takeIf { it.isNotBlank() }
    val fallback =
      listOfNotNull(
        language,
        codec,
        format.channelCount.takeIf { it > 0 }?.let { "${it}ch" },
      ).joinToString(", ").ifEmpty { "Audio ${index + 1}" }
    AudioTrackOption(
      id = "audio-$index",
      label = safeTrackLabel(format.label) ?: fallback,
      language = language,
      codec = codec,
      channels = format.channelCount,
      selected = format.selected,
    )
  }

internal fun mapTextOptions(formats: List<TextFormatSnapshot>): List<TextTrackOption> =
  formats.mapIndexed { index, format ->
    val language = format.language?.takeIf { it.isNotBlank() }
    TextTrackOption(
      id = safeTextTrackId(format.id, "text-$index"),
      label =
        safeTrackLabel(format.label)
          ?: language
          ?: "字幕 ${index + 1}",
      language = language,
      selected = format.selected,
    )
  }

private fun safeTrackLabel(raw: String?): String? {
  val value = raw?.trim().orEmpty()
  if (value.isEmpty() || value.length > 80) return null
  if (
    value.any { it.isISOControl() } ||
      "://" in value ||
      "?" in value ||
      "=" in value
  ) {
    return null
  }
  return value
}

private fun safeTextTrackId(raw: String?, fallback: String): String {
  val value = raw?.trim().orEmpty()
  if (
    value.isEmpty() ||
      value.length > 128 ||
      value.any { it.isISOControl() } ||
      "://" in value ||
      "?" in value ||
      "=" in value
  ) {
    return fallback
  }
  return value
}

private data class TextTrackSelection(
  val option: TextTrackOption,
  val trackGroup: androidx.media3.common.TrackGroup,
  val trackIndex: Int,
)

/**
 * Audio track lookup and switching from the player's current Tracks snapshot.
 * It exposes only labels, language, codec and channel count; URL/header fields
 * never enter the option model.
 */
@OptIn(UnstableApi::class)
class PlaybackTrackSelector(
  private val player: ExoPlayer,
  private val trackSelector: DefaultTrackSelector,
) {
  fun audioTracks(): List<AudioTrackSelection> {
    val pairs = mutableListOf<Pair<Tracks.Group, Int>>()
    player.currentTracks.groups.forEach { group ->
      if (group.type != C.TRACK_TYPE_AUDIO) return@forEach
      for (trackIndex in 0 until group.length) {
        pairs += group to trackIndex
      }
    }
    val options =
      mapAudioOptions(
        pairs.map { (group, trackIndex) ->
          val format = group.getTrackFormat(trackIndex)
          AudioFormatSnapshot(
            label = format.label,
            language = format.language,
            sampleMimeType = format.sampleMimeType,
            channelCount = format.channelCount,
            selected = group.isTrackSelected(trackIndex),
          )
        },
      )
    return pairs.mapIndexed { index, (group, trackIndex) ->
      AudioTrackSelection(
        option = options[index],
        trackGroup = group.mediaTrackGroup,
        trackIndex = trackIndex,
      )
    }
  }

  fun audioOptions(): List<AudioTrackOption> = audioTracks().map { it.option }

  fun selectedAudioOption(): AudioTrackOption? = audioOptions().firstOrNull { it.selected }

  fun textOptions(): List<TextTrackOption> = textTracks().map { it.option }

  fun selectedTextOption(): TextTrackOption? =
    textOptions().firstOrNull { it.selected }

  fun selectAudio(optionId: String): Boolean {
    val selection = audioTracks().firstOrNull { it.option.id == optionId } ?: return false
    val parameters = trackSelector.buildUponParameters()
      .clearOverridesOfType(C.TRACK_TYPE_AUDIO)
      .setOverrideForType(
        TrackSelectionOverride(selection.trackGroup, selection.trackIndex),
      )
      .build()
    trackSelector.setParameters(parameters)
    return true
  }

  fun selectText(optionId: String): Boolean {
    val selection = textTracks().firstOrNull { it.option.id == optionId } ?: return false
    val parameters = trackSelector.buildUponParameters()
      .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, false)
      .clearOverridesOfType(C.TRACK_TYPE_TEXT)
      .setOverrideForType(
        TrackSelectionOverride(selection.trackGroup, selection.trackIndex),
      )
      .build()
    trackSelector.setParameters(parameters)
    return true
  }

  fun clearAudioOverride() {
    trackSelector.setParameters(
      trackSelector.buildUponParameters().clearOverridesOfType(C.TRACK_TYPE_AUDIO).build(),
    )
  }

  fun disableText(): Unit {
    trackSelector.setParameters(
      trackSelector.buildUponParameters()
        .clearOverridesOfType(C.TRACK_TYPE_TEXT)
        .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true)
        .build(),
    )
  }

  private fun textTracks(): List<TextTrackSelection> {
    val pairs = mutableListOf<Pair<Tracks.Group, Int>>()
    player.currentTracks.groups.forEach { group ->
      if (group.type != C.TRACK_TYPE_TEXT) return@forEach
      for (trackIndex in 0 until group.length) {
        pairs += group to trackIndex
      }
    }
    val options =
      mapTextOptions(
        pairs.map { (group, trackIndex) ->
          val format = group.getTrackFormat(trackIndex)
          TextFormatSnapshot(
            id = format.id,
            label = format.label,
            language = format.language,
            selected = group.isTrackSelected(trackIndex),
          )
        },
      )
    return pairs.mapIndexed { index, (group, trackIndex) ->
      TextTrackSelection(
        option = options[index],
        trackGroup = group.mediaTrackGroup,
        trackIndex = trackIndex,
      )
    }
  }
}

/** Maps a Media3 error to a stable, non-sensitive reason for the UI layer. */
object PlaybackErrorMapper {
  fun publicCode(errorCode: Int): String =
    when (errorCode) {
      androidx.media3.common.PlaybackException.ERROR_CODE_IO_BAD_HTTP_STATUS ->
        "http_status"
      androidx.media3.common.PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_FAILED,
      androidx.media3.common.PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_TIMEOUT ->
        "network"
      androidx.media3.common.PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED,
      androidx.media3.common.PlaybackException.ERROR_CODE_PARSING_MANIFEST_UNSUPPORTED,
      androidx.media3.common.PlaybackException.ERROR_CODE_DECODING_FORMAT_UNSUPPORTED ->
        "unsupported_media"
      androidx.media3.common.PlaybackException.ERROR_CODE_IO_FILE_NOT_FOUND ->
        "not_found"
      else -> "playback_failed"
    }

  fun sourceCode(code: PlaybackFailureCode): String =
    code.name.lowercase(Locale.ROOT)
}

package com.doriyamedia.feature.player

import com.doriyamedia.core.network.PlaybackSubtitle
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import com.doriyamedia.core.network.PlaybackTransportKind
import com.doriyamedia.core.player.TextTrackOption
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PlayerSubtitleMappingTest {
  private val ticketTracks =
    listOf(
      SubtitleOption("subtitle-a", "English", "en", selectable = true),
      SubtitleOption("subtitle-b", "English SDH", "en", selectable = true),
    )

  @Test
  fun mergedTrackIdsReplaceTicketIdsInTheUi() {
    val actual =
      listOf(
        TextTrackOption("1:subtitle-a", "English", "en", selected = true),
        TextTrackOption("2:subtitle-b", "English SDH", "en", selected = false),
      )

    val tracks = reconcileSubtitleTracks(ticketTracks, actual)

    assertEquals(listOf("1:subtitle-a", "2:subtitle-b"), tracks.map { it.id })
    assertEquals("English SDH", tracks[1].label)
    assertTrue(tracks.all { it.selectable })
  }

  @Test
  fun ticketSelectionResolvesToTheMergedTrack() {
    val actual =
      listOf(
        TextTrackOption("1:subtitle-a", "English", "en", selected = true),
        TextTrackOption("2:subtitle-b", "English SDH", "en", selected = false),
      )

    assertEquals(
      "2:subtitle-b",
      resolveSelectedSubtitle(actual, requestedId = "subtitle-b"),
    )
  }

  @Test
  fun emptyActualTracksKeepTheTicketListVisible() {
    assertFalse(reconcileSubtitleTracks(ticketTracks, emptyList()).isEmpty())
    assertEquals(ticketTracks, reconcileSubtitleTracks(ticketTracks, emptyList()))
  }

  @Test
  fun failedSubtitleIsDisabledWithoutTouchingOtherTracks() {
    val subtitles =
      listOf(
        subtitle("subtitle-a", "https://media.example/a.vtt"),
        subtitle("subtitle-b", "https://media.example/b.vtt"),
      )

    assertEquals(
      setOf("subtitle-a"),
      subtitleFailureIds(
        failedUrl = "https://media.example/a.vtt",
        parserFailure = false,
        subtitles = subtitles,
        alreadyFailed = emptySet(),
      ),
    )
  }

  @Test
  fun malformedParserFailureDisablesOnlyRemainingSubtitles() {
    val subtitles =
      listOf(
        subtitle("subtitle-a", "https://media.example/a.vtt"),
        subtitle("subtitle-b", "https://media.example/b.vtt"),
      )

    assertEquals(
      setOf("subtitle-b"),
      subtitleFailureIds(
        failedUrl = null,
        parserFailure = true,
        subtitles = subtitles,
        alreadyFailed = setOf("subtitle-a"),
      ),
    )
    assertTrue(
      subtitleFailureIds(
        failedUrl = "https://media.example/media.mp4",
        parserFailure = false,
        subtitles = subtitles,
        alreadyFailed = emptySet(),
      ).isEmpty(),
    )
  }

  @Test
  fun subtitleFailureNoticeIsFixedCopyAndShownForEverySubtitleDisable() {
    assertEquals(
      SUBTITLE_DISABLED_NOTICE,
      subtitleFailureNotice(setOf("subtitle-a")),
    )
    assertEquals(
      SUBTITLE_DISABLED_NOTICE,
      subtitleFailureNotice(setOf("subtitle-b")),
    )
    assertEquals(null, subtitleFailureNotice(emptySet()))
  }

  @Test
  fun subtitleNoticeNeverCarriesAUrlOrHeader() {
    assertEquals(SUBTITLE_DISABLED_NOTICE, sanitizedTextNotice(SUBTITLE_DISABLED_NOTICE))
    assertEquals(
      null,
      sanitizedTextNotice("字幕加载失败 https://media.example/a.vtt?token=secret"),
    )
    assertEquals(null, sanitizedTextNotice("Authorization: Bearer secret"))
    assertEquals(null, sanitizedTextNotice("Referer=https://secret.example/"))
  }

  @Test
  fun onlyDecodeAndUnsupportedContainerErrorsUseTheDecodeFastPath() {
    assertTrue(playbackErrorNeedsDecodeFallback(PlaybackException.ERROR_CODE_DECODING_FAILED))
    assertTrue(
      playbackErrorNeedsDecodeFallback(
        PlaybackException.ERROR_CODE_DECODING_FORMAT_UNSUPPORTED,
      ),
    )
    assertTrue(
      playbackErrorNeedsDecodeFallback(
        PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED,
      ),
    )
    assertFalse(playbackErrorNeedsDecodeFallback(PlaybackException.ERROR_CODE_IO_BAD_HTTP_STATUS))
    assertFalse(playbackErrorNeedsDecodeFallback(PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_FAILED))
    assertTrue(decodeFailureNotice(PlaybackTransportKind.DIRECT_HTTP, false) != null)
  }

  @Test
  fun stopCommandIsInterceptedWhileOtherPlayerCommandsPassThrough() {
    assertEquals(PlaybackCommandAction.Stop, playbackCommandAction(Player.COMMAND_STOP))
    assertEquals(
      PlaybackCommandAction.PassThrough,
      playbackCommandAction(Player.COMMAND_PLAY_PAUSE),
    )
    assertEquals(
      PlaybackCommandAction.PassThrough,
      playbackCommandAction(Player.COMMAND_SEEK_TO_NEXT),
    )
  }

  private fun subtitle(id: String, url: String) =
    PlaybackSubtitle(
      id = id,
      language = "en",
      label = id,
      format = "vtt",
      url = url,
      isDefault = false,
      forced = false,
    )
}

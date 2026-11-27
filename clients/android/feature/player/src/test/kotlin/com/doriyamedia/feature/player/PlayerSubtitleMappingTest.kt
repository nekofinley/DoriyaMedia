package com.doriyamedia.feature.player

import com.doriyamedia.core.network.PlaybackSubtitle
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

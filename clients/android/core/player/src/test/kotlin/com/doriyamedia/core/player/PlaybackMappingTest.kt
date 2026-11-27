package com.doriyamedia.core.player

import androidx.media3.common.C
import com.doriyamedia.core.network.PlaybackSubtitle
import com.doriyamedia.core.network.PlaybackStreamRole
import com.doriyamedia.core.network.PlaybackTransport
import com.doriyamedia.core.network.PlaybackTransportKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PlaybackMappingTest {
  @Test
  fun vttSubtitlesBecomeMedia3ConfigurationsAndPgsIsSkipped() {
    val subtitles =
      listOf(
        subtitle(
          id = "sub_zh",
          language = "zh-Hans",
          label = "简体中文",
          format = "vtt",
          url = "https://media.example/subtitle.vtt",
          isDefault = true,
          forced = true,
        ),
        subtitle(
          id = "sub_pgs",
          language = "jpn",
          label = "日语 PGS",
          format = "pgs",
          url = null,
        ),
      )

    val mapped =
      subtitleMappings(subtitles, PlaybackTransportKind.DIRECT_HTTP)
    assertEquals(1, mapped.size)
    val item = mapped.single()
    assertEquals("sub_zh", item.id)
    assertEquals("zh-Hans", item.language)
    assertEquals("简体中文", item.label)
    assertEquals("text/vtt", item.mimeType)
    assertTrue(item.selectionFlags and C.SELECTION_FLAG_DEFAULT != 0)
    assertTrue(item.selectionFlags and C.SELECTION_FLAG_FORCED != 0)
    assertEquals(C.ROLE_FLAG_SUBTITLE, item.roleFlags)
  }

  @Test
  fun unsafeOrNonHttpsSubtitleUrlsAreDropped() {
    val subtitles =
      listOf(
        subtitle("a", format = "vtt", url = "http://media.example/a.vtt"),
        subtitle("b", format = "vtt", url = "https://user:pass@media.example/b.vtt"),
        subtitle("c", format = "vtt", url = "https://media.example/c.vtt#fragment"),
        subtitle("d", format = "vtt", url = "not-a-url"),
        subtitle("e", format = "vtt", url = "https://media.example/e.vtt"),
      )

    val mapped =
      subtitleMappings(subtitles, PlaybackTransportKind.SERVER_HLS)

    assertEquals(listOf("e"), mapped.map { it.id })
  }

  @Test
  fun mediaItemCarriesMuxedMimeAndOnlyVttConfigurations() {
    val stream = streamSpec("https://media.example/video.mp4")
    val subtitles =
      listOf(
        subtitle("vtt", format = "vtt", url = "https://media.example/a.vtt"),
        subtitle("pgs", format = "pgs", url = null),
      )
    val mapped = subtitleMappings(subtitles, PlaybackTransportKind.DIRECT_HTTP)

    assertEquals("video/mp4", stream.mime)
    assertEquals(listOf("vtt"), mapped.map { it.id })
    assertEquals("text/vtt", mapped.single().mimeType)
  }

  @Test
  fun hlsMimeIsRecognizedWithParametersAndCase() {
    assertTrue(isHls("application/vnd.apple.mpegurl"))
    assertTrue(isHls("Application/X-MpegURL; charset=utf-8"))
    assertFalse(isHls("video/mp4"))
    assertFalse(isHls(null))
  }

  @Test
  fun audioMappingUsesStableOpaqueIdsAndSafeLabels() {
    val options =
      mapAudioOptions(
        listOf(
          AudioFormatSnapshot(
            label = "Japanese 5.1",
            language = "ja",
            sampleMimeType = "audio/mp4a-latm",
            channelCount = 6,
            selected = false,
          ),
          AudioFormatSnapshot(
            label = "https://secret.example/capability?token=abc",
            language = "en",
            sampleMimeType = "audio/eac3; codecs=eac3",
            channelCount = 2,
            selected = true,
          ),
          AudioFormatSnapshot(
            label = null,
            language = null,
            sampleMimeType = null,
            channelCount = 0,
            selected = false,
          ),
        ),
      )

    assertEquals(listOf("audio-0", "audio-1", "audio-2"), options.map { it.id })
    assertEquals("Japanese 5.1", options[0].label)
    assertEquals("mp4a-latm", options[0].codec)
    assertEquals(6, options[0].channels)
    assertEquals("en, eac3, 2ch", options[1].label)
    assertEquals("eac3", options[1].codec)
    assertEquals("Audio 3", options[2].label)
    assertTrue(options[1].selected)
    options.forEach {
      assertFalse(it.id.contains("https"))
      assertFalse(it.label.contains("secret"))
      assertFalse(it.label.contains("token"))
    }
  }

  @Test
  fun textMappingKeepsDistinctSameLanguageTracksSelectable() {
    val options =
      mapTextOptions(
        listOf(
          TextFormatSnapshot(
            id = "sub_en_1",
            label = "English",
            language = "en",
            selected = true,
          ),
          TextFormatSnapshot(
            id = "sub_en_2",
            label = "English SDH",
            language = "en",
            selected = false,
          ),
          TextFormatSnapshot(
            id = "https://secret.example/subtitle?token=abc",
            label = "https://secret.example/subtitle?token=abc",
            language = null,
            selected = false,
          ),
        ),
      )

    assertEquals(listOf("sub_en_1", "sub_en_2", "text-2"), options.map { it.id })
    assertEquals(listOf("English", "English SDH", "字幕 3"), options.map { it.label })
    assertTrue(options[0].selected)
    assertFalse(options[1].selected)
    options.forEach {
      assertFalse(it.id.contains("secret"))
      assertFalse(it.id.contains("token"))
      assertFalse(it.label.contains("secret"))
      assertFalse(it.label.contains("token"))
    }
  }

  @Test
  fun transportValidationRequiresExactlyOneMuxedStream() {
    val valid =
      transport(
        streams = listOf(streamSpec("https://media.example/v.mp4")),
      ).validatedForPlayer()
    assertEquals("https://media.example/v.mp4", valid.muxed?.url)

    val failure =
      runCatching {
        transport(
          streams =
            listOf(
              streamSpec("https://media.example/v.mp4", role = com.doriyamedia.core.network.PlaybackStreamRole.VIDEO),
            ),
        ).validatedForPlayer()
      }
    assertTrue(failure.exceptionOrNull() is IllegalArgumentException)
  }

  @Test
  fun directDashValidationRequiresOneVideoAndOneAudioWithoutMuxed() {
    val valid =
      transport(
        kind = PlaybackTransportKind.DIRECT_DASH,
        streams =
          listOf(
            streamSpec(
              "https://video.example/video.mp4",
              role = PlaybackStreamRole.VIDEO,
              mime = "video/mp4",
              range = false,
            ),
            streamSpec(
              "https://audio.example/audio.mp4",
              role = PlaybackStreamRole.AUDIO,
              mime = "audio/mp4",
              range = false,
            ),
          ),
      ).validatedForPlayer()
    assertEquals(PlaybackStreamRole.VIDEO, valid.video?.role)
    assertEquals(PlaybackStreamRole.AUDIO, valid.audio?.role)
    assertEquals("https://video.example/video.mp4", valid.primary.url)
    assertEquals(null, valid.muxed)

    val missingAudio =
      runCatching {
        transport(
          kind = PlaybackTransportKind.DIRECT_DASH,
          streams =
            listOf(
              streamSpec(
                "https://video.example/video.mp4",
                role = PlaybackStreamRole.VIDEO,
                mime = "video/mp4",
              ),
            ),
        ).validatedForPlayer()
      }
    assertTrue(missingAudio.exceptionOrNull() is IllegalArgumentException)
  }

  @Test
  fun subtitleWithoutUrlIsNeverGivenToMedia3() {
    val mapped =
      subtitleMappings(
        listOf(
          PlaybackSubtitle(
            id = "pgs",
            language = "jpn",
            label = "PGS",
            format = "pgs",
            url = null,
            isDefault = true,
            forced = false,
          ),
        ),
        PlaybackTransportKind.DIRECT_HTTP,
      )
    assertTrue(mapped.isEmpty())
  }

  @Test
  fun directHttpSubtitlesUseServerPolicyAndMayLiveOnLan() {
    assertEquals(
      PlaybackTransportKind.SERVER_PROXY,
      subtitleTransportKind(PlaybackTransportKind.DIRECT_HTTP),
    )
    val mapped =
      subtitleMappings(
        listOf(
          subtitle(
            "lan",
            url = "https://192.168.1.20/api/v1/playback/subtitle-sessions/ss_x/subtitle.vtt",
          ),
        ),
        PlaybackTransportKind.DIRECT_HTTP,
      )
    assertEquals(listOf("lan"), mapped.map { it.id })
    assertEquals(
      PlaybackTransportKind.SERVER_PROXY,
      subtitleTransportKind(PlaybackTransportKind.DIRECT_DASH),
    )
  }

  private fun subtitle(
    id: String,
    language: String = "en",
    label: String = id,
    format: String = "vtt",
    url: String?,
    isDefault: Boolean = false,
    forced: Boolean = false,
  ) =
    PlaybackSubtitle(
      id = id,
      language = language,
      label = label,
      format = format,
      url = url,
      isDefault = isDefault,
      forced = forced,
    )
}

internal fun transport(
  kind: PlaybackTransportKind = PlaybackTransportKind.DIRECT_HTTP,
  streams: List<com.doriyamedia.core.network.PlaybackStream> =
    listOf(streamSpec("https://media.example/video.mp4")),
  subtitles: List<PlaybackSubtitle> = emptyList(),
): PlaybackTransport =
  PlaybackTransport(kind = kind, streams = streams, subtitles = subtitles)

package com.doriyamedia.core.player

import android.net.Uri
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DataSource
import androidx.media3.exoplayer.hls.HlsMediaSource
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.MergingMediaSource
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import androidx.media3.extractor.Extractor
import androidx.media3.extractor.ExtractorsFactory
import androidx.media3.extractor.text.DefaultSubtitleParserFactory
import androidx.media3.extractor.text.SubtitleExtractor
import com.doriyamedia.core.network.PlaybackTransportKind
import com.doriyamedia.core.network.PlaybackStreamRole
import java.util.Locale

@OptIn(UnstableApi::class)
class PlaybackMediaSourceFactory(
  private val dataSourceFactory: (StreamSpec, PlaybackTransportKind) -> DataSource.Factory,
) {
  constructor(playerDataSourceFactory: PlaybackDataSourceFactory) : this(
    { stream, kind -> playerDataSourceFactory.create(stream, kind) },
  )

  fun create(transport: PlaybackTransportSpec): MediaSource {
    val validated =
      try {
        transport.validatedForPlayer()
      } catch (failure: IllegalArgumentException) {
        throw PlaybackSourceException(PlaybackFailureCode.INVALID_SOURCE, failure)
      }
    val primary = validated.primary
    val primaryHeaders = sanitizeStream(primary, validated.kind)
    val mainSources =
      when (validated.kind) {
        PlaybackTransportKind.DIRECT_DASH -> {
          val video = validated.video ?: error("validated direct-dash has no video")
          val audio = validated.audio ?: error("validated direct-dash has no audio")
          listOf(
            createStreamSource(video, validated.kind, sanitizeStream(video, validated.kind)),
            createStreamSource(audio, validated.kind, sanitizeStream(audio, validated.kind)),
          )
        }
        else ->
          listOf(
            createStreamSource(primary, validated.kind, primaryHeaders),
          )
      }
    val subtitles =
      try {
        subtitleMappings(validated.subtitles, validated.kind)
      } catch (failure: PlaybackUrlException) {
        throw PlaybackSourceException(PlaybackFailureCode.INVALID_SOURCE, failure)
      }
    val subtitleParserFactory = DefaultSubtitleParserFactory()
    val subtitleSources =
      subtitles.map { subtitle ->
        val configuration = toSubtitleConfiguration(subtitle)
        // Every sidecar is anchored to its own origin. Reusing the muxed
        // client would reject a server-hosted subtitle when direct media lives
        // on a CDN with a different origin.
        val subtitleStream =
          StreamSpec(
            role = PlaybackStreamRole.SUBTITLE,
            url = subtitle.url,
            mime = subtitle.mimeType,
            headers = primaryHeaders,
            range = false,
          )
        val subtitleFactory =
          dataSourceFactory(subtitleStream, subtitleTransportKind(validated.kind))
        createSubtitleSource(subtitleFactory, subtitleParserFactory, configuration)
      }
    val sources = mainSources + subtitleSources
    return if (sources.size == 1) {
      sources.single()
    } else {
      MergingMediaSource(sources.first(), *sources.drop(1).toTypedArray())
    }
  }

  private fun sanitizeStream(
    stream: StreamSpec,
    kind: PlaybackTransportKind,
  ): Map<String, String> {
    val headers =
      try {
        PlaybackHeaders.sanitize(stream.headers)
      } catch (failure: PlaybackHeaderException) {
        throw PlaybackSourceException(PlaybackFailureCode.INVALID_SOURCE, failure)
      }
    try {
      PlaybackUrlPolicy.validate(stream.url, kind)
    } catch (failure: PlaybackUrlException) {
      throw PlaybackSourceException(PlaybackFailureCode.INVALID_SOURCE, failure)
    }
    return headers
  }

  private fun createStreamSource(
    stream: StreamSpec,
    kind: PlaybackTransportKind,
    headers: Map<String, String>,
  ): MediaSource {
    val mediaItem =
      try {
        buildMediaItem(stream, emptyList(), kind)
      } catch (failure: PlaybackUrlException) {
        throw PlaybackSourceException(PlaybackFailureCode.INVALID_SOURCE, failure)
      }
    val factory = dataSourceFactory(stream.copy(headers = headers), kind)
    return if (isHls(stream.mime)) {
      HlsMediaSource.Factory(factory).createMediaSource(mediaItem)
    } else {
      DefaultMediaSourceFactory(factory).createMediaSource(mediaItem)
    }
  }

  /**
   * Media3 1.11 disables the legacy text-sample path, so a VTT sidecar must be parsed
   * during extraction into application/x-media3-cues samples.
   */
  private fun createSubtitleSource(
    sourceFactory: DataSource.Factory,
    parserFactory: DefaultSubtitleParserFactory,
    subtitle: MediaItem.SubtitleConfiguration,
  ): MediaSource {
    val format =
      Format.Builder()
        .setSampleMimeType(subtitle.mimeType)
        .setLanguage(subtitle.language)
        .setSelectionFlags(subtitle.selectionFlags)
        .setRoleFlags(subtitle.roleFlags)
        .setLabel(subtitle.label)
        .setId(subtitle.id)
        .build()
    if (format.sampleMimeType == null || !parserFactory.supportsFormat(format)) {
      throw PlaybackSourceException(PlaybackFailureCode.INVALID_SOURCE)
    }
    val cueFormat =
      format
        .buildUpon()
        .setSampleMimeType(MimeTypes.APPLICATION_MEDIA3_CUES)
        .setCodecs(format.sampleMimeType)
        .setCueReplacementBehavior(parserFactory.getCueReplacementBehavior(format))
        .build()
    val extractors =
      ExtractorsFactory {
        arrayOf<Extractor>(SubtitleExtractor(parserFactory.create(format), cueFormat))
      }
    return ProgressiveMediaSource.Factory(sourceFactory, extractors)
      .createMediaSource(MediaItem.fromUri(subtitle.uri))
  }
}

class PlaybackSourceException(
  val code: PlaybackFailureCode,
  cause: Throwable? = null,
) : IllegalArgumentException(code.name, cause)

internal fun buildMediaItem(
  stream: StreamSpec,
  subtitles: List<SubtitleSpec>,
  kind: PlaybackTransportKind,
): MediaItem {
  val builder =
    MediaItem.Builder()
      .setUri(stream.url)
      .setMimeType(stream.mime)
  val subtitleConfigs = subtitleMappings(subtitles, kind).map(::toSubtitleConfiguration)
  if (subtitleConfigs.isNotEmpty()) {
    builder.setSubtitleConfigurations(subtitleConfigs)
  }
  return builder.build()
}

internal data class SubtitleMapping(
  val id: String,
  val url: String,
  val mimeType: String,
  val language: String,
  val label: String,
  val selectionFlags: Int,
  val roleFlags: Int,
)

/**
 * Only VTT has a URL-backed Media3 mapping. PGS is rendered by Media3 only when
 * embedded in the container; the protocol's URL-less PGS entry is not a
 * sideloadable text track and is intentionally omitted.
 */
internal fun subtitleMappings(
  subtitles: List<SubtitleSpec>,
  kind: PlaybackTransportKind,
): List<SubtitleMapping> =
  subtitles.mapNotNull { subtitle ->
    if (!subtitle.format.trim().equals("vtt", ignoreCase = true)) {
      return@mapNotNull null
    }
    val url = subtitle.url?.trim().orEmpty()
    if (url.isEmpty()) {
      return@mapNotNull null
    }
    try {
      PlaybackUrlPolicy.validate(url, subtitleTransportKind(kind))
    } catch (_: PlaybackUrlException) {
      return@mapNotNull null
    }

    SubtitleMapping(
      id = subtitle.id,
      url = url,
      mimeType = "text/vtt",
      language = subtitle.language,
      label = subtitle.label,
      selectionFlags =
        (if (subtitle.isDefault) C.SELECTION_FLAG_DEFAULT else 0) or
          (if (subtitle.forced) C.SELECTION_FLAG_FORCED else 0),
      roleFlags = C.ROLE_FLAG_SUBTITLE,
    )
  }

/**
 * Direct media is restricted to public hosts. Its VTT sidecars are issued by
 * the configured server, so they must follow server transport policy and may
 * legitimately live on a LAN host.
 */
internal fun subtitleTransportKind(kind: PlaybackTransportKind): PlaybackTransportKind =
  if (
    kind == PlaybackTransportKind.DIRECT_HTTP ||
      kind == PlaybackTransportKind.DIRECT_DASH
  ) {
    PlaybackTransportKind.SERVER_PROXY
  } else {
    kind
  }

private fun toSubtitleConfiguration(mapping: SubtitleMapping): MediaItem.SubtitleConfiguration =
  MediaItem.SubtitleConfiguration.Builder(Uri.parse(mapping.url))
      .setMimeType(mapping.mimeType)
      .setLanguage(mapping.language)
      .setLabel(mapping.label)
      .setId(mapping.id)
      .setSelectionFlags(mapping.selectionFlags)
      .setRoleFlags(mapping.roleFlags)
      .build()

internal fun isHls(mime: String?): Boolean {
  val normalized = mime?.substringBefore(';')?.trim()?.lowercase(Locale.ROOT)
  return normalized == "application/vnd.apple.mpegurl" ||
    normalized == "application/x-mpegurl"
}

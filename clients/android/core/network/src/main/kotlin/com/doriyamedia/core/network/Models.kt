package com.doriyamedia.core.network

data class Meta(
  val contractVersion: Int,
  val serverVersion: String,
  val minimumAndroidVersion: String?,
  val features: Map<String, Boolean>,
)

data class DeviceAuthorizationStart(
  val authorizationId: String,
  val deviceCode: String,
  val userCode: String,
  val verificationUri: String,
  val verificationUriComplete: String,
  val expiresInSeconds: Int,
  val intervalSeconds: Int,
)

data class DeviceAuthorizationStatus(
  val state: String,
  val expiresAt: String?,
)

data class TokenPair(
  val accessToken: String,
  val refreshToken: String,
  val expiresInSeconds: Int,
  val refreshExpiresInSeconds: Int,
  val device: Device,
  val user: UserSummary,
)

data class Device(
  val id: String,
  val name: String,
  val platform: String,
  val clientVersion: String,
  val createdAt: String?,
  val lastSeenAt: String?,
  val revokedAt: String?,
)

data class UserSummary(val id: Long, val name: String, val role: String?)

data class Library(val id: Long, val name: String, val type: String)

data class Item(
  val id: Long,
  val libraryId: Long,
  val type: String,
  val parentId: Long?,
  val name: String,
  val originalTitle: String?,
  val year: Int?,
  val overview: String?,
  val posterPath: String?,
  val backdropPath: String?,
  val stillPath: String?,
  val rating: Double?,
  val genres: String?,
  val season: Int?,
  val episode: Int?,
  val airDate: String?,
  val sourceType: String?,
)

data class EpisodeSummary(
  val item: Item,
  val fileId: Long?,
  val versions: List<Version>,
)

data class Version(val id: Long, val label: String, val size: Long, val current: Boolean)

data class MediaFile(
  val id: Long,
  val size: Long,
  val label: String,
  val durationSeconds: Double?,
  val container: String?,
  val videoCodec: String?,
  val width: Int?,
  val height: Int?,
  val audioCodecs: List<String>,
  val subtitleLanguages: List<String>,
)

data class ItemDetail(
  val item: Item,
  val library: Library?,
  val seasons: List<Season>,
  val episodes: List<EpisodeSummary>,
  val show: Item?,
  val files: List<MediaFile>,
)

data class Season(val item: Item, val episodes: List<Item>)

data class Home(
  val continueWatching: List<ContinueWatching>,
  val recentMovies: List<Item>,
  val recentShows: List<Item>,
  val movieTotal: Long,
  val showTotal: Long,
  val libraries: List<Library>,
)

data class ContinueWatching(
  val item: Item,
  val fileId: Long,
  val position: Double,
  val duration: Double,
  val percent: Double,
)

data class Progress(
  val fileId: Long,
  val itemId: Long?,
  val position: Double,
  val duration: Double,
)

data class Page<T>(val items: List<T>, val total: Int)

enum class PlaybackTicketState {
  PROBING, READY, CONSUMING, UNSUPPORTED, FAILED, EXPIRED, REVOKED, EXHAUSTED;

  companion object {
    fun parse(raw: String): PlaybackTicketState = when (raw) {
      "probing" -> PROBING
      "ready" -> READY
      "consuming" -> CONSUMING
      "unsupported" -> UNSUPPORTED
      "failed" -> FAILED
      "expired" -> EXPIRED
      "revoked" -> REVOKED
      "exhausted" -> EXHAUSTED
      else -> throw ProtocolException("Unknown playback ticket state.")
    }
  }
}

enum class PlaybackTransportKind {
  DIRECT_HTTP, SERVER_PROXY, SERVER_HLS, DIRECT_DASH;

  val wireName: String
    get() = when (this) {
      DIRECT_HTTP -> "direct-http"
      SERVER_PROXY -> "server-proxy"
      SERVER_HLS -> "server-hls"
      DIRECT_DASH -> "direct-dash"
    }

  companion object {
    /**
     * Legacy Media3 single-stream transports. direct-dash is additive and is
     * only advertised when the server flag and client merge capability agree.
     */
    val SUPPORTED = listOf(DIRECT_HTTP, SERVER_PROXY, SERVER_HLS)
    val ORDERED_WITH_DASH_MERGE =
      listOf(DIRECT_HTTP, DIRECT_DASH, SERVER_PROXY, SERVER_HLS)

    fun parse(raw: String): PlaybackTransportKind = when (raw) {
      "direct-http" -> DIRECT_HTTP
      "server-proxy" -> SERVER_PROXY
      "server-hls" -> SERVER_HLS
      "direct-dash" -> DIRECT_DASH
      else -> throw ProtocolException("Unknown playback transport.")
    }
  }
}

enum class PlaybackStreamRole {
  MUXED, VIDEO, AUDIO, SUBTITLE;

  companion object {
    fun parse(raw: String): PlaybackStreamRole = when (raw) {
      "muxed" -> MUXED
      "video" -> VIDEO
      "audio" -> AUDIO
      "subtitle" -> SUBTITLE
      else -> throw ProtocolException("Unknown playback stream role.")
    }
  }
}

data class PlaybackStream(
  val role: PlaybackStreamRole,
  val url: String,
  val mime: String,
  val headers: Map<String, String>,
  val range: Boolean,
)

data class PlaybackSubtitle(
  val id: String,
  val language: String,
  val label: String,
  val format: String,
  val url: String?,
  val isDefault: Boolean,
  val forced: Boolean,
)

data class PlaybackTransport(
  val kind: PlaybackTransportKind,
  val streams: List<PlaybackStream>,
  val subtitles: List<PlaybackSubtitle>,
)

data class PlaybackAudioTrack(
  val codec: String,
  val channels: Int,
  val language: String?,
)

data class PlaybackMediaSummary(
  val container: String,
  val durationSeconds: Double,
  val videoCodec: String,
  val width: Int?,
  val height: Int?,
  val bitDepth: Int?,
  val audio: List<PlaybackAudioTrack>,
)

data class PlaybackTicketIssuance(
  val ticketId: String,
  val state: PlaybackTicketState,
  val expiresAt: String,
  val media: PlaybackMediaSummary?,
  val transport: PlaybackTransport?,
  val remainingTransports: List<PlaybackTransportKind>,
  val message: String?,
  val failureCode: String?,
)

data class PlaybackTicketStatus(
  val ticketId: String,
  val state: PlaybackTicketState,
  val expiresAt: String,
  val media: PlaybackMediaSummary?,
  val remainingTransports: List<PlaybackTransportKind>,
  val message: String?,
  val failureCode: String?,
)

data class PlaybackTicketResponse(
  val issuance: PlaybackTicketIssuance,
  val retryAfterSeconds: Int?,
  val statusPath: String?,
)

data class PlaybackClientCapabilities(
  val platform: String = "android",
  val version: String = ApiClient.CLIENT_VERSION,
  val engine: String = "media3",
  val containers: List<String> = listOf("mp4", "mkv", "ts"),
  val videoCodecs: List<String> = listOf("h264", "hevc"),
  val audioCodecs: List<String> = listOf("aac", "eac3", "opus"),
  val subtitleCodecs: List<String> = listOf("text"),
  val supportsDashMerge: Boolean = false,
  val supportsRange: Boolean = true,
  val supportsHeaders: Boolean = true,
) {
  internal fun toJson(): Map<String, Any?> = mapOf(
    "platform" to platform,
    "version" to version,
    "engine" to engine,
    "containers" to containers,
    "video_codecs" to videoCodecs,
    "audio_codecs" to audioCodecs,
    "subtitle_codecs" to subtitleCodecs,
    "supports_dash_merge" to supportsDashMerge,
    "supports_range" to supportsRange,
    "supports_headers" to supportsHeaders,
  )
}

data class StoredSession(
  val schemaVersion: Int,
  val serverBaseUrl: String,
  val accessToken: String,
  val accessExpiresAtEpochSeconds: Long,
  val refreshToken: String,
  val deviceId: String,
  val deviceName: String,
  val userName: String,
  val userId: Long,
) {
  companion object {
    const val SCHEMA_VERSION = 1
  }
}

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

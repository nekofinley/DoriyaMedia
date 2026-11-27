package com.doriyamedia.feature.library

import com.doriyamedia.core.network.Device
import com.doriyamedia.core.network.Home
import com.doriyamedia.core.network.Item
import com.doriyamedia.core.network.ItemDetail
import com.doriyamedia.core.network.Library
import com.doriyamedia.core.network.Page
import com.doriyamedia.core.network.Progress
import com.doriyamedia.core.network.UserSummary

class FakeLibraryApi(
  var home: Home = sampleHome(),
  var libraries: List<Library> = sampleHome().libraries,
  var items: Page<Item> = Page(sampleHome().recentMovies, 1),
  var detail: ItemDetail = sampleDetail(),
  var progress: Progress = Progress(501, 101, 10.0, 100.0),
  var devices: List<Device> = emptyList(),
  var user: UserSummary = UserSummary(42, "example-user", "user"),
) : LibraryApi {
  var homeError: Throwable? = null
  var detailError: Throwable? = null
  var itemsError: Throwable? = null
  var devicesError: Throwable? = null
  var revoked: MutableList<String> = mutableListOf()
  var progressWrites: MutableList<Triple<Long, Double, Double>> = mutableListOf()

  override suspend fun home(): Home {
    homeError?.let { throw it }
    return home
  }

  override suspend fun libraries(): List<Library> = libraries

  override suspend fun items(
    libraryId: Long,
    type: String?,
    search: String?,
    offset: Int,
    limit: Int,
  ): Page<Item> {
    itemsError?.let { throw it }
    return items
  }

  override suspend fun item(itemId: Long): ItemDetail {
    detailError?.let { throw it }
    return detail
  }

  override suspend fun artwork(itemId: Long, kind: String): ByteArray =
    throw com.doriyamedia.core.network.ApiException("not_found", "no artwork", 404)

  override suspend fun progress(fileId: Long): Progress = progress

  override suspend fun progressList(): List<Progress> = listOf(progress)

  override suspend fun writeProgress(fileId: Long, position: Double, duration: Double) {
    progressWrites += Triple(fileId, position, duration)
  }

  override suspend fun devices(): List<Device> {
    devicesError?.let { throw it }
    return devices
  }

  override suspend fun revokeDevice(deviceId: String) {
    revoked += deviceId
    devices = devices.map {
      if (it.id == deviceId) it.copy(revokedAt = "2026-11-27T00:00:00Z") else it
    }
  }

  override suspend fun me(): UserSummary = user
}

fun sampleItem(
  id: Long = 101,
  type: String = "movie",
  name: String = "Example Movie",
  episode: Int? = null,
) = Item(
  id = id,
  libraryId = 1,
  type = type,
  parentId = null,
  name = name,
  originalTitle = null,
  year = 2026,
  overview = "A safe example overview.",
  posterPath = "poster.jpg",
  backdropPath = null,
  stillPath = null,
  rating = 8.4,
  genres = "[\"Drama\"]",
  season = null,
  episode = episode,
  airDate = null,
  sourceType = "webdav",
)

fun sampleHome() = Home(
  continueWatching = emptyList(),
  recentMovies = listOf(sampleItem()),
  recentShows = emptyList(),
  movieTotal = 1,
  showTotal = 0,
  libraries = listOf(Library(1, "Movies", "movie")),
)

fun sampleDetail() = ItemDetail(
  item = sampleItem(),
  library = Library(1, "Movies", "movie"),
  seasons = emptyList(),
  episodes = emptyList(),
  show = null,
  files = emptyList(),
)

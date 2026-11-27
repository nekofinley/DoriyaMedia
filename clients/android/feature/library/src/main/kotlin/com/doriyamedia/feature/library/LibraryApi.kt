package com.doriyamedia.feature.library

import com.doriyamedia.core.network.Device
import com.doriyamedia.core.network.Home
import com.doriyamedia.core.network.Item
import com.doriyamedia.core.network.ItemDetail
import com.doriyamedia.core.network.Library
import com.doriyamedia.core.network.Page
import com.doriyamedia.core.network.Progress
import com.doriyamedia.core.network.UserSummary
import com.doriyamedia.core.security.SessionManager

/**
 * Read/write surface used by the feature. Kept as an interface so view models
 * can be tested without a server or token storage.
 */
interface LibraryApi {
  suspend fun home(): Home
  suspend fun libraries(): List<Library>
  suspend fun items(
    libraryId: Long,
    type: String?,
    search: String?,
    offset: Int,
    limit: Int,
  ): Page<Item>
  suspend fun item(itemId: Long): ItemDetail
  suspend fun artwork(itemId: Long, kind: String): ByteArray
  suspend fun progress(fileId: Long): Progress
  suspend fun progressList(): List<Progress>
  suspend fun writeProgress(fileId: Long, position: Double, duration: Double)
  suspend fun devices(): List<Device>
  suspend fun revokeDevice(deviceId: String)
  suspend fun me(): UserSummary
}

/**
 * Authenticated implementation. Every call goes through [SessionManager] so an
 * expired access token is refreshed once and never reaches the UI.
 */
class SessionLibraryApi(private val session: SessionManager) : LibraryApi {
  override suspend fun home(): Home =
    session.withAccessToken { token, api -> api.home(token) }

  override suspend fun libraries(): List<Library> =
    session.withAccessToken { token, api -> api.libraries(token) }

  override suspend fun items(
    libraryId: Long,
    type: String?,
    search: String?,
    offset: Int,
    limit: Int,
  ): Page<Item> = session.withAccessToken { token, api ->
    api.items(token, libraryId, type, search, roots = false, offset = offset, limit = limit)
  }

  override suspend fun item(itemId: Long): ItemDetail =
    session.withAccessToken { token, api -> api.item(token, itemId) }

  override suspend fun artwork(itemId: Long, kind: String): ByteArray =
    session.withAccessToken { token, api -> api.artwork(token, itemId, kind) }

  override suspend fun progress(fileId: Long): Progress =
    session.withAccessToken { token, api -> api.progress(token, fileId) }

  override suspend fun progressList(): List<Progress> =
    session.withAccessToken { token, api -> api.progressList(token) }

  override suspend fun writeProgress(fileId: Long, position: Double, duration: Double) =
    session.withAccessToken { token, api ->
      api.writeProgress(token, fileId, position, duration)
    }

  override suspend fun devices(): List<Device> =
    session.withAccessToken { token, api -> api.devices(token) }

  override suspend fun revokeDevice(deviceId: String) =
    session.withAccessToken { token, api -> api.revokeDevice(token, deviceId) }

  override suspend fun me(): UserSummary =
    session.withAccessToken { token, api -> api.me(token) }
}

package com.doriyamedia.core.network

import com.google.gson.JsonObject
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.Headers
import okhttp3.HttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response

private const val JSON_LIMIT_BYTES = 4L * 1024 * 1024
private const val ARTWORK_LIMIT_BYTES = 32L * 1024 * 1024
private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()

/**
 * API v1 transport. It knows nothing about token storage: callers pass the
 * access token for each authenticated call, so nothing is cached in a log or
 * a static field.
 */
class ApiClient(
  val endpoint: ServerEndpoint,
  private val client: OkHttpClient = OkHttpClient(),
) {
  companion object {
    const val CLIENT_VERSION = "0.1.0"
  }

  suspend fun meta(): Meta {
    val body = getJson("/api/v1/meta", token = null)
    val minimum = Json.optObject(body, "minimum_client_versions")
    val features = Json.optObject(body, "features") ?: JsonObject()
    return Meta(
      contractVersion = Json.optInt(body, "contract_version")
        ?: throw ProtocolException("Missing contract_version."),
      serverVersion = Json.requireString(body, "server_version"),
      minimumAndroidVersion = minimum?.let { Json.optString(it, "android") },
      features = features.entrySet().associate { (key, value) ->
        key to value.asBoolean
      },
    )
  }

  suspend fun startDeviceAuthorization(
    deviceName: String,
    codeChallenge: String,
  ): DeviceAuthorizationStart {
    val body = postJson(
      "/api/v1/auth/device/authorizations",
      token = null,
      json = mapOf(
        "device_name" to deviceName,
        "platform" to "android",
        "client_version" to CLIENT_VERSION,
        "code_challenge" to codeChallenge,
        "code_challenge_method" to "S256",
      ),
    )
    return parseStart(body)
  }

  suspend fun deviceAuthorizationStatus(authorizationId: String): DeviceAuthorizationStatus {
    val body = getJson("/api/v1/auth/device/authorizations/$authorizationId", token = null)
    return DeviceAuthorizationStatus(
      state = Json.requireString(body, "state"),
      expiresAt = Json.optString(body, "expires_at"),
    )
  }

  suspend fun deviceToken(deviceCode: String, codeVerifier: String): DeviceTokenResult {
    val response = execute(
      request = jsonRequest(
        "/api/v1/auth/device/token",
        token = null,
        json = mapOf("device_code" to deviceCode, "code_verifier" to codeVerifier),
      ),
    )
    response.use {
      if (it.code == 202) {
        val body = Json.parseObject(readJsonBody(it))
        return DeviceTokenResult.Pending(
          state = Json.requireString(body, "state"),
          retryAfterSeconds = Json.optInt(body, "retry_after_seconds") ?: 5,
          expiresAt = Json.optString(body, "expires_at"),
        )
      }
      if (it.code != 200) throw errorFromResponse(it)
      return DeviceTokenResult.Tokens(parseTokenPair(Json.parseObject(readJsonBody(it))))
    }
  }

  suspend fun refresh(refreshToken: String): TokenPair {
    val body = postJson(
      "/api/v1/auth/refresh",
      token = null,
      json = mapOf("refresh_token" to refreshToken),
    )
    return parseTokenPair(body)
  }

  suspend fun logout(accessToken: String) {
    val response = execute(
      Request.Builder()
        .url(endpoint.url("/api/v1/auth/logout"))
        .header("Authorization", "Bearer $accessToken")
        .post(ByteArray(0).toRequestBody(null))
        .build(),
    )
    response.use {
      if (it.code != 204 && it.code != 401) throw errorFromResponse(it)
    }
  }

  suspend fun me(accessToken: String): UserSummary {
    val body = getJson("/api/v1/me", accessToken)
    val user = Json.optObject(body, "user") ?: throw ProtocolException("Missing user.")
    return UserSummary(
      id = Json.optLong(user, "id") ?: throw ProtocolException("Missing user id."),
      name = Json.requireString(user, "name"),
      role = Json.optString(user, "role"),
    )
  }

  suspend fun devices(accessToken: String): List<Device> {
    val body = getJson("/api/v1/devices", accessToken)
    return Json.optArray(body, "devices").orEmpty().map(::parseDevice)
  }

  suspend fun revokeDevice(accessToken: String, deviceId: String) {
    val response = execute(
      Request.Builder()
        .url(endpoint.url("/api/v1/devices/$deviceId"))
        .header("Authorization", "Bearer $accessToken")
        .delete()
        .build(),
    )
    response.use {
      if (it.code != 200 && it.code != 404) throw errorFromResponse(it)
    }
  }

  suspend fun libraries(accessToken: String): List<Library> =
    getArray("/api/v1/libraries", accessToken).map(::parseLibrary)

  suspend fun home(accessToken: String): Home {
    val body = getJson("/api/v1/home", accessToken)
    return Home(
      continueWatching = Json.optArray(body, "continue_watching").orEmpty().map {
        ContinueWatching(
          item = parseItem(Json.optObject(it, "item") ?: throw ProtocolException("Missing item.")),
          fileId = Json.optLong(it, "file_id") ?: throw ProtocolException("Missing file_id."),
          position = Json.optDouble(it, "position") ?: 0.0,
          duration = Json.optDouble(it, "duration") ?: 0.0,
          percent = Json.optDouble(it, "percent") ?: 0.0,
        )
      },
      recentMovies = Json.optArray(body, "recent_movies").orEmpty().map(::parseItem),
      recentShows = Json.optArray(body, "recent_shows").orEmpty().map(::parseItem),
      movieTotal = Json.optLong(body, "movie_total") ?: 0,
      showTotal = Json.optLong(body, "show_total") ?: 0,
      libraries = Json.optArray(body, "libraries").orEmpty().map(::parseLibrary),
    )
  }

  suspend fun items(
    accessToken: String,
    libraryId: Long,
    type: String? = null,
    search: String? = null,
    sort: String? = null,
    roots: Boolean = false,
    offset: Int = 0,
    limit: Int = 60,
  ): Page<Item> {
    val url = endpoint.url("/api/v1/items").newBuilder()
      .addQueryParameter("library_id", libraryId.toString())
      .addQueryParameter("roots", roots.toString())
      .addQueryParameter("offset", offset.toString())
      .addQueryParameter("limit", limit.toString())
      .apply {
        if (!type.isNullOrEmpty()) addQueryParameter("type", type)
        if (!search.isNullOrEmpty()) addQueryParameter("search", search)
        if (!sort.isNullOrEmpty()) addQueryParameter("sort", sort)
      }
      .build()
    val body = getJson(url, accessToken)
    return Page(
      items = Json.optArray(body, "items").orEmpty().map(::parseItem),
      total = Json.optInt(body, "total") ?: 0,
    )
  }

  suspend fun item(accessToken: String, itemId: Long): ItemDetail {
    val body = getJson("/api/v1/items/$itemId", accessToken)
    return ItemDetail(
      item = parseItem(Json.optObject(body, "item") ?: throw ProtocolException("Missing item.")),
      library = Json.optObject(body, "library")?.let(::parseLibrary),
      seasons = Json.optArray(body, "seasons").orEmpty().map {
        Season(
          item = parseItem(it),
          episodes = Json.optArray(it, "episodes").orEmpty().map(::parseItem),
        )
      },
      episodes = Json.optArray(body, "episodes").orEmpty().map {
        EpisodeSummary(
          item = parseItem(it),
          fileId = Json.optLong(it, "file_id"),
          versions = Json.optArray(it, "versions").orEmpty().map { version ->
            Version(
              id = Json.optLong(version, "id") ?: 0,
              label = Json.optString(version, "label") ?: "",
              size = Json.optLong(version, "size") ?: 0,
              current = Json.optBoolean(version, "current") ?: false,
            )
          },
        )
      },
      show = Json.optObject(body, "show")?.let(::parseItem),
      files = Json.optArray(body, "files").orEmpty().map(::parseMediaFile),
    )
  }

  suspend fun artwork(accessToken: String, itemId: Long, kind: String): ByteArray {
    require(kind in setOf("poster", "backdrop", "still")) { "Unsupported artwork kind." }
    val request = Request.Builder()
      .url(endpoint.url("/api/v1/items/$itemId/artwork/$kind"))
      .header("Authorization", "Bearer $accessToken")
      .get()
      .build()
    val response = execute(request)
    response.use {
      if (it.code != 200) throw errorFromResponse(it)
      return readBody(it, ARTWORK_LIMIT_BYTES)
    }
  }

  suspend fun progress(accessToken: String, fileId: Long): Progress {
    val body = getJson(
      endpoint.url("/api/v1/progress").newBuilder()
        .addQueryParameter("file_id", fileId.toString())
        .build(),
      accessToken,
    )
    return parseProgress(body)
  }

  suspend fun progressList(accessToken: String): List<Progress> {
    val body = getArray("/api/v1/progress", accessToken)
    return body.map(::parseProgress)
  }

  suspend fun writeProgress(
    accessToken: String,
    fileId: Long,
    position: Double,
    duration: Double,
  ) {
    require(position.isFinite() && duration.isFinite() && duration > 0 && position >= 0 && position <= duration) {
      "Progress values are outside the valid range."
    }
    val response = execute(
      jsonRequest(
        "/api/v1/progress/$fileId",
        token = accessToken,
        json = mapOf("position" to position, "duration" to duration),
        method = "PUT",
      ),
    )
    response.use {
      if (it.code != 200) throw errorFromResponse(it)
    }
  }

  // --- parsing -------------------------------------------------------------

  private fun parseStart(body: JsonObject): DeviceAuthorizationStart {
    val start = DeviceAuthorizationStart(
      authorizationId = Json.requireString(body, "authorization_id"),
      deviceCode = Json.requireString(body, "device_code"),
      userCode = Json.requireString(body, "user_code"),
      verificationUri = Json.requireString(body, "verification_uri"),
      verificationUriComplete = Json.requireString(body, "verification_uri_complete"),
      expiresInSeconds = Json.optInt(body, "expires_in") ?: 0,
      intervalSeconds = Json.optInt(body, "interval") ?: 0,
    )
    if (!start.authorizationId.startsWith("dva_")) throw ProtocolException("Invalid authorization_id.")
    if (start.expiresInSeconds <= 0 || start.intervalSeconds !in 1..60) {
      throw ProtocolException("Invalid device authorization lifetime.")
    }
    val completeCode = start.verificationUriComplete.substringAfter("?code=", "")
    if (completeCode != start.userCode) {
      throw ProtocolException("The verification URL does not match the user code.")
    }
    return start
  }

  private fun parseTokenPair(body: JsonObject): TokenPair = TokenPair(
    accessToken = Json.requireString(body, "access_token"),
    refreshToken = Json.requireString(body, "refresh_token"),
    expiresInSeconds = Json.optInt(body, "expires_in")
      ?: throw ProtocolException("Missing expires_in."),
    refreshExpiresInSeconds = Json.optInt(body, "refresh_expires_in") ?: 0,
    device = parseDevice(Json.optObject(body, "device") ?: throw ProtocolException("Missing device.")),
    user = Json.optObject(body, "user")?.let {
      UserSummary(
        id = Json.optLong(it, "id") ?: throw ProtocolException("Missing user id."),
        name = Json.requireString(it, "name"),
        role = Json.optString(it, "role"),
      )
    } ?: throw ProtocolException("Missing user."),
  )

  private fun parseDevice(obj: JsonObject): Device = Device(
    id = Json.requireString(obj, "id"),
    name = Json.requireString(obj, "name"),
    platform = Json.requireString(obj, "platform"),
    clientVersion = Json.optString(obj, "client_version") ?: "",
    createdAt = Json.optString(obj, "created_at"),
    lastSeenAt = Json.optString(obj, "last_seen_at"),
    revokedAt = Json.optString(obj, "revoked_at"),
  )

  private fun parseLibrary(obj: JsonObject): Library = Library(
    id = Json.optLong(obj, "id") ?: throw ProtocolException("Missing library id."),
    name = Json.requireString(obj, "name"),
    type = Json.optString(obj, "type") ?: "",
  )

  private fun parseItem(obj: JsonObject): Item = Item(
    id = Json.optLong(obj, "id") ?: throw ProtocolException("Missing item id."),
    libraryId = Json.optLong(obj, "library_id") ?: 0,
    type = Json.requireString(obj, "type"),
    parentId = Json.optLong(obj, "parent_id"),
    name = Json.requireString(obj, "name"),
    originalTitle = Json.optString(obj, "original_title"),
    year = Json.optInt(obj, "year"),
    overview = Json.optString(obj, "overview"),
    posterPath = Json.optString(obj, "poster_path"),
    backdropPath = Json.optString(obj, "backdrop_path"),
    stillPath = Json.optString(obj, "still_path"),
    rating = Json.optDouble(obj, "rating"),
    genres = Json.optString(obj, "genres"),
    season = Json.optInt(obj, "season"),
    episode = Json.optInt(obj, "episode"),
    airDate = Json.optString(obj, "air_date"),
    sourceType = Json.optString(obj, "source_type"),
  )

  private fun parseMediaFile(obj: JsonObject): MediaFile {
    val media = Json.optObject(obj, "media")
    val video = media?.let { Json.optObject(it, "video") }
    val audio = media?.let { Json.optArray(it, "audio") }.orEmpty()
    val subtitles = Json.optArray(obj, "subtitles").orEmpty()
    return MediaFile(
      id = Json.optLong(obj, "id") ?: throw ProtocolException("Missing file id."),
      size = Json.optLong(obj, "size") ?: 0,
      label = Json.optString(obj, "label") ?: "",
      durationSeconds = media?.let { Json.optDouble(it, "duration") },
      container = media?.let { Json.optString(it, "container") },
      videoCodec = video?.let { Json.optString(it, "codec") },
      width = video?.let { Json.optInt(it, "width") },
      height = video?.let { Json.optInt(it, "height") },
      audioCodecs = audio.mapNotNull { Json.optString(it, "codec") },
      subtitleLanguages = subtitles.mapNotNull { Json.optString(it, "lang") },
    )
  }

  private fun parseProgress(obj: JsonObject): Progress = Progress(
    fileId = Json.optLong(obj, "file_id") ?: throw ProtocolException("Missing file_id."),
    itemId = Json.optLong(obj, "item_id"),
    position = Json.optDouble(obj, "position") ?: 0.0,
    duration = Json.optDouble(obj, "duration") ?: 0.0,
  )

  // --- HTTP ----------------------------------------------------------------

  private fun jsonRequest(
    path: String,
    token: String?,
    json: Map<String, Any?>,
    method: String = "POST",
  ): Request {
    val body = GsonBody.encode(json).toRequestBody(JSON_MEDIA_TYPE)
    val builder = Request.Builder()
      .url(endpoint.url(path))
      .header("Accept", "application/json")
      .header("Content-Type", "application/json")
    if (token != null) builder.header("Authorization", "Bearer $token")
    return builder.method(method, body).build()
  }

  private suspend fun getJson(path: String, token: String?): JsonObject =
    getJson(endpoint.url(path), token)

  private suspend fun getJson(url: HttpUrl, token: String?): JsonObject {
    val builder = Request.Builder().url(url).header("Accept", "application/json").get()
    if (token != null) builder.header("Authorization", "Bearer $token")
    val response = execute(builder.build())
    response.use {
      if (it.code != 200) throw errorFromResponse(it)
      return Json.parseObject(readJsonBody(it))
    }
  }

  private suspend fun getArray(path: String, token: String?): List<JsonObject> {
    val builder = Request.Builder()
      .url(endpoint.url(path))
      .header("Accept", "application/json")
      .get()
    if (token != null) builder.header("Authorization", "Bearer $token")
    val response = execute(builder.build())
    response.use {
      if (it.code != 200) throw errorFromResponse(it)
      val raw = readJsonBody(it)
      val element = try {
        com.google.gson.JsonParser.parseString(raw)
      } catch (error: RuntimeException) {
        throw ProtocolException("The server returned invalid JSON.")
      }
      if (!element.isJsonArray) throw ProtocolException("Expected a JSON array.")
      return element.asJsonArray.map {
        it as? JsonObject ?: throw ProtocolException("Expected array objects.")
      }
    }
  }

  private suspend fun postJson(
    path: String,
    token: String?,
    json: Map<String, Any?>,
  ): JsonObject {
    val response = execute(jsonRequest(path, token, json))
    response.use {
      if (it.code !in 200..299) throw errorFromResponse(it)
      return Json.parseObject(readJsonBody(it))
    }
  }

  private suspend fun execute(request: Request): Response = withContext(Dispatchers.IO) {
    try {
      client.newCall(request).execute()
    } catch (error: IOException) {
      throw NetworkException(
        "无法连接服务器，请检查网络或服务器地址。",
        error,
      )
    }
  }

  private fun readJsonBody(response: Response): String =
    readBody(response, JSON_LIMIT_BYTES).toString(Charsets.UTF_8)

  private fun readBody(response: Response, limit: Long): ByteArray {
    val declared = response.body?.contentLength() ?: -1
    if (declared > limit) throw responseTooLarge()
    val stream = response.body?.byteStream() ?: return ByteArray(0)
    val out = java.io.ByteArrayOutputStream()
    val buffer = ByteArray(8192)
    var total = 0L
    while (true) {
      val read = stream.read(buffer)
      if (read < 0) break
      total += read
      if (total > limit) throw responseTooLarge()
      out.write(buffer, 0, read)
    }
    return out.toByteArray()
  }

  private fun responseTooLarge() = ApiException(
    code = "response_too_large",
    message = "服务器响应过大。",
    httpStatus = 0,
  )

  private fun errorFromResponse(response: Response): ApiException {
    val retryAfter = response.header("Retry-After")?.toIntOrNull()
    val raw = try {
      readJsonBody(response)
    } catch (error: ApiException) {
      throw error
    } catch (error: RuntimeException) {
      ""
    }
    return try {
      val envelope = Json.parseObject(raw)
      val error = Json.optObject(envelope, "error")
        ?: throw ProtocolException("Missing error envelope.")
      val details = Json.optObject(error, "details")?.entrySet()?.associate { (key, value) ->
        key to runCatching { value.asString }.getOrNull()
      }.orEmpty()
      ApiException(
        code = Json.optString(error, "code") ?: "internal_error",
        message = Json.optString(error, "message") ?: "请求失败。",
        httpStatus = response.code,
        details = details,
        retryAfterSeconds = retryAfter,
      )
    } catch (error: ProtocolException) {
      ApiException(
        code = if (response.code == 401) ApiException.UNAUTHENTICATED else "internal_error",
        message = "请求失败 (${response.code})。",
        httpStatus = response.code,
        retryAfterSeconds = retryAfter,
      )
    }
  }
}

sealed class DeviceTokenResult {
  data class Pending(
    val state: String,
    val retryAfterSeconds: Int,
    val expiresAt: String?,
  ) : DeviceTokenResult()

  data class Tokens(val pair: TokenPair) : DeviceTokenResult()
}

private object GsonBody {
  private val gson = com.google.gson.Gson()

  fun encode(json: Map<String, Any?>): String =
    gson.toJson(json.mapValues { (_, value) ->
      when (value) {
        is Double -> if (value.isFinite()) value else null
        else -> value
      }
    })
}

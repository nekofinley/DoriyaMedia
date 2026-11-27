package com.doriyamedia.core.security

import com.doriyamedia.core.network.ApiClient
import com.doriyamedia.core.network.ApiException
import com.doriyamedia.core.network.ServerEndpoint
import com.doriyamedia.core.network.StoredSession
import com.doriyamedia.core.network.TokenPair
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

enum class SessionState { SIGNED_OUT, AUTHENTICATED, OFFLINE, BLOCKED }

data class SessionView(
  val state: SessionState,
  val userName: String? = null,
  val deviceName: String? = null,
  val notice: SessionNotice? = null,
)

data class SessionNotice(val code: String, val message: String, val askReauth: Boolean)

/**
 * Owns the native session. Tokens stay inside this class and the encrypted
 * store; UI only observes [SessionView].
 */
class SessionManager(
  private val storage: SessionStorage,
  private val endpoint: () -> ServerEndpoint?,
  private val client: () -> ApiClient?,
  private val nowSeconds: () -> Long = { System.currentTimeMillis() / 1000 },
) {
  private val mutex = Mutex()
  private var session: StoredSession? = null
  private var state: SessionState = SessionState.SIGNED_OUT
  private var notice: SessionNotice? = null
  private var boundServer: String? = null
  private val _view = MutableStateFlow(SessionView(SessionState.SIGNED_OUT))
  val views: StateFlow<SessionView> = _view.asStateFlow()

  suspend fun bindServer(server: ServerEndpoint) {
    mutex.withLock {
      val stored = try {
        storage.read()
      } catch (error: SecureStorageException) {
        storage.clearQuietly()
        notice = SessionNotice(
          code = "secure_storage_corrupt",
          message = "保存的登录信息已损坏，需要重新登录。",
          askReauth = false,
        )
        null
      }
      boundServer = server.display
      session = stored?.takeIf { it.serverBaseUrl == server.display }
      if (stored != null && session == null) storage.clearQuietly()
      state = if (session != null) SessionState.AUTHENTICATED else SessionState.SIGNED_OUT
      publish()
    }
  }

  fun view(): SessionView = _view.value

  private fun publish() {
    _view.value = SessionView(
    state = state,
    userName = session?.userName,
    deviceName = session?.deviceName,
    notice = notice,
    )
  }

  fun currentServer(): String? = boundServer

  /** The authenticated device id, never the access or refresh token. */
  fun currentDeviceId(): String? = session?.deviceId

  fun clearNotice() {
    notice = null
    publish()
  }

  suspend fun adopt(pair: TokenPair) {
    mutex.withLock {
      val base = boundServer ?: throw ApiException(
        code = "invalid_server_url",
        message = "尚未设置服务器地址。",
        httpStatus = 0,
      )
      val next = StoredSession(
        schemaVersion = StoredSession.SCHEMA_VERSION,
        serverBaseUrl = base,
        accessToken = pair.accessToken,
        accessExpiresAtEpochSeconds = nowSeconds() + pair.expiresInSeconds,
        refreshToken = pair.refreshToken,
        deviceId = pair.device.id,
        deviceName = pair.device.name,
        userName = pair.user.name,
        userId = pair.user.id,
      )
      storage.write(next)
      session = next
      state = SessionState.AUTHENTICATED
      notice = null
      publish()
    }
  }

  /**
   * Runs [block] with a fresh access token. A 401 triggers exactly one refresh
   * and retry; terminal refresh failures clear the session.
   */
  suspend fun <T> withAccessToken(block: suspend (String, ApiClient) -> T): T {
    val token = validAccessToken()
    val api = client() ?: throw NetworkUnavailable()
    return try {
      block(token, api)
    } catch (error: ApiException) {
      if (!error.isUnauthorized || error.code == ApiException.DEVICE_REVOKED) {
        if (error.code == ApiException.DEVICE_REVOKED) {
          failSession(error)
        }
        throw error
      }
      val refreshed = refresh(staleAccessToken = token)
      block(refreshed, api)
    }
  }

  suspend fun logout() {
    val token = session?.accessToken
    val api = client()
    mutex.withLock {
      session = null
      state = SessionState.SIGNED_OUT
      notice = null
      storage.clearQuietly()
      publish()
    }
    if (token != null && api != null) {
      runCatching { api.logout(token) }
    }
  }

  suspend fun markOffline(message: String) {
    mutex.withLock {
      if (session != null) {
        state = SessionState.OFFLINE
        notice = SessionNotice("offline", message, askReauth = false)
        publish()
      }
    }
  }

  suspend fun markBlocked(code: String, message: String) {
    mutex.withLock {
      state = SessionState.BLOCKED
      notice = SessionNotice(code, message, askReauth = code == ApiException.DEVICE_REVOKED)
      publish()
    }
  }

  private suspend fun failSession(error: ApiException) {
    mutex.withLock {
      session = null
      state = SessionState.BLOCKED
      notice = SessionNotice(
        code = error.code,
        message = when (error.code) {
          ApiException.DEVICE_REVOKED -> "此设备已被吊销，需要重新授权。"
          ApiException.REFRESH_REUSE_DETECTED -> "登录凭据被重复使用，已撤销，需要重新授权。"
          else -> "登录已失效，需要重新授权。"
        },
        askReauth = true,
      )
      storage.clearQuietly()
      publish()
    }
  }

  private suspend fun validAccessToken(): String {
    mutex.withLock {
      val current = session ?: throw ApiException(
        code = ApiException.UNAUTHENTICATED,
        message = "尚未登录。",
        httpStatus = 401,
      )
      if (current.accessExpiresAtEpochSeconds - ACCESS_SKEW_SECONDS > nowSeconds()) {
        return current.accessToken
      }
    }
    return refresh(staleAccessToken = null)
  }

  private suspend fun refresh(staleAccessToken: String?): String {
    mutex.withLock {
      val current = session ?: throw ApiException(
        code = ApiException.UNAUTHENTICATED,
        message = "尚未登录。",
        httpStatus = 401,
      )
      // Another coroutine already rotated the token while we waited.
      if (staleAccessToken != null &&
        current.accessToken != staleAccessToken &&
        current.accessExpiresAtEpochSeconds - ACCESS_SKEW_SECONDS > nowSeconds()
      ) {
        return current.accessToken
      }
      val api = client() ?: throw NetworkUnavailable()
      val pair = try {
        api.refresh(current.refreshToken)
      } catch (error: ApiException) {
        if (error.isReauthRequired) {
          session = null
          state = SessionState.BLOCKED
          storage.clearQuietly()
          notice = SessionNotice(
            code = error.code,
            message = "登录已失效，需要重新授权。",
            askReauth = true,
          )
          publish()
        } else if (error.code == ApiException.RATE_LIMITED) {
          state = SessionState.OFFLINE
          notice = SessionNotice(
            code = error.code,
            message = "请求过于频繁，请稍后再试。",
            askReauth = false,
          )
          publish()
        } else {
          state = SessionState.OFFLINE
          notice = SessionNotice(
            code = error.code,
            message = error.message,
            askReauth = false,
          )
          publish()
        }
        throw error
      }
      val next = current.copy(
        accessToken = pair.accessToken,
        refreshToken = pair.refreshToken,
        accessExpiresAtEpochSeconds = nowSeconds() + pair.expiresInSeconds,
      )
      storage.write(next)
      session = next
      state = SessionState.AUTHENTICATED
      notice = null
      publish()
      return next.accessToken
    }
  }

  private fun SessionStorage.clearQuietly() {
    runCatching { clear() }
  }

  private companion object {
    const val ACCESS_SKEW_SECONDS = 30
  }
}

class NetworkUnavailable : Exception("服务器地址未设置。")

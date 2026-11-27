package com.doriyamedia.feature.library

import com.doriyamedia.core.network.ApiException
import com.doriyamedia.core.network.Home
import com.doriyamedia.core.network.Item
import com.doriyamedia.core.network.ItemDetail
import com.doriyamedia.core.network.Library
import com.doriyamedia.core.network.NetworkException
import com.doriyamedia.core.network.Page
import com.doriyamedia.core.network.Progress
import com.doriyamedia.core.network.ProtocolException

/**
 * A single user-visible failure. [action] maps to the retry/reauth/upgrade
 * switch in the UI; screens never parse server messages.
 */
data class UiError(
  val code: String,
  val message: String,
  val action: UiAction = UiAction.RETRY,
)

enum class UiAction { RETRY, REAUTH, UPGRADE, DISMISS }

sealed interface LoadState<out T> {
  data object Idle : LoadState<Nothing>
  data object Loading : LoadState<Nothing>
  data class Ready<T>(val value: T) : LoadState<T>
  data class Failed(val error: UiError) : LoadState<Nothing>
}

data class HomeUiState(
  val load: LoadState<Home> = LoadState.Idle,
)

data class BrowseUiState(
  val library: Library? = null,
  val load: LoadState<Page<Item>> = LoadState.Idle,
  val type: String? = null,
  val query: String = "",
)

data class DetailUiState(
  val itemId: Long = 0,
  val load: LoadState<ItemDetail> = LoadState.Idle,
  val progress: Progress? = null,
)

data class LibrariesUiState(
  val load: LoadState<List<Library>> = LoadState.Idle,
)

data class DevicesUiState(
  val load: LoadState<List<com.doriyamedia.core.network.Device>> = LoadState.Idle,
)

/**
 * Maps transport/API failures to a closed UI action. Server messages are shown
 * as-is only for v1 error bodies; anything else uses a local string.
 */
fun Throwable.toUiError(): UiError = when (this) {
  is ApiException -> UiError(
    code = code,
    message = when (code) {
      ApiException.FORBIDDEN -> "当前账号无法使用客户端，请联系管理员。"
      ApiException.FEATURE_DISABLED -> "服务器已关闭原生客户端入口，请使用网页版或联系管理员。"
      else -> message
    },
    action = when (code) {
      ApiException.CLIENT_UPGRADE_REQUIRED -> UiAction.UPGRADE
      ApiException.DEVICE_REVOKED,
      ApiException.REFRESH_TOKEN_INVALID,
      ApiException.REFRESH_REUSE_DETECTED,
      ApiException.UNAUTHENTICATED,
      -> UiAction.REAUTH
      ApiException.FORBIDDEN -> UiAction.DISMISS
      ApiException.FEATURE_DISABLED -> UiAction.DISMISS
      else -> UiAction.RETRY
    },
  )
  is NetworkException -> UiError(
    code = "network_unavailable",
    message = message ?: "网络不可用，请检查连接。",
  )
  is ProtocolException -> UiError(
    code = "protocol_error",
    message = "服务器返回了无法识别的数据，请更新客户端或联系管理员。",
    action = UiAction.UPGRADE,
  )
  else -> UiError(
    code = "unexpected_error",
    message = message ?: "发生未知错误。",
  )
}

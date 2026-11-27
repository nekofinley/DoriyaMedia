package com.doriyamedia.feature.library

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.doriyamedia.core.network.ApiClient
import com.doriyamedia.core.network.ApiException
import com.doriyamedia.core.network.DeviceAuthorizationStart
import com.doriyamedia.core.network.DeviceTokenResult
import com.doriyamedia.core.network.Pkce
import com.doriyamedia.core.security.SessionManager
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/**
 * One device-authorization flow. The verifier and device code stay in this
 * object; the UI only receives the short user code and a browser URL.
 */
data class DeviceAuthUiState(
  val phase: Phase = Phase.IDLE,
  val userCode: String? = null,
  val verificationUrl: String? = null,
  val error: UiError? = null,
) {
  enum class Phase { IDLE, STARTING, WAITING, SUCCESS, FAILED }
}

/**
 * @param openBrowser receives the complete verification URL. It must open a
 * Custom Tab and never receive a token or an authorization id.
 */
class DeviceAuthViewModel(
  private val api: ApiClient,
  private val session: SessionManager,
  private val deviceName: String,
  private val openBrowser: (String) -> Unit,
) : ViewModel() {
  private val _state = MutableStateFlow(DeviceAuthUiState())
  val state: StateFlow<DeviceAuthUiState> = _state.asStateFlow()
  private var flow: DeviceAuthorizationStart? = null
  private var verifier: String? = null
  private var pollJob: Job? = null

  fun start() {
    if (_state.value.phase == DeviceAuthUiState.Phase.STARTING ||
      _state.value.phase == DeviceAuthUiState.Phase.WAITING
    ) {
      return
    }
    pollJob?.cancel()
    _state.value = DeviceAuthUiState(phase = DeviceAuthUiState.Phase.STARTING)
    viewModelScope.launch {
      try {
        val codeVerifier = Pkce.generateVerifier()
        val started = api.startDeviceAuthorization(
          deviceName = deviceName.take(80),
          codeChallenge = Pkce.challengeS256(codeVerifier),
        )
        flow = started
        verifier = codeVerifier
        _state.value = DeviceAuthUiState(
          phase = DeviceAuthUiState.Phase.WAITING,
          userCode = started.userCode,
          verificationUrl = started.verificationUriComplete,
        )
        openBrowser(started.verificationUriComplete)
        poll(started)
      } catch (error: Throwable) {
        if (error is CancellationException) throw error
        _state.value = DeviceAuthUiState(
          phase = DeviceAuthUiState.Phase.FAILED,
          error = error.toUiError(),
        )
      }
    }
  }

  fun openBrowserAgain() {
    _state.value.verificationUrl?.let(openBrowser)
  }

  private fun poll(started: DeviceAuthorizationStart) {
    pollJob = viewModelScope.launch {
      var interval = started.intervalSeconds.coerceIn(1, 30)
      val deadline = System.currentTimeMillis() + started.expiresInSeconds * 1000L
      delay(interval * 1000L)
      while (System.currentTimeMillis() < deadline) {
        val result = try {
          api.deviceToken(started.deviceCode, verifier ?: return@launch)
        } catch (error: ApiException) {
          if (error.code in TERMINAL_CODES) {
            _state.value = _state.value.copy(
              phase = DeviceAuthUiState.Phase.FAILED,
              error = error.toUiError(),
            )
            return@launch
          }
          if (error.code == ApiException.RATE_LIMITED) {
            interval = (error.retryAfterSeconds ?: interval).coerceIn(1, 30)
          }
          delay(interval * 1000L)
          continue
        } catch (error: Throwable) {
          if (error is CancellationException) throw error
          _state.value = _state.value.copy(
            phase = DeviceAuthUiState.Phase.FAILED,
            error = error.toUiError(),
          )
          return@launch
        }
        when (result) {
          is DeviceTokenResult.Pending -> {
            interval = result.retryAfterSeconds.coerceIn(1, 30)
            delay(interval * 1000L)
          }
          is DeviceTokenResult.Tokens -> {
            try {
              session.adopt(result.pair)
              _state.value = DeviceAuthUiState(phase = DeviceAuthUiState.Phase.SUCCESS)
            } catch (error: Throwable) {
              if (error is CancellationException) throw error
              _state.value = DeviceAuthUiState(
                phase = DeviceAuthUiState.Phase.FAILED,
                error = error.toUiError(),
              )
            }
            return@launch
          }
        }
      }
      _state.value = _state.value.copy(
        phase = DeviceAuthUiState.Phase.FAILED,
        error = UiError(
          code = "authorization_expired",
          message = "授权已过期，请重新开始。",
        ),
      )
    }
  }

  fun cancel() {
    pollJob?.cancel()
    flow = null
    verifier = null
    _state.value = DeviceAuthUiState()
  }

  override fun onCleared() {
    pollJob?.cancel()
    verifier = null
    super.onCleared()
  }

  private companion object {
    val TERMINAL_CODES = setOf(
      ApiException.AUTHORIZATION_DENIED,
      ApiException.AUTHORIZATION_EXPIRED,
      ApiException.AUTHORIZATION_CONSUMED,
      ApiException.AUTHORIZATION_NOT_FOUND,
      ApiException.INVALID_GRANT,
      ApiException.FEATURE_DISABLED,
      ApiException.FORBIDDEN,
    )
  }
}

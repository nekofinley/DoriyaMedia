package com.doriyamedia.feature.library

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.doriyamedia.core.network.Device
import com.doriyamedia.core.network.UserSummary
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

class HomeViewModel(private val api: LibraryApi) : ViewModel() {
  private val _state = MutableStateFlow(HomeUiState())
  val state: StateFlow<HomeUiState> = _state.asStateFlow()

  init {
    load()
  }

  fun load() {
    if (_state.value.load is LoadState.Loading) return
    _state.value = HomeUiState(LoadState.Loading)
    viewModelScope.launch {
      _state.value = try {
        HomeUiState(LoadState.Ready(api.home()))
      } catch (error: Throwable) {
        if (error is CancellationException) throw error
        HomeUiState(LoadState.Failed(error.toUiError()))
      }
    }
  }

  fun refresh() {
    if (_state.value.load is LoadState.Failed) {
      _state.value = HomeUiState(LoadState.Idle)
    }
    load()
  }
}

class LibrariesViewModel(private val api: LibraryApi) : ViewModel() {
  private val _state = MutableStateFlow(LibrariesUiState())
  val state: StateFlow<LibrariesUiState> = _state.asStateFlow()

  init {
    load()
  }

  fun load() {
    if (_state.value.load is LoadState.Loading) return
    _state.value = LibrariesUiState(LoadState.Loading)
    viewModelScope.launch {
      _state.value = try {
        LibrariesUiState(LoadState.Ready(api.libraries()))
      } catch (error: Throwable) {
        if (error is CancellationException) throw error
        LibrariesUiState(LoadState.Failed(error.toUiError()))
      }
    }
  }

  fun refresh() {
    if (_state.value.load is LoadState.Failed) {
      _state.value = LibrariesUiState(LoadState.Idle)
    }
    load()
  }
}

class BrowseViewModel(
  private val api: LibraryApi,
  private val libraryId: Long,
) : ViewModel() {
  private val _state = MutableStateFlow(BrowseUiState())
  val state: StateFlow<BrowseUiState> = _state.asStateFlow()

  init {
    load()
  }

  fun setType(type: String?) {
    if (_state.value.type == type) return
    _state.value = _state.value.copy(type = type, load = LoadState.Idle)
    load()
  }

  fun setQuery(query: String) {
    if (_state.value.query == query) return
    _state.value = _state.value.copy(query = query)
  }

  fun load() {
    if (_state.value.load is LoadState.Loading) return
    val snapshot = _state.value
    _state.value = snapshot.copy(load = LoadState.Loading)
    viewModelScope.launch {
      _state.value = try {
        snapshot.copy(
          load = LoadState.Ready(
            api.items(
              libraryId = libraryId,
              type = snapshot.type,
              search = snapshot.query.trim().ifEmpty { null },
              offset = 0,
              limit = 60,
            ),
          ),
        )
      } catch (error: Throwable) {
        if (error is CancellationException) throw error
        snapshot.copy(load = LoadState.Failed(error.toUiError()))
      }
    }
  }

  fun refresh() {
    if (_state.value.load is LoadState.Failed) {
      _state.value = _state.value.copy(load = LoadState.Idle)
    }
    load()
  }
}

class DetailViewModel(
  private val api: LibraryApi,
  private val itemId: Long,
) : ViewModel() {
  private val _state = MutableStateFlow(DetailUiState(itemId = itemId))
  val state: StateFlow<DetailUiState> = _state.asStateFlow()

  init {
    load()
  }

  fun load() {
    if (_state.value.load is LoadState.Loading) return
    _state.value = _state.value.copy(load = LoadState.Loading)
    viewModelScope.launch {
      try {
        val detail = api.item(itemId)
        val fileId = detail.files.firstOrNull()?.id ?: detail.episodes.firstOrNull()?.fileId
        val progress = fileId?.let { runCatching { api.progress(it) }.getOrNull() }
        _state.value = DetailUiState(
          itemId = itemId,
          load = LoadState.Ready(detail),
          progress = progress,
        )
      } catch (error: Throwable) {
        if (error is CancellationException) throw error
        _state.value = _state.value.copy(load = LoadState.Failed(error.toUiError()))
      }
    }
  }

  fun refresh() {
    if (_state.value.load is LoadState.Failed) {
      _state.value = _state.value.copy(load = LoadState.Idle)
    }
    load()
  }
}

class DevicesViewModel(private val api: LibraryApi) : ViewModel() {
  private val _state = MutableStateFlow(DevicesUiState())
  val state: StateFlow<DevicesUiState> = _state.asStateFlow()

  init {
    load()
  }

  fun load() {
    if (_state.value.load is LoadState.Loading) return
    _state.value = DevicesUiState(LoadState.Loading)
    viewModelScope.launch {
      _state.value = try {
        DevicesUiState(LoadState.Ready(api.devices()))
      } catch (error: Throwable) {
        if (error is CancellationException) throw error
        DevicesUiState(LoadState.Failed(error.toUiError()))
      }
    }
  }

  fun revoke(deviceId: String) {
    viewModelScope.launch {
      try {
        api.revokeDevice(deviceId)
        load()
      } catch (error: Throwable) {
        if (error is CancellationException) throw error
        _state.value = _state.value.copy(load = LoadState.Failed(error.toUiError()))
      }
    }
  }
}

class SettingsViewModel(
  private val api: LibraryApi,
  private val onLogout: suspend () -> Unit,
) : ViewModel() {
  private val _user = MutableStateFlow<LoadState<UserSummary>>(LoadState.Loading)
  val user: StateFlow<LoadState<UserSummary>> = _user.asStateFlow()
  private val _loggingOut = MutableStateFlow(false)
  val loggingOut: StateFlow<Boolean> = _loggingOut.asStateFlow()

  init {
    viewModelScope.launch {
      _user.value = try {
        LoadState.Ready(api.me())
      } catch (error: Throwable) {
        if (error is CancellationException) throw error
        LoadState.Failed(error.toUiError())
      }
    }
  }

  fun logout() {
    if (_loggingOut.value) return
    _loggingOut.value = true
    viewModelScope.launch {
      try {
        onLogout()
      } finally {
        _loggingOut.value = false
      }
    }
  }
}

data class AccountUiState(val devices: LoadState<List<Device>> = LoadState.Idle)

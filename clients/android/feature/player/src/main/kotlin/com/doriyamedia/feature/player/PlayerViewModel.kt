package com.doriyamedia.feature.player

import android.app.Application
import android.app.PendingIntent
import android.net.ConnectivityManager
import android.net.Network
import android.os.Process
import androidx.annotation.OptIn
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.trackselection.DefaultTrackSelector
import androidx.media3.session.MediaSession
import com.doriyamedia.core.network.PlaybackClientCapabilities
import com.doriyamedia.core.network.PlaybackTransportKind
import com.doriyamedia.core.player.AcquiredPlayback
import com.doriyamedia.core.player.PlaybackErrorInspector
import com.doriyamedia.core.player.PlaybackErrorMapper
import com.doriyamedia.core.player.PlaybackException as TicketPlaybackException
import com.doriyamedia.core.player.PlaybackDataSourceFactory
import com.doriyamedia.core.player.PlaybackMediaSourceFactory
import com.doriyamedia.core.player.PlaybackTicketApi
import com.doriyamedia.core.player.PlaybackTicketFlow
import com.doriyamedia.core.player.PlaybackTrackSelector
import com.doriyamedia.core.player.PlaybackTransportPolicy
import com.doriyamedia.core.player.ProgressReporter
import com.doriyamedia.core.player.ProgressSample
import com.doriyamedia.core.player.ProgressWriteQueue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

interface PlayerProgressStore {
  suspend fun read(fileId: Long): Double?
  suspend fun write(fileId: Long, position: Double, duration: Double)
}

@OptIn(UnstableApi::class)
class PlayerViewModel(
  application: Application,
  private val ticketApi: PlaybackTicketApi,
  private val fileId: Long,
  val title: String,
  private val deviceId: String,
  private val progressStore: PlayerProgressStore,
  private val initialPositionMs: Long = 0,
  renderersFactory: DefaultRenderersFactory? = null,
  dataSourceFactory: PlaybackDataSourceFactory = PlaybackDataSourceFactory(application),
  private val admittedTransports: List<PlaybackTransportKind> =
    PlaybackTransportKind.ORDERED_WITH_DASH_MERGE,
  private val playbackSessionHost: PlaybackSessionHost? = null,
  private val engineDecision: PlaybackEngineDecision =
    PlaybackEngineDecision(
      engine = PlaybackEngine.MEDIA3,
      requestedLibMpv = false,
      fallbackReason = null,
    ),
) : AndroidViewModel(application) {
  private val _state =
    MutableStateFlow(
      PlayerUiState(
        engine = engineDecision.engine,
        engineFallbackReason = engineDecision.fallbackReason,
      ),
    )
  val state: StateFlow<PlayerUiState> = _state.asStateFlow()

  private val ticketFlow =
    PlaybackTicketFlow(
      ticketApi,
      capabilities =
        PlaybackClientCapabilities(
          supportsDashMerge =
            PlaybackTransportKind.DIRECT_DASH in admittedTransports,
        ),
    )
  private val connectivityManager: ConnectivityManager? =
    application.getSystemService(ConnectivityManager::class.java)
  private val networkGate =
    NetworkChangeGate(connectivityManager?.activeNetwork != null)
  private val networkCallback =
    object : ConnectivityManager.NetworkCallback() {
      override fun onAvailable(network: Network) {
        if (!networkGate.consumeAvailable()) return
        viewModelScope.launch { recoverAfterNetworkChange() }
      }
    }
  private val trackSelector = DefaultTrackSelector(application)
  private val trackTools: PlaybackTrackSelector
  private val listener: Player.Listener
  private val mediaSourceFactory = PlaybackMediaSourceFactory(
    dataSourceFactory,
  )
  private val progress = ProgressReporter(fileId)
  private val progressWriteScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
  private val progressWrites =
    ProgressWriteQueue(progressWriteScope) { sample ->
      progressStore.write(
        sample.fileId,
        sample.positionSeconds,
        sample.durationSeconds,
      )
    }
  private var current: AcquiredPlayback? = null
  private var loadJob: Job? = null
  private var recoveryJob: Job? = null
  private var tickerJob: Job? = null
  private var closed = false
  private var stopPrepared = false
  private var recovering = false
  private var newTicketAttempts = 0
  private val failedSubtitleIds = mutableSetOf<String>()
  private val transportFailures = mutableMapOf<PlaybackTransportKind, Int>()
  private val retriedSameTransport = mutableSetOf<PlaybackTransportKind>()
  private var lastKnownPositionMs = initialPositionMs.coerceAtLeast(0)
  private var lastKnownDurationMs = 0L
  private var externalStopHandler: (() -> Unit)? = null

  val player: ExoPlayer
  private var mediaSession: MediaSession? = null

  init {
    player = ExoPlayer.Builder(application)
      .setTrackSelector(trackSelector)
      .setAudioAttributes(
        AudioAttributes.Builder()
          .setUsage(C.USAGE_MEDIA)
          .setContentType(C.AUDIO_CONTENT_TYPE_MOVIE)
          .build(),
        true,
      )
      .setHandleAudioBecomingNoisy(true)
      .apply { renderersFactory?.let { this.setRenderersFactory(it) } }
      .build()
      .also { exo ->
        listener = createListener()
        exo.addListener(listener)
        exo.playWhenReady = false
        mediaSession = attachMediaSession(exo)
      }
    trackTools = PlaybackTrackSelector(player, trackSelector)
    runCatching {
      connectivityManager?.registerDefaultNetworkCallback(networkCallback)
    }
    startTicker()
    load()
  }

  fun load() {
    if (closed) return
    loadJob?.cancel()
    loadJob = viewModelScope.launch {
      _state.update {
        it.copy(
          phase = PlayerPhase.PREPARING,
          errorCode = null,
          errorMessage = null,
          reauthRequired = false,
          canRetry = false,
        )
      }
      val resumeMs = resolveResumePosition()
      if (closed) {
        return@launch
      }
      try {
        val transports = allowedTransports()
        if (transports.isEmpty()) {
          failPlaybackMessage(
            code = "playback_disabled",
            message = "服务器已关闭可用的播放方式。",
            retryable = false,
          )
          return@launch
        }
        val acquired = ticketFlow.acquire(
          fileId = fileId,
          deviceId = deviceId,
          preferredTransports = transports,
        )
        if (closed) return@launch
        current = acquired
        prepare(acquired, resumeMs, playWhenReady = true)
      } catch (error: CancellationException) {
        throw error
      } catch (error: TicketPlaybackException) {
        if (closed) {
          return@launch
        }
        failTicket(error)
      } catch (error: Throwable) {
        if (closed) {
          return@launch
        }
        failPlayback("playback_failed", error)
      }
    }
  }

  private fun cancelLoading() {
    loadJob?.cancel()
    loadJob = null
  }

  fun togglePlayPause() {
    if (player.playbackState == Player.STATE_ENDED) {
      player.seekTo(0)
      player.play()
      return
    }
    if (player.playWhenReady) {
      player.pause()
      flushProgress(force = true)
    } else {
      player.play()
    }
  }

  fun seekTo(positionMs: Long) {
    val duration = effectiveDurationMs()
    val upper = if (duration > 0) duration else Long.MAX_VALUE
    player.seekTo(positionMs.coerceIn(0, upper))
    lastKnownPositionMs = player.currentPosition.coerceAtLeast(0)
    flushProgress(force = true)
    publishPosition()
  }

  fun pauseForBackground() {
    if (player.playWhenReady) {
      player.pause()
      flushProgress(force = true)
    }
  }

  fun retry() {
    if (closed) return
    current = null
    transportFailures.clear()
    retriedSameTransport.clear()
    newTicketAttempts = 0
    failedSubtitleIds.clear()
    _state.update {
      it.copy(
        errorCode = null,
        errorMessage = null,
        reauthRequired = false,
        canRetry = false,
        subtitleNotice = null,
      )
    }
    load()
  }

  fun selectAudioTrack(id: String) {
    if (trackTools.selectAudio(id)) refreshTracks()
  }

  fun selectSubtitle(id: String?) {
    if (id == null) {
      trackTools.disableText()
      _state.update { it.copy(selectedSubtitle = null) }
    } else if (trackTools.selectText(id)) {
      _state.update { it.copy(selectedSubtitle = id) }
    }
  }

  fun dismissSubtitleNotice() {
    _state.update { it.copy(subtitleNotice = null) }
  }

  /** Binds the owner release path used by a system/notification Stop command. */
  fun setExternalStopHandler(handler: (() -> Unit)?) {
    externalStopHandler = handler
  }

  /**
   * Persists the final position and pauses immediately. close() may follow
   * synchronously while the submitted progress write drains on the IO scope.
   */
  fun prepareForStop() {
    if (closed || stopPrepared) return
    stopPrepared = true
    cancelLoading()
    flushProgress(force = true)
    tickerJob?.cancel()
    recoveryJob?.cancel()
    runCatching {
      connectivityManager?.unregisterNetworkCallback(networkCallback)
    }
    runCatching {
      if (player.playWhenReady) player.pause()
    }
  }

  fun close() {
    if (closed) return
    closed = true
    cancelLoading()
    tickerJob?.cancel()
    recoveryJob?.cancel()
    if (!stopPrepared) {
      // A ViewModel destroyed while the user is still on the player screen
      // (for example Activity finish) must not drop the final position.
      stopPrepared = true
      runCatching { flushProgress(force = true) }
    }
    progressWrites.close()
    runCatching {
      connectivityManager?.unregisterNetworkCallback(networkCallback)
    }
    player.removeListener(listener)
    mediaSession?.let { session ->
      runCatching { playbackSessionHost?.detach(session) }
      session.release()
    }
    mediaSession = null
    player.stop()
    player.release()
  }

  override fun onCleared() {
    close()
    super.onCleared()
  }

  private suspend fun resolveResumePosition(): Long {
    if (initialPositionMs > 0) return initialPositionMs
    return runCatching {
      val seconds = progressStore.read(fileId) ?: return 0L
      if (!seconds.isFinite() || seconds <= 0.0) 0L else (seconds * 1000).toLong()
    }.getOrDefault(0L)
  }

  private fun prepare(acquired: AcquiredPlayback, positionMs: Long, playWhenReady: Boolean) {
    val playableTransport =
      acquired.transport.copy(
        subtitles =
          acquired.transport.subtitles.filterNot { subtitle ->
            subtitle.id in failedSubtitleIds
          },
      )
    if (playableTransport.kind !in allowedTransports()) {
      failPlaybackMessage(
        code = "playback_disabled",
        message = "服务器返回了未启用的播放方式。",
        retryable = false,
      )
      return
    }
    val source = try {
      mediaSourceFactory.create(playableTransport)
    } catch (error: Throwable) {
      failPlayback("source_setup_failed", error)
      return
    }
    player.stop()
    player.clearMediaItems()
    player.setMediaSource(source)
    player.prepare()
    val bounded = positionMs.coerceAtLeast(0)
    if (bounded > 0) player.seekTo(bounded)
    player.playWhenReady = playWhenReady
    _state.update {
      it.copy(
        phase = PlayerPhase.PREPARING,
        transport = playableTransport.kind,
        durationMs = (acquired.durationSeconds * 1000).toLong().coerceAtLeast(0),
        errorCode = null,
        errorMessage = null,
        canRetry = false,
        reauthRequired = false,
        subtitleTracks = playableTransport.subtitles.map { subtitle -> subtitle.toOption() },
      )
    }
    refreshTracks()
  }

  private fun handlePlaybackError(error: PlaybackException) {
    if (closed) return
    val currentValue = current
    val httpStatus = PlaybackErrorInspector.httpStatusCode(error)
    if (currentValue == null) {
      failPlayback(PlaybackErrorMapper.publicCode(error.errorCode), error)
      return
    }
    if (!recovering && recoverSubtitleOrDisable(error, currentValue)) return
    if (httpStatus == 416) {
      failPlaybackMessage(
        code = "source_setup_failed",
        message = "媒体数据范围无效，无法继续播放。",
        retryable = true,
      )
      return
    }
    if (
      !recovering &&
        httpStatus == null &&
        isDecodeFailure(error)
    ) {
      if (
        currentValue.transport.kind !in DIRECT_TRANSPORTS ||
          expectedFallback(currentValue, allowServerProxy = false) == null
      ) {
        failPlaybackMessage(
          code = "unsupported_media",
          message = decodeFailureMessage(currentValue.transport.kind),
          retryable = true,
        )
        return
      }
    }
    if (
      !recovering &&
        currentValue.transport.kind !in DIRECT_TRANSPORTS &&
        expectedFallback(currentValue, allowServerProxy = false) == null
    ) {
      failPlaybackMessage(
        code = "fallback_unavailable",
        message = "当前播放方式失败，服务器未提供可用的 server-HLS 转码回退。",
        retryable = true,
      )
      return
    }
    if (recovering || !isRecoverable(error, httpStatus, currentValue)) {
      failPlayback(PlaybackErrorMapper.publicCode(error.errorCode), error)
      return
    }
    val position = lastKnownPositionMs.coerceAtLeast(player.currentPosition)
    val wasPlaying = player.playWhenReady || player.isPlaying
    recovering = true
    _state.update {
      it.copy(
        phase = PlayerPhase.PREPARING,
        errorCode = null,
        errorMessage = "正在恢复播放…",
        subtitleNotice = null,
        canRetry = false,
      )
    }
    recoveryJob = viewModelScope.launch {
      try {
        val recovered = recover(currentValue, httpStatus)
        if (recovered != null) {
          current = recovered
          prepare(recovered, position, playWhenReady = wasPlaying)
        } else {
          failPlayback("playback_recovery_exhausted", error)
        }
      } catch (failure: CancellationException) {
        throw failure
      } catch (failure: TicketPlaybackException) {
        failTicket(failure)
      } catch (failure: Throwable) {
        failPlayback("playback_recovery_failed", failure)
      } finally {
        recovering = false
      }
    }
  }

  private fun recoverSubtitleOrDisable(
    error: PlaybackException,
    current: AcquiredPlayback,
  ): Boolean {
    val disabledIds =
      subtitleFailureIds(
        failedUrl = PlaybackErrorInspector.failingUrl(error),
        parserFailure = PlaybackErrorInspector.isSubtitleParserFailure(error),
        subtitles = current.transport.subtitles,
        alreadyFailed = failedSubtitleIds,
      )
    if (disabledIds.isEmpty()) return false
    failedSubtitleIds += disabledIds
    val notice = subtitleFailureNotice(disabledIds)
    val position = lastKnownPositionMs.coerceAtLeast(player.currentPosition).coerceAtLeast(0)
    val wasPlaying = player.playWhenReady || player.isPlaying
    recovering = true
    _state.update { state ->
      state.copy(
        phase = PlayerPhase.PREPARING,
        errorCode = null,
        errorMessage = null,
        subtitleNotice = notice?.let(::sanitizedTextNotice) ?: state.subtitleNotice,
        canRetry = false,
        subtitleTracks =
          state.subtitleTracks.filterNot { option ->
            disabledIds.any { id -> subtitleIdMatches(option.id, id) }
          },
        selectedSubtitle =
          state.selectedSubtitle?.takeUnless { selected ->
            disabledIds.any { id -> subtitleIdMatches(selected, id) }
          },
      )
    }
    recoveryJob = viewModelScope.launch {
      try {
        prepare(current, position, playWhenReady = wasPlaying)
      } finally {
        recovering = false
      }
    }
    return true
  }

  private fun isRecoverable(
    error: PlaybackException,
    httpStatus: Int?,
    current: AcquiredPlayback,
  ): Boolean {
    if (httpStatus == 403 || httpStatus == 410) return true
    if (current.transport.kind in DIRECT_TRANSPORTS) {
      // A direct stream can fail during HTTP open, demuxing or decoding.
      // Only server-HLS can change the codec; never offer server-proxy for a
      // decode/unsupported-format failure.
      return expectedFallback(
        current,
        allowServerProxy =
          httpStatus == null && !isDecodeFailure(error),
      ) != null
    }
    return false
  }

  private suspend fun recover(
    current: AcquiredPlayback,
    httpStatus: Int?,
  ): AcquiredPlayback? {
    val expected =
      expectedFallback(
        current,
        allowServerProxy =
          current.transport.kind !in DIRECT_TRANSPORTS ||
            httpStatus != null,
      )
    transportFailures[current.transport.kind] =
      transportFailures.getOrDefault(current.transport.kind, 0) + 1
    return try {
      val refreshed = ticketFlow.refresh(current.ticketId)
      ensureAdvanced(current, refreshed, httpStatus)
      refreshed
    } catch (error: TicketPlaybackException) {
      if (error.requestNewTicket && newTicketAttempts < 1) {
        newTicketAttempts++
        val preferred = buildList {
          addAll(
            current.remainingTransports.filter {
              it != current.transport.kind && it in allowedTransports()
            },
          )
          if (current.transport.kind in allowedTransports()) {
            add(current.transport.kind)
          }
        }.distinct()
        val renewed = ticketFlow.acquire(
          fileId = fileId,
          deviceId = deviceId,
          preferredTransports = preferred.ifEmpty { allowedTransports() },
        )
        transportFailures.clear()
        renewed
      } else {
        throw error
      }
    }
  }

  private suspend fun recoverAfterNetworkChange() {
    if (closed || recovering) return
    val previous = current ?: return
    if (
      player.playerError == null &&
        _state.value.phase != PlayerPhase.ERROR
    ) {
      return
    }
    val position =
      lastKnownPositionMs.coerceAtLeast(player.currentPosition).coerceAtLeast(0)
    val wasPlaying = player.playWhenReady || _state.value.playing
    recovering = true
    _state.update {
      it.copy(
        phase = PlayerPhase.PREPARING,
        errorCode = null,
        errorMessage = "网络已恢复，正在续播…",
        subtitleNotice = null,
        canRetry = false,
      )
    }
    try {
      val recovered =
        try {
          val refreshed = ticketFlow.refresh(previous.ticketId)
          ensureNetworkAdvanced(previous, refreshed)
          refreshed
        } catch (failure: TicketPlaybackException) {
          if (failure.reauthRequired) throw failure
          ticketFlow.acquire(
            fileId = fileId,
            deviceId = deviceId,
            preferredTransports = networkRecoveryPreference(previous),
          )
        }
      if (closed) {
        return
      }
      current = recovered
      transportFailures.clear()
      retriedSameTransport.clear()
      newTicketAttempts = 0
      prepare(recovered, position, playWhenReady = wasPlaying)
    } catch (failure: CancellationException) {
      throw failure
    } catch (failure: TicketPlaybackException) {
      if (closed) {
        return
      }
      failTicket(failure)
    } catch (failure: Throwable) {
      if (closed) {
        return
      }
      failPlayback("network_recovery_failed", failure)
    } finally {
      recovering = false
    }
  }

  private fun networkRecoveryPreference(
    previous: AcquiredPlayback,
  ): List<PlaybackTransportKind> {
    val remaining =
      previous.remainingTransports.filter { it in allowedTransports() }
    return remaining.ifEmpty { allowedTransports() }
  }

  private fun ensureNetworkAdvanced(
    previous: AcquiredPlayback,
    next: AcquiredPlayback,
  ) {
    if (next.ticketId != previous.ticketId) {
      throw TicketPlaybackException(
        code = "protocol_error",
        message = "播放票据身份发生变化，请重新播放。",
      )
    }
    if (next.transport.kind !in allowedTransports()) {
      throw TicketPlaybackException(
        code = "protocol_error",
        message = "网络恢复后的播放方式不可用。",
      )
    }
    if (next.transport.kind == previous.transport.kind) {
      return
    }
    val expected = expectedFallback(previous)
    if (
      expected == null ||
        next.transport.kind != expected ||
        !PlaybackTransportPolicy.isAllowedFallback(
          previous.transport.kind,
          next.transport.kind,
        )
    ) {
      throw TicketPlaybackException(
        code = "protocol_error",
        message = "网络恢复后的播放方式没有前进到允许的候选。",
      )
    }
    if (next.transport.kind !in previous.remainingTransports ||
      next.transport.kind !in allowedTransports()
    ) {
      throw TicketPlaybackException(
        code = "protocol_error",
        message = "网络恢复后的播放方式不可用。",
      )
    }
  }

  private fun ensureAdvanced(
    previous: AcquiredPlayback,
    next: AcquiredPlayback,
    httpStatus: Int?,
  ) {
    if (next.ticketId != previous.ticketId) {
      throw TicketPlaybackException(
        code = "protocol_error",
        message = "播放票据身份发生变化，请重新播放。",
      )
    }
    if (next.transport.kind == previous.transport.kind) {
      if (previous.transport.kind in DIRECT_TRANSPORTS) {
        if (httpStatus != 403 && httpStatus != 410) {
          throw TicketPlaybackException(
            code = "fallback_unavailable",
            message = directFallbackUnavailableMessage(previous.transport.kind),
          )
        }
      } else if (httpStatus != 403 && httpStatus != 410) {
        throw TicketPlaybackException(
          code = "protocol_error",
          message = "播放方式不能原地刷新。",
        )
      }
      if (!retriedSameTransport.add(next.transport.kind)) {
        throw TicketPlaybackException(
          code = "protocol_error",
          message = "播放方式无法恢复。",
        )
      }
      return
    }
    val expected =
      expectedFallback(
        previous,
        allowServerProxy =
          previous.transport.kind !in DIRECT_TRANSPORTS ||
            httpStatus != null,
      )
    if (
      expected == null ||
        next.transport.kind != expected ||
        !PlaybackTransportPolicy.isAllowedFallback(
          previous.transport.kind,
          next.transport.kind,
        )
    ) {
      throw TicketPlaybackException(
        code = "protocol_error",
        message = "回退播放方式没有前进到服务器声明的候选。",
      )
    }
    if (next.transport.kind !in previous.remainingTransports ||
      next.transport.kind !in allowedTransports()
    ) {
      throw TicketPlaybackException(
        code = "protocol_error",
        message = "回退播放方式没有前进。",
      )
    }
  }

  private fun failTicket(error: TicketPlaybackException) {
    _state.update {
      it.copy(
        phase = PlayerPhase.ERROR,
        errorCode = error.code,
        errorMessage = error.message,
        reauthRequired = error.reauthRequired,
        canRetry = !error.reauthRequired,
      )
    }
  }

  private fun allowedTransports(): List<PlaybackTransportKind> =
    admittedTransports
      .filter { it in PlaybackTransportKind.ORDERED_WITH_DASH_MERGE }
      .distinct()

  private fun expectedFallback(
    current: AcquiredPlayback,
    allowServerProxy: Boolean = true,
  ): PlaybackTransportKind? =
    PlaybackTransportPolicy.expectedFallback(
      issued = current.transport.kind,
      remaining =
        current.remainingTransports.filter {
          allowServerProxy || it != PlaybackTransportKind.SERVER_PROXY
        },
      allowed = allowedTransports(),
      serverHlsEnabled = PlaybackTransportKind.SERVER_HLS in allowedTransports(),
    )

  private fun attachMediaSession(player: ExoPlayer): MediaSession? {
    val host = playbackSessionHost ?: return null
    return runCatching {
      val launchIntent =
        getApplication<Application>()
          .packageManager
          .getLaunchIntentForPackage(getApplication<Application>().packageName)
      val builder =
        MediaSession.Builder(getApplication<Application>(), player).apply {
          setCallback(
            PlaybackSessionCallback(
              ownUid = Process.myUid(),
              ownPackageName = getApplication<Application>().packageName,
              onStop = { externalStopHandler?.invoke() },
            ),
          )
          if (launchIntent != null) {
            setSessionActivity(
              PendingIntent.getActivity(
                getApplication<Application>(),
                0,
                launchIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
              ),
            )
          }
        }
      builder.build().also(host::attach)
    }.getOrNull()
  }

  private fun failPlayback(code: String, error: Throwable) {
    val message = when (code) {
      "network" -> "网络不可用，请检查连接后重试。"
      "http_status" -> "媒体请求被拒绝，播放授权可能已过期。"
      "not_found" -> "媒体文件不存在或授权已过期。"
      "unsupported_media" -> "当前设备无法播放该媒体格式。"
      "source_setup_failed" -> "播放地址无效或服务器返回了不完整的数据。"
      "fallback_unavailable" -> "当前播放方式失败，服务器未提供可用的 server-HLS 转码回退。"
      else -> "播放失败，请稍后重试。"
    }
    failPlaybackMessage(code, message, retryable = true)
  }

  private fun isDecodeFailure(error: PlaybackException): Boolean =
    playbackErrorNeedsDecodeFallback(error.errorCode)

  private fun decodeFailureMessage(kind: PlaybackTransportKind): String =
    decodeFailureNotice(kind, fallbackAvailable = false)
      ?: "当前设备无法播放该媒体格式。"

  private fun directFallbackUnavailableMessage(kind: PlaybackTransportKind): String =
    if (kind == PlaybackTransportKind.DIRECT_DASH) {
      "direct-dash 播放失败，服务器未启用 server-HLS，无法自动回退。"
    } else {
      "direct-http 播放失败，服务器未启用 server-HLS，无法自动回退。"
    }

  /**
   * Stops the player and persists the final progress before tearing down the
   * session. The write queue is drained asynchronously so a slow progress
   * request cannot be cancelled by close().
   */
  private fun failPlaybackMessage(code: String, message: String, retryable: Boolean) {
    _state.update {
      it.copy(
        phase = PlayerPhase.ERROR,
        playing = false,
        errorCode = code,
        errorMessage = message,
        subtitleNotice = null,
        canRetry = retryable,
      )
    }
  }

  private fun startTicker() {
    tickerJob = viewModelScope.launch {
      while (isActive) {
        delay(500)
        if (player.playbackState == Player.STATE_READY ||
          player.playbackState == Player.STATE_BUFFERING
        ) {
          lastKnownPositionMs = player.currentPosition.coerceAtLeast(0)
          lastKnownDurationMs = effectiveDurationMs()
          publishPosition()
          captureAndPersist(force = false)
        }
      }
    }
  }

  private fun publishPosition() {
    _state.update {
      it.copy(
        positionMs = lastKnownPositionMs,
        durationMs = lastKnownDurationMs.coerceAtLeast(0),
        playing = player.isPlaying,
      )
    }
  }

  private fun captureAndPersist(force: Boolean) {
    val duration = effectiveDurationMs()
    if (duration <= 0 || lastKnownPositionMs < 0) return
    val sample = if (force) {
      progress.flush(lastKnownPositionMs, duration)
    } else {
      progress.observe(lastKnownPositionMs, duration)
    } ?: return
    persist(sample)
  }

  private fun flushProgress(force: Boolean) {
    lastKnownPositionMs = player.currentPosition.coerceAtLeast(0)
    lastKnownDurationMs = effectiveDurationMs()
    captureAndPersist(force)
  }

  private fun persist(sample: ProgressSample) {
    if (sample.positionMs <= 0) return
    progressWrites.submit(sample)
  }

  private fun effectiveDurationMs(): Long {
    val playerDuration = player.duration
    if (playerDuration > 0 && playerDuration != C.TIME_UNSET) return playerDuration
    val fromTicket = (_state.value.durationMs).coerceAtLeast(0)
    return fromTicket
  }

  private fun refreshTracks() {
    val audio = trackTools.audioOptions().map { option ->
      TrackOption(
        id = option.id,
        label = option.label,
        language = option.language,
        selected = option.selected,
      )
    }
    val text = trackTools.textOptions()
    _state.update { current ->
      current.copy(
        audioTracks = audio,
        selectedAudioTrack = audio.firstOrNull { track -> track.selected }?.id,
        subtitleTracks = reconcileSubtitleTracks(current.subtitleTracks, text),
        selectedSubtitle = resolveSelectedSubtitle(text, current.selectedSubtitle),
      )
    }
  }

  private fun createListener(): Player.Listener =
    object : Player.Listener {
    override fun onPlaybackStateChanged(playbackState: Int) {
      val phase = when (playbackState) {
        Player.STATE_IDLE -> PlayerPhase.IDLE
        Player.STATE_BUFFERING -> PlayerPhase.BUFFERING
        Player.STATE_READY -> if (player.isPlaying) PlayerPhase.READY else PlayerPhase.PAUSED
        Player.STATE_ENDED -> PlayerPhase.READY
        else -> PlayerPhase.IDLE
      }
      if (playbackState == Player.STATE_READY) {
        lastKnownDurationMs = effectiveDurationMs()
        if (lastKnownPositionMs == 0L) lastKnownPositionMs = player.currentPosition
        refreshTracks()
      }
      if (playbackState == Player.STATE_ENDED) {
        lastKnownPositionMs = effectiveDurationMs()
        flushProgress(force = true)
      }
      _state.update {
        it.copy(
          phase = phase,
          playing = player.isPlaying,
          positionMs = lastKnownPositionMs,
          durationMs = effectiveDurationMs(),
        )
      }
    }

    override fun onIsPlayingChanged(isPlaying: Boolean) {
      _state.update {
        it.copy(
          playing = isPlaying,
          phase = when {
            isPlaying -> PlayerPhase.READY
            player.playbackState == Player.STATE_BUFFERING -> PlayerPhase.BUFFERING
            player.playbackState == Player.STATE_READY -> PlayerPhase.PAUSED
            else -> it.phase
          },
        )
      }
    }

    override fun onTracksChanged(tracks: androidx.media3.common.Tracks) {
      refreshTracks()
    }

    override fun onPlayerError(error: PlaybackException) {
      handlePlaybackError(error)
    }
    }

  private companion object {
    val DIRECT_TRANSPORTS =
      setOf(
        PlaybackTransportKind.DIRECT_HTTP,
        PlaybackTransportKind.DIRECT_DASH,
      )
  }
}

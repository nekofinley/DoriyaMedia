package com.doriyamedia.feature.player

import androidx.media3.common.Player
import androidx.media3.session.MediaSession
import com.doriyamedia.core.network.PlaybackSubtitle
import com.doriyamedia.core.network.PlaybackTransportKind
import com.doriyamedia.core.player.TextTrackOption
import java.util.concurrent.atomic.AtomicReference

enum class PlayerPhase { IDLE, PREPARING, READY, BUFFERING, PAUSED, ERROR }

data class TrackOption(
  val id: String,
  val label: String,
  val language: String?,
  val selected: Boolean,
)

data class SubtitleOption(
  val id: String,
  val label: String,
  val language: String,
  val selectable: Boolean,
)

data class PlayerUiState(
  val phase: PlayerPhase = PlayerPhase.IDLE,
  val engine: PlaybackEngine = PlaybackEngine.MEDIA3,
  val engineFallbackReason: String? = null,
  val subtitleNotice: String? = null,
  val playing: Boolean = false,
  val positionMs: Long = 0,
  val durationMs: Long = 0,
  val transport: PlaybackTransportKind? = null,
  val errorCode: String? = null,
  val errorMessage: String? = null,
  val reauthRequired: Boolean = false,
  val canRetry: Boolean = false,
  val audioTracks: List<TrackOption> = emptyList(),
  val selectedAudioTrack: String? = null,
  val subtitleTracks: List<SubtitleOption> = emptyList(),
  val selectedSubtitle: String? = null,
)

/** Media identity used to keep one active player across UI detach/re-attach. */
data class PlaybackIdentity(
  val fileId: Long,
  val deviceId: String,
  val admittedTransports: List<PlaybackTransportKind>,
)

/**
 * Time-removal only owns cleanup when no playback is active. A playing
 * session is paused (so Android does not keep a phantom player), while a
 * paused/idle one is released with its final progress.
 */
fun playbackPresenceAction(player: Player?): TaskRemovalAction =
  when {
    player == null -> TaskRemovalAction.Release
    player.isPlaying || player.playWhenReady -> TaskRemovalAction.Pause
    else -> TaskRemovalAction.Release
  }

internal fun playbackPresenceAction(
  playing: Boolean,
  playWhenReady: Boolean,
): TaskRemovalAction =
  if (playing || playWhenReady) TaskRemovalAction.Pause else TaskRemovalAction.Release

enum class TaskRemovalAction {
  Pause,
  Release,
}

internal enum class PlaybackCommandAction {
  Stop,
  PassThrough,
}

internal fun playbackCommandAction(playerCommand: Int): PlaybackCommandAction =
  if (playerCommand == Player.COMMAND_STOP) {
    PlaybackCommandAction.Stop
  } else {
    PlaybackCommandAction.PassThrough
  }

/** The command list advertised to all accepted controllers. */
fun playbackControllerCommands(session: MediaSession): Player.Commands =
  session.player.availableCommands.buildUpon()
    .add(Player.COMMAND_STOP)
    .build()

/**
 * App-owned active playback. Compose screens only attach/detach their surface;
 * they never release this host. Release happens for an explicit stop, media
 * switch, logout/server change, or a non-playing task removal.
 */
interface PlaybackOwner {
  fun acquire(identity: PlaybackIdentity, create: () -> PlayerViewModel): PlayerViewModel
  fun release(model: PlayerViewModel)
  fun closeAll()
}

/**
 * Small test seam. Production uses [SinglePlaybackOwner]; this lease proves
 * identity reuse/switch semantics without constructing an ExoPlayer.
 */
internal class PlaybackLease<T>(
  private val create: (PlaybackIdentity) -> T,
  private val close: (T) -> Unit,
) {
  private data class Entry<T>(val identity: PlaybackIdentity, val value: T)

  private val active = AtomicReference<Entry<T>?>(null)

  @Synchronized
  fun acquire(identity: PlaybackIdentity): T {
    active.get()?.let { entry ->
      if (entry.identity == identity) return entry.value
      active.set(null)
      close(entry.value)
    }
    val value = create(identity)
    active.set(Entry(identity, value))
    return value
  }

  fun current(): T? = active.get()?.value

  fun isEmpty(): Boolean = active.get() == null

  fun currentIdentity(): PlaybackIdentity? = active.get()?.identity

  @Synchronized
  fun release(value: T) {
    release(value, close)
  }

  @Synchronized
  fun release(value: T, closeReleased: (T) -> Unit) {
    val entry = active.get() ?: return
    if (entry.value !== value) return
    active.set(null)
    closeReleased(value)
  }

  @Synchronized
  fun closeAll() {
    active.getAndSet(null)?.let { close(it.value) }
  }

  @Synchronized
  fun closeAll(closeReleased: (T) -> Unit) {
    active.getAndSet(null)?.let { closeReleased(it.value) }
  }
}

class SinglePlaybackOwner : PlaybackOwner, PlaybackSessionOwner {
  private val lease =
    PlaybackLease<PlayerViewModel>(
      create = { _ -> checkNotNull(createAction).invoke() },
      close = { model ->
        releaseSafely(model)
      },
    )
  private var createAction: (() -> PlayerViewModel)? = null

  @Synchronized
  override fun acquire(
    identity: PlaybackIdentity,
    create: () -> PlayerViewModel,
  ): PlayerViewModel {
    createAction = create
    return lease.acquire(identity)
  }

  @Synchronized
  override fun release(model: PlayerViewModel) {
    lease.release(model)
  }

  @Synchronized
  override fun closeAll() {
    lease.closeAll { model ->
      releaseSafely(model)
    }
  }

  @Synchronized
  override fun currentPlayerIdentity(): Any? = lease.current()?.player

  @Synchronized
  override fun releaseCurrentPlayback(): Boolean {
    val model = lease.current() ?: return false
    lease.release(model) { released ->
      releaseSafely(released)
    }
    return true
  }

  private fun releaseSafely(model: PlayerViewModel) {
    model.prepareForStop()
    model.close()
  }
}

fun PlaybackSubtitle.toOption(): SubtitleOption = SubtitleOption(
  id = id,
  label = label,
  language = language,
  selectable = format.equals("vtt", ignoreCase = true) && !url.isNullOrBlank(),
)

internal const val SUBTITLE_DISABLED_NOTICE =
  "外挂字幕加载失败，已自动关闭，不影响视频播放"

/**
 * Media3 prefixes track IDs with the merged child index (for example
 * `1:subtitle-a`). Ticket IDs stay unprefixed, so both forms must resolve to
 * the same user-facing track.
 */
internal fun subtitleIdMatches(actualId: String, expectedId: String): Boolean =
  actualId == expectedId || actualId.endsWith(":$expectedId")

internal fun reconcileSubtitleTracks(
  ticketTracks: List<SubtitleOption>,
  actualTracks: List<TextTrackOption>,
): List<SubtitleOption> {
  if (actualTracks.isEmpty()) return ticketTracks
  return actualTracks.map { actual ->
    val ticket = ticketTracks.firstOrNull { subtitleIdMatches(actual.id, it.id) }
    SubtitleOption(
      id = actual.id,
      label = actual.label,
      language = actual.language ?: ticket?.language.orEmpty(),
      selectable = true,
    )
  }
}

internal fun resolveSelectedSubtitle(
  actualTracks: List<TextTrackOption>,
  requestedId: String?,
): String? {
  if (requestedId != null) {
    actualTracks.firstOrNull { subtitleIdMatches(it.id, requestedId) }?.let { return it.id }
  }
  return actualTracks.firstOrNull { it.selected }?.id
}

internal fun subtitleFailureIds(
  failedUrl: String?,
  parserFailure: Boolean,
  subtitles: List<PlaybackSubtitle>,
  alreadyFailed: Set<String>,
): Set<String> {
  val remaining = subtitles.filterNot { subtitle -> subtitle.id in alreadyFailed }
  if (remaining.isEmpty()) return emptySet()
  remaining.firstOrNull { subtitle -> subtitle.url != null && subtitle.url == failedUrl }
    ?.let { return setOf(it.id) }
  return if (parserFailure) {
    remaining.map { subtitle -> subtitle.id }.toSet()
  } else {
    emptySet()
  }
}

internal fun subtitleFailureNotice(
  newlyDisabled: Set<String>,
): String? =
  SUBTITLE_DISABLED_NOTICE.takeIf { newlyDisabled.isNotEmpty() }

/** Reject copy that could carry a URL, header or credential into the UI. */
internal fun sanitizedTextNotice(notice: String): String? {
  val value = notice.trim()
  if (value.isEmpty() || value.length > 160) return null
  if (
    "://" in value ||
      value.contains("token", ignoreCase = true) ||
      value.contains("authorization", ignoreCase = true) ||
      value.contains("cookie", ignoreCase = true) ||
      value.contains("header", ignoreCase = true) ||
      '?' in value ||
      '=' in value
  ) {
    return null
  }
  return value
}

/** Media3 errors that prove this device cannot decode the current bytes. */
internal fun playbackErrorNeedsDecodeFallback(errorCode: Int): Boolean =
  when (errorCode) {
    androidx.media3.common.PlaybackException.ERROR_CODE_DECODING_FAILED,
    androidx.media3.common.PlaybackException.ERROR_CODE_DECODING_FORMAT_UNSUPPORTED,
    androidx.media3.common.PlaybackException.ERROR_CODE_DECODING_FORMAT_EXCEEDS_CAPABILITIES,
    androidx.media3.common.PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED,
    androidx.media3.common.PlaybackException.ERROR_CODE_PARSING_MANIFEST_UNSUPPORTED,
    -> true
    else -> false
  }

internal fun decodeFailureNotice(
  kind: PlaybackTransportKind,
  fallbackAvailable: Boolean,
): String? =
  when {
    fallbackAvailable -> null
    kind == PlaybackTransportKind.DIRECT_DASH ->
      "直连双流无法解码或格式不受支持，且当前没有可用的 server-HLS 转码回退。"
    kind == PlaybackTransportKind.DIRECT_HTTP ->
      "直连媒体无法解码或格式不受支持，且当前没有可用的 server-HLS 转码回退。"
    else -> null
  }

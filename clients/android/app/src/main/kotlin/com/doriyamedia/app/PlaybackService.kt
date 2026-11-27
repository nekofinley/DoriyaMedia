package com.doriyamedia.app

import android.content.Context
import android.content.Intent
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import com.doriyamedia.feature.player.PlaybackSessionHost

internal object PlaybackSessionRegistry {
  @Volatile private var active: MediaSession? = null

  fun publish(session: MediaSession) {
    active = session
  }

  fun clear(session: MediaSession) {
    if (active === session) {
      active = null
    }
  }

  fun current(): MediaSession? = active
}

internal class AndroidPlaybackSessionHost(
  context: Context,
) : PlaybackSessionHost {
  private val appContext = context.applicationContext

  override fun attach(session: MediaSession) {
    PlaybackSessionRegistry.publish(session)
    appContext.startService(
      Intent(appContext, PlaybackService::class.java)
        .setAction(PlaybackService.ACTION_ATTACH),
    )
  }

  override fun detach(session: MediaSession) {
    PlaybackService.instance?.detachSession(session)
    PlaybackSessionRegistry.clear(session)
    appContext.stopService(Intent(appContext, PlaybackService::class.java))
  }
}

/**
 * Foreground host for the active MediaSession. The player and session are
 * owned by PlayerViewModel so configuration changes and UI teardown stay in
 * one place; this service supplies the foreground lifetime and the media
 * notification's transport controls.
 */
class PlaybackService : MediaSessionService() {
  override fun onCreate() {
    super.onCreate()
    instance = this
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    if (intent?.action == ACTION_ATTACH) {
      PlaybackSessionRegistry.current()?.let { session ->
        if (!isSessionAdded(session)) addSession(session)
      }
    }
    return super.onStartCommand(intent, flags, startId)
  }

  override fun onGetSession(
    controllerInfo: MediaSession.ControllerInfo,
  ): MediaSession? = PlaybackSessionRegistry.current()

  internal fun detachSession(session: MediaSession) {
    if (isSessionAdded(session)) removeSession(session)
  }

  override fun onTaskRemoved(rootIntent: Intent?) {
    PlaybackSessionRegistry.current()?.player?.pause()
    stopSelf()
    super.onTaskRemoved(rootIntent)
  }

  override fun onDestroy() {
    if (instance === this) instance = null
    super.onDestroy()
  }

  companion object {
    const val ACTION_ATTACH = "com.doriyamedia.app.action.PLAYBACK_ATTACH"

    @Volatile internal var instance: PlaybackService? = null
      private set
  }
}

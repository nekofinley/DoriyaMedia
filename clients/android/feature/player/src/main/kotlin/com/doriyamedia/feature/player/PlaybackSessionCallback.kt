package com.doriyamedia.feature.player

import android.os.Handler
import android.os.Looper
import android.os.Process
import androidx.media3.common.Player
import androidx.media3.session.MediaSession
import androidx.media3.session.SessionResult

/**
 * Keeps third-party controllers out of the session while mapping the system's
 * explicit Stop command to a full playback-owner release.
 */
class PlaybackSessionCallback(
  private val ownUid: Int,
  private val ownPackageName: String,
  private val onStop: () -> Unit,
  private val mainHandler: Handler = Handler(Looper.getMainLooper()),
) : MediaSession.Callback {
  constructor(
    onStop: () -> Unit,
    ownPackageName: String,
    ownUid: Int = Process.myUid(),
  ) : this(ownUid, ownPackageName, onStop)

  override fun onConnect(
    session: MediaSession,
    controller: MediaSession.ControllerInfo,
  ): MediaSession.ConnectionResult {
    val allowed =
      MediaControllerPolicy.allows(
        packageName = controller.packageName,
        uid = controller.uid,
        ownUid = ownUid,
        ownPackageName = ownPackageName,
        isTrusted = controller.isTrusted,
      )
    return if (allowed) {
      val result = super.onConnect(session, controller)
      if (!result.isAccepted) return result
      val builder = MediaSession.ConnectionResult.AcceptedResultBuilder()
        .setAvailablePlayerCommands(playbackControllerCommands(session))
      builder.setAvailableSessionCommands(result.availableSessionCommands)
      builder.setCustomLayout(result.customLayout)
      builder.setMediaButtonPreferences(result.mediaButtonPreferences)
      result.sessionExtras?.let(builder::setSessionExtras)
      result.sessionActivity?.let(builder::setSessionActivity)
      builder.build()
    } else {
      MediaSession.ConnectionResult.reject()
    }
  }

  @Deprecated("Media3 1.11 deprecated this callback in favour of interaction callbacks.")
  @Suppress("DEPRECATION")
  override fun onPlayerCommandRequest(
    session: MediaSession,
    controller: MediaSession.ControllerInfo,
    playerCommand: Int,
  ): Int {
    if (playbackCommandAction(playerCommand) == PlaybackCommandAction.Stop) {
      // Release after the command returns: close() releases this session and
      // must not re-enter Media3 while it is dispatching the stop command.
      mainHandler.post(onStop)
      return SessionResult.RESULT_SUCCESS
    }
    return super.onPlayerCommandRequest(session, controller, playerCommand)
  }
}

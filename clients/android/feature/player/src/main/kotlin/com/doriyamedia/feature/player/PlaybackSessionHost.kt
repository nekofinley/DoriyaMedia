package com.doriyamedia.feature.player

import androidx.media3.session.MediaSession

/**
 * App-level bridge to MediaSessionService. The feature layer owns the player
 * and session lifetime; the app layer only publishes the active session to the
 * foreground service and its notification provider.
 */
interface PlaybackSessionHost {
  fun attach(session: MediaSession)
  fun detach(session: MediaSession)
}

/** Stable identity of the currently attached player for the playback service. */
interface PlaybackSessionOwner {
  fun currentPlayerIdentity(): Any?
  fun releaseCurrentPlayback(): Boolean
}

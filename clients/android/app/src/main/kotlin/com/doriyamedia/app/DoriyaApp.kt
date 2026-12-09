package com.doriyamedia.app

import android.app.Application
import com.doriyamedia.core.network.ApiClient
import com.doriyamedia.core.network.ServerEndpoint
import com.doriyamedia.core.security.FileSessionStorage
import com.doriyamedia.core.security.SessionManager
import com.doriyamedia.feature.player.PlaybackSessionHost
import com.doriyamedia.feature.player.PlaybackOwner
import com.doriyamedia.feature.player.SinglePlaybackOwner

/**
 * Process-wide wiring. The session manager is created once so a configuration
 * change or activity recreation never drops or duplicates a refresh.
 */
class DoriyaApp : Application() {
  lateinit var settings: AppSettings
    private set
  lateinit var session: SessionManager
    private set
  lateinit var playbackSessionHost: PlaybackSessionHost
    private set
  lateinit var playbackOwner: PlaybackOwner
    private set

  private var currentEndpoint: ServerEndpoint? = null
  private var currentClient: ApiClient? = null
  private var bound = false

  override fun onCreate() {
    super.onCreate()
    LocalCrashReporter(this, BuildConfig.CLIENT_VERSION).install()
    playbackOwner = SinglePlaybackOwner()
    playbackSessionHost =
      AndroidPlaybackSessionHost(
        context = this,
        owner = {
          playbackOwner as? com.doriyamedia.feature.player.PlaybackSessionOwner
        },
      )
    settings = AppSettings(this)
    session = SessionManager(
      storage = FileSessionStorage(this),
      endpoint = { currentEndpoint },
      client = { currentClient },
    )
    // Parse the stored URL eagerly so the first frame already has a server.
    // The encrypted session itself is loaded by Navigation's bindOnce().
    settings.serverBaseUrl?.takeIf { it.isNotEmpty() }?.let { stored ->
      runCatching { bind(stored) }
        .onFailure { settings.lastServerProbeOk = false }
    }
  }

  fun bind(rawServerUrl: String): ServerEndpoint {
    val endpoint = ServerEndpoint.parse(rawServerUrl, allowDevHttp = BuildConfig.DEBUG)
    currentEndpoint = endpoint
    currentClient = ApiClient(endpoint)
    settings.serverBaseUrl = endpoint.display
    return endpoint
  }

  /** Binds once per process so a recreation does not clear the session. */
  suspend fun bindOnce(rawServerUrl: String): ServerEndpoint {
    val endpoint = bind(rawServerUrl)
    if (!bound) {
      session.bindServer(endpoint)
      bound = true
    }
    return endpoint
  }

  fun client(): ApiClient? = currentClient

  fun endpoint(): ServerEndpoint? = currentEndpoint

  suspend fun changeServer() {
    playbackOwner.closeAll()
    session.logout()
    currentEndpoint = null
    currentClient = null
    bound = false
    settings.serverBaseUrl = null
    settings.lastServerProbeOk = false
  }
}

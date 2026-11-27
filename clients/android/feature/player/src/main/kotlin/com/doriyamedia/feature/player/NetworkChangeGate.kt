package com.doriyamedia.feature.player

/**
 * ConnectivityManager delivers the current default network immediately after
 * registration. That callback is a baseline, not a network change. If the app
 * started offline there is no baseline callback, so the first later
 * onAvailable is a real recovery opportunity.
 */
class NetworkChangeGate(hadNetworkAtRegistration: Boolean) {
  private var baselineConsumed = !hadNetworkAtRegistration

  @Synchronized
  fun consumeAvailable(): Boolean {
    if (!baselineConsumed) {
      baselineConsumed = true
      return false
    }
    return true
  }
}

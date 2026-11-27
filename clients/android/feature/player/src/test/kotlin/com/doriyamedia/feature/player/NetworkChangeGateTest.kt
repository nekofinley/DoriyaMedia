package com.doriyamedia.feature.player

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NetworkChangeGateTest {
  @Test
  fun firstCallbackWithAnInitialNetworkIsOnlyABaseline() {
    val gate = NetworkChangeGate(hadNetworkAtRegistration = true)

    assertFalse(gate.consumeAvailable())
    assertTrue(gate.consumeAvailable())
  }

  @Test
  fun firstCallbackWhenStartingOfflineIsARealRecoveryOpportunity() {
    val gate = NetworkChangeGate(hadNetworkAtRegistration = false)

    assertTrue(gate.consumeAvailable())
    assertTrue(gate.consumeAvailable())
  }
}

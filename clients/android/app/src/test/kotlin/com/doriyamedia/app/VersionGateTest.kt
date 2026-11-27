package com.doriyamedia.app

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VersionGateTest {
  @Test
  fun comparesDottedNumericVersions() {
    assertTrue(VersionGate.isBelow("0.1.0", "0.2.0"))
    assertTrue(VersionGate.isBelow("1.9.9", "1.10.0"))
    assertFalse(VersionGate.isBelow("1.10.0", "1.9.9"))
    assertFalse(VersionGate.isBelow("0.1.0", "0.1.0"))
  }

  @Test
  fun ignoresPrefixAndSuffix() {
    assertFalse(VersionGate.isBelow("v0.1.0", "0.1.0"))
    assertFalse(VersionGate.isBelow("0.1.0-debug", "0.1.0"))
    assertTrue(VersionGate.isBelow("0.1", "0.1.1"))
  }
}

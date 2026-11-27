package com.doriyamedia.core.network

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PkceTest {
  @Test
  fun matchesRfc7636AppendixBVector() {
    val verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
    assertEquals(
      "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
      Pkce.challengeS256(verifier),
    )
  }

  @Test
  fun generatedVerifierIsBase64UrlWithoutPadding() {
    val verifier = Pkce.generateVerifier()
    assertEquals(43, verifier.length)
    assertTrue(verifier.all { it.isLetterOrDigit() || it == '-' || it == '_' })
  }
}

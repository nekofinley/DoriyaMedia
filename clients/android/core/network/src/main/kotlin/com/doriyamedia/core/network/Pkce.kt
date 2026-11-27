package com.doriyamedia.core.network

import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64

/**
 * RFC 7636 S256 verifier/challenge pair. The verifier is a secret: it stays in
 * memory for the lifetime of one device-authorization flow.
 */
object Pkce {
  private val random = SecureRandom()
  private val encoder = Base64.getUrlEncoder().withoutPadding()

  fun generateVerifier(): String {
    val bytes = ByteArray(32)
    random.nextBytes(bytes)
    return encoder.encodeToString(bytes)
  }

  fun challengeS256(verifier: String): String {
    val digest = MessageDigest.getInstance("SHA-256").digest(verifier.toByteArray(Charsets.US_ASCII))
    return encoder.encodeToString(digest)
  }
}

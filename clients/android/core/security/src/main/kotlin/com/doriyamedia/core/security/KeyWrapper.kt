package com.doriyamedia.core.security

/**
 * Wraps (encrypts) a random data-encryption key. The Android implementation
 * uses a non-exportable Android Keystore AES key; tests use a fake.
 */
interface KeyWrapper {
  fun wrap(dataKey: ByteArray): ByteArray
  fun unwrap(wrapped: ByteArray): ByteArray
}

package com.doriyamedia.core.security

import com.doriyamedia.core.network.StoredSession
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionCodecTest {
  private val codec = SessionCodec()
  private val key = codec.newDataKey()

  @Test
  fun roundTripsWithoutPlaintextTokens() {
    val session = sample()
    val encoded = codec.encode(session, key)
    assertFalse(encoded.contains(session.accessToken))
    assertFalse(encoded.contains(session.refreshToken))
    assertEquals(session, codec.decode(encoded, key))
  }

  @Test
  fun wrongKeyFailsClosed() {
    val encoded = codec.encode(sample(), key)
    assertThrows(SecureStorageException::class.java) {
      codec.decode(encoded, codec.newDataKey())
    }
  }

  @Test
  fun tamperedCiphertextFailsClosed() {
    val encoded = codec.encode(sample(), key)
    val marker = "\"ciphertext\":\""
    val index = encoded.indexOf(marker) + marker.length
    val flipped = encoded.substring(0, index) +
      (if (encoded[index] == 'A') 'B' else 'A') +
      encoded.substring(index + 1)
    assertThrows(SecureStorageException::class.java) { codec.decode(flipped, key) }
  }

  @Test
  fun rejectsWrongKeyLengthAndSchema() {
    assertThrows(SecureStorageException::class.java) {
      codec.encode(sample(), ByteArray(16))
    }
    assertThrows(SecureStorageException::class.java) {
      codec.decode("{\"schema\":9,\"iv\":\"AAAA\",\"ciphertext\":\"AAAA\"}", key)
    }
    assertThrows(SecureStorageException::class.java) { codec.decode("not json", key) }
  }

  @Test
  fun dataKeysAreRandomAndCorrectSize() {
    val another = codec.newDataKey()
    assertEquals(SessionCodec.DATA_KEY_SIZE, another.size)
    assertTrue(!key.contentEquals(another))
  }

  @Test
  fun sessionSchemaIsRejectedWhenUnsupported() {
    val encoded = codec.encode(sample().copy(schemaVersion = 99), key)
    assertThrows(SecureStorageException::class.java) { codec.decode(encoded, key) }
  }

  private fun sample() = StoredSession(
    schemaVersion = StoredSession.SCHEMA_VERSION,
    serverBaseUrl = "https://media.example",
    accessToken = "a".repeat(48),
    accessExpiresAtEpochSeconds = 1_800_000_000,
    refreshToken = "r".repeat(48),
    deviceId = "dev_example_android_0001",
    deviceName = "Pixel",
    userName = "example-user",
    userId = 42,
  )
}

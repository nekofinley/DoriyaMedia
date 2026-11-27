package com.doriyamedia.app

import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.doriyamedia.core.network.StoredSession
import com.doriyamedia.core.security.FileSessionStorage
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Runs against the real Android Keystore: proves the wrapped data key can be
 * created and unwrapped in a hardware-backed (or software TEE) keystore and
 * that the token never reaches the filesystem in plaintext.
 */
@RunWith(AndroidJUnit4::class)
class SecureSessionInstrumentedTest {
  private val context = ApplicationProvider.getApplicationContext<android.content.Context>()

  @Test
  fun storesAndReadsSessionThroughKeystore() {
    val storage = FileSessionStorage(context)
    storage.clear()
    val session = sample()
    storage.write(session)

    val ciphertext = File(context.filesDir, "session.bin").readText()
    assertFalse(ciphertext.contains(session.accessToken))
    assertFalse(ciphertext.contains(session.refreshToken))
    assertTrue(File(context.filesDir, "session.key").exists())

    assertEquals(session, storage.read())

    // Rewriting must reuse the existing key and stay readable.
    val rotated = session.copy(refreshToken = "s".repeat(48))
    storage.write(rotated)
    assertEquals(rotated, storage.read())
  }

  @Test
  fun clearRemovesCiphertextAndKey() {
    val storage = FileSessionStorage(context)
    storage.write(sample())
    storage.clear()
    assertNull(storage.read())
    assertFalse(File(context.filesDir, "session.bin").exists())
    assertFalse(File(context.filesDir, "session.key").exists())
  }

  @Test
  fun missingKeyFailsClosedInsteadOfReturningPlaintext() {
    val storage = FileSessionStorage(context)
    storage.write(sample())
    File(context.filesDir, "session.key").delete()
    val error = runCatching { storage.read() }.exceptionOrNull()
    assertTrue(error is com.doriyamedia.core.security.SecureStorageException)
    storage.clear()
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

package com.doriyamedia.core.security

import android.content.Context
import com.doriyamedia.core.network.StoredSession
import java.io.File
import java.io.IOException
import java.util.Base64

/**
 * Encrypted session file in the app's private storage. The data key is wrapped
 * by Android Keystore and stored next to the ciphertext; writes are atomic via
 * a temp file + rename. Plaintext tokens never touch the filesystem.
 */
class FileSessionStorage(
  context: Context,
  private val keyWrapper: KeyWrapper = KeystoreKeyWrapper(),
) : SessionStorage {
  private val file = File(context.filesDir, "session.bin")
  private val keyFile = File(context.filesDir, "session.key")
  private val codec = SessionCodec()

  @Synchronized
  override fun read(): StoredSession? {
    if (!file.exists()) return null
    if (!keyFile.exists()) throw SecureStorageException("Stored session key is missing.")
    val dataKey = unwrapStoredKey()
    val raw = try {
      file.readText(Charsets.UTF_8)
    } catch (error: IOException) {
      throw SecureStorageException("Stored session could not be read.", error)
    }
    return codec.decode(raw, dataKey)
  }

  @Synchronized
  override fun write(session: StoredSession) {
    val dataKey = if (keyFile.exists()) {
      unwrapStoredKey()
    } else {
      val fresh = codec.newDataKey()
      atomicWrite(keyFile, Base64.getEncoder().encodeToString(keyWrapper.wrap(fresh)))
      fresh
    }
    atomicWrite(file, codec.encode(session, dataKey))
  }

  @Synchronized
  override fun clear() {
    file.delete()
    keyFile.delete()
    if (file.exists() || keyFile.exists()) {
      throw SecureStorageException("Stored session could not be cleared.")
    }
  }

  private fun unwrapStoredKey(): ByteArray {
    val wrapped = try {
      Base64.getDecoder().decode(keyFile.readText(Charsets.UTF_8).trim())
    } catch (error: RuntimeException) {
      throw SecureStorageException("Stored session key is malformed.", error)
    }
    return try {
      keyWrapper.unwrap(wrapped)
    } catch (error: Exception) {
      throw SecureStorageException("Stored session key could not be unwrapped.", error)
    }
  }

  private fun atomicWrite(target: File, value: String) {
    val tmp = File(target.parentFile, target.name + ".tmp")
    try {
      tmp.writeText(value, Charsets.UTF_8)
      if (!tmp.renameTo(target)) {
        target.delete()
        if (!tmp.renameTo(target)) throw IOException("rename failed")
      }
    } catch (error: IOException) {
      tmp.delete()
      throw SecureStorageException("Stored session could not be saved.", error)
    }
  }
}

package com.doriyamedia.core.security

import com.doriyamedia.core.network.StoredSession
import com.google.gson.JsonObject
import com.google.gson.JsonParser
import java.security.SecureRandom
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * AES-256-GCM codec for the stored session. The 256-bit data key is supplied
 * by the caller and is itself wrapped by [KeyWrapper]; the on-disk envelope
 * never contains a plaintext token.
 */
class SessionCodec {
  private val random = SecureRandom()

  fun newDataKey(): ByteArray = ByteArray(DATA_KEY_SIZE).also(random::nextBytes)

  fun encode(session: StoredSession, dataKey: ByteArray): String {
    if (dataKey.size != DATA_KEY_SIZE) throw SecureStorageException("Invalid device key.")
    val iv = ByteArray(IV_SIZE).also(random::nextBytes)
    val cipher = Cipher.getInstance(TRANSFORMATION)
    cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(dataKey, "AES"), GCMParameterSpec(128, iv))
    val ciphertext = cipher.doFinal(GsonCodec.encode(session).toByteArray(Charsets.UTF_8))
    return JsonObject().apply {
      addProperty("schema", ENVELOPE_SCHEMA)
      addProperty("iv", Base64.getEncoder().encodeToString(iv))
      addProperty("ciphertext", Base64.getEncoder().encodeToString(ciphertext))
    }.toString()
  }

  fun decode(raw: String, dataKey: ByteArray): StoredSession {
    if (dataKey.size != DATA_KEY_SIZE) throw SecureStorageException("Invalid device key.")
    val envelope = try {
      JsonParser.parseString(raw).asJsonObject
    } catch (error: RuntimeException) {
      throw SecureStorageException("Stored session is malformed.", error)
    }
    if (envelope.get("schema")?.asInt != ENVELOPE_SCHEMA) {
      throw SecureStorageException("Unsupported stored session schema.")
    }
    val iv = decodeBase64(envelope.get("iv")?.asString)
    val ciphertext = decodeBase64(envelope.get("ciphertext")?.asString)
    if (iv.size != IV_SIZE) throw SecureStorageException("Invalid IV.")
    val cipher = Cipher.getInstance(TRANSFORMATION)
    cipher.init(Cipher.DECRYPT_MODE, SecretKeySpec(dataKey, "AES"), GCMParameterSpec(128, iv))
    val plain = try {
      cipher.doFinal(ciphertext)
    } catch (error: Exception) {
      throw SecureStorageException("Stored session could not be decrypted.", error)
    }
    return GsonCodec.decode(String(plain, Charsets.UTF_8))
  }

  private fun decodeBase64(value: String?): ByteArray {
    if (value == null) throw SecureStorageException("Stored session is malformed.")
    return try {
      Base64.getDecoder().decode(value)
    } catch (error: IllegalArgumentException) {
      throw SecureStorageException("Stored session is malformed.", error)
    }
  }

  companion object {
    const val DATA_KEY_SIZE = 32
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val IV_SIZE = 12
    private const val ENVELOPE_SCHEMA = 1
  }
}

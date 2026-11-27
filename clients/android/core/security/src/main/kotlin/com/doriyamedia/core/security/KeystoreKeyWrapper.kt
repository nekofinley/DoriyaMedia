package com.doriyamedia.core.security

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Android Keystore AES-256-GCM key used only to wrap the random data key.
 * Authentication is not required so background token refresh keeps working;
 * the key still never leaves the Keystore.
 */
class KeystoreKeyWrapper(
  private val alias: String = "doriya.session.wrap.v1",
) : KeyWrapper {
  override fun wrap(dataKey: ByteArray): ByteArray {
    val cipher = Cipher.getInstance(TRANSFORMATION)
    cipher.init(Cipher.ENCRYPT_MODE, secretKey())
    val iv = cipher.iv
    val enc = cipher.doFinal(dataKey)
    return ByteArray(1 + iv.size + enc.size).also {
      it[0] = iv.size.toByte()
      iv.copyInto(it, 1)
      enc.copyInto(it, 1 + iv.size)
    }
  }

  override fun unwrap(wrapped: ByteArray): ByteArray {
    if (wrapped.isEmpty()) throw SecureStorageException("Wrapped key is empty.")
    val ivLength = wrapped[0].toInt()
    if (ivLength <= 0 || wrapped.size <= 1 + ivLength) {
      throw SecureStorageException("Wrapped key is malformed.")
    }
    val iv = wrapped.copyOfRange(1, 1 + ivLength)
    val enc = wrapped.copyOfRange(1 + ivLength, wrapped.size)
    val cipher = Cipher.getInstance(TRANSFORMATION)
    cipher.init(Cipher.DECRYPT_MODE, secretKey(), GCMParameterSpec(128, iv))
    return cipher.doFinal(enc)
  }

  private fun secretKey(): SecretKey {
    val keyStore = KeyStore.getInstance(PROVIDER).apply { load(null) }
    (keyStore.getEntry(alias, null) as? KeyStore.SecretKeyEntry)?.let { return it.secretKey }
    val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER)
    generator.init(
      KeyGenParameterSpec.Builder(
        alias,
        KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
      )
        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
        .setKeySize(256)
        .setUserAuthenticationRequired(false)
        .build(),
    )
    return generator.generateKey()
  }

  private companion object {
    const val PROVIDER = "AndroidKeyStore"
    const val TRANSFORMATION = "AES/GCM/NoPadding"
  }
}

package com.doriyamedia.core.security

import com.doriyamedia.core.network.StoredSession
import com.google.gson.Gson
import com.google.gson.JsonObject
import com.google.gson.JsonParser

internal object GsonCodec {
  private val gson = Gson()

  fun encode(session: StoredSession): String = gson.toJson(session)

  fun decode(raw: String): StoredSession {
    val obj = try {
      JsonParser.parseString(raw).asJsonObject
    } catch (error: RuntimeException) {
      throw SecureStorageException("Stored session is malformed.", error)
    }
    val schema = obj.get("schemaVersion")?.asInt
    if (schema != StoredSession.SCHEMA_VERSION) {
      throw SecureStorageException("Unsupported stored session version.")
    }
    val session = try {
      gson.fromJson(obj, StoredSession::class.java)
    } catch (error: RuntimeException) {
      throw SecureStorageException("Stored session is malformed.", error)
    }
    if (session.accessToken.length < 32 || session.refreshToken.length < 32) {
      throw SecureStorageException("Stored session is incomplete.")
    }
    return session
  }
}

package com.doriyamedia.core.network

import com.google.gson.JsonElement
import com.google.gson.JsonObject
import com.google.gson.JsonParser

internal object Json {
  fun parseObject(raw: String): JsonObject {
    val element: JsonElement = try {
      JsonParser.parseString(raw)
    } catch (error: RuntimeException) {
      throw ProtocolException("The server returned invalid JSON.")
    }
    return element as? JsonObject
      ?: throw ProtocolException("The server returned a non-object response.")
  }

  fun optString(obj: JsonObject, key: String): String? =
    obj.get(key)?.takeIf { !it.isJsonNull }?.asString

  fun requireString(obj: JsonObject, key: String): String =
    optString(obj, key) ?: throw ProtocolException("Missing field $key.")

  fun optLong(obj: JsonObject, key: String): Long? =
    obj.get(key)?.takeIf { !it.isJsonNull }?.asLong

  fun optInt(obj: JsonObject, key: String): Int? =
    obj.get(key)?.takeIf { !it.isJsonNull }?.asInt

  fun optDouble(obj: JsonObject, key: String): Double? =
    obj.get(key)?.takeIf { !it.isJsonNull }?.asDouble

  fun optBoolean(obj: JsonObject, key: String): Boolean? =
    obj.get(key)?.takeIf { !it.isJsonNull }?.asBoolean

  fun optObject(obj: JsonObject, key: String): JsonObject? =
    obj.get(key)?.takeIf { it.isJsonObject }?.asJsonObject

  fun optArray(obj: JsonObject, key: String): List<JsonObject>? {
    val array = obj.get(key) ?: return null
    if (array.isJsonNull) return null
    if (!array.isJsonArray) throw ProtocolException("Field $key must be an array.")
    return array.asJsonArray.map {
      it as? JsonObject ?: throw ProtocolException("Field $key must contain objects.")
    }
  }

  fun optStringArray(obj: JsonObject, key: String): List<String>? {
    val array = obj.get(key) ?: return null
    if (array.isJsonNull) return null
    if (!array.isJsonArray) throw ProtocolException("Field $key must be an array.")
    return array.asJsonArray.map { element ->
      if (!element.isJsonPrimitive || !element.asJsonPrimitive.isString) {
        throw ProtocolException("Field $key must contain strings.")
      }
      element.asString
    }
  }
}

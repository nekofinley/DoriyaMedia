package com.doriyamedia.core.network

/**
 * A stable API v1 failure. Callers branch on [code], never on [message].
 */
class ApiException(
  val code: String,
  override val message: String,
  val httpStatus: Int,
  val details: Map<String, Any?> = emptyMap(),
  val retryAfterSeconds: Int? = null,
) : Exception(message) {
  val isUnauthorized: Boolean get() = httpStatus == 401
  val isReauthRequired: Boolean
    get() = code == DEVICE_REVOKED ||
      code == REFRESH_TOKEN_INVALID ||
      code == REFRESH_REUSE_DETECTED ||
      code == UNAUTHENTICATED

  companion object {
    const val INVALID_REQUEST = "invalid_request"
    const val UNAUTHENTICATED = "unauthenticated"
    const val FORBIDDEN = "forbidden"
    const val FEATURE_DISABLED = "feature_disabled"
    const val CLIENT_UPGRADE_REQUIRED = "client_upgrade_required"
    const val DEVICE_REVOKED = "device_revoked"
    const val AUTHORIZATION_DENIED = "authorization_denied"
    const val AUTHORIZATION_EXPIRED = "authorization_expired"
    const val AUTHORIZATION_CONSUMED = "authorization_consumed"
    const val AUTHORIZATION_NOT_FOUND = "authorization_not_found"
    const val INVALID_GRANT = "invalid_grant"
    const val REFRESH_TOKEN_INVALID = "refresh_token_invalid"
    const val REFRESH_REUSE_DETECTED = "refresh_reuse_detected"
    const val RATE_LIMITED = "rate_limited"
    const val NOT_FOUND = "not_found"
  }
}

/** Transport-level failure (no HTTP response). */
class NetworkException(message: String, cause: Throwable? = null) : Exception(message, cause)

class ProtocolException(message: String) : Exception(message)

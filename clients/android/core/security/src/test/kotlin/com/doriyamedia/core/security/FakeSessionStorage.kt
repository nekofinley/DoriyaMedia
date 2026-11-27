package com.doriyamedia.core.security

import com.doriyamedia.core.network.StoredSession

class FakeSessionStorage(
  var stored: StoredSession? = null,
  var readError: SecureStorageException? = null,
) : SessionStorage {
  var writes = 0
  var clears = 0

  override fun read(): StoredSession? {
    readError?.let { throw it }
    return stored
  }

  override fun write(session: StoredSession) {
    writes++
    stored = session
  }

  override fun clear() {
    clears++
    stored = null
  }
}

package com.doriyamedia.core.security

import com.doriyamedia.core.network.StoredSession

interface SessionStorage {
  fun read(): StoredSession?
  fun write(session: StoredSession)
  fun clear()
}

package com.doriyamedia.app

import com.doriyamedia.core.network.ApiClient
import org.junit.Assert.assertEquals
import org.junit.Test

class VersionConsistencyTest {
  @Test
  fun appAndNetworkUseTheSameReleaseVersion() {
    assertEquals(BuildConfig.CLIENT_VERSION, ApiClient.CLIENT_VERSION)
  }
}

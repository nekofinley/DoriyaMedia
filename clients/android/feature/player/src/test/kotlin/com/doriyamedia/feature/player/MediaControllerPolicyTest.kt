package com.doriyamedia.feature.player

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MediaControllerPolicyTest {
  @Test
  fun allowsOwnAppTrustedAndSystemMediaControllers() {
    assertTrue(
      MediaControllerPolicy.allows(
        packageName = "com.doriyamedia.app",
        uid = 10_000,
        ownUid = 10_000,
        ownPackageName = "com.doriyamedia.app",
        isTrusted = false,
      ),
    )
    assertTrue(
      MediaControllerPolicy.allows(
        packageName = "com.android.systemui",
        uid = 1_002,
        ownUid = 10_000,
        ownPackageName = "com.doriyamedia.app",
        isTrusted = false,
      ),
    )
    assertTrue(
      MediaControllerPolicy.allows(
        packageName = "com.example.assistant",
        uid = 10_001,
        ownUid = 10_000,
        ownPackageName = "com.doriyamedia.app",
        isTrusted = true,
      ),
    )
  }

  @Test
  fun rejectsAnUnrelatedThirdPartyController() {
    assertFalse(
      MediaControllerPolicy.allows(
        packageName = "com.example.untrusted",
        uid = 10_002,
        ownUid = 10_000,
        ownPackageName = "com.doriyamedia.app",
        isTrusted = false,
      ),
    )
  }
}

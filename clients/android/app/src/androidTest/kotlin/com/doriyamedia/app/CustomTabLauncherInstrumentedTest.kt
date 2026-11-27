package com.doriyamedia.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class CustomTabLauncherInstrumentedTest {
  @Test
  fun acceptsOnlyHostedHttpUrls() {
    assertTrue(CustomTabLauncher.isAllowed("https://media.example/device?code=ABCDE-FGHJK"))
    assertTrue(CustomTabLauncher.isAllowed("http://10.0.2.2:8080/device?code=ABCDE-FGHJK"))
    assertFalse(CustomTabLauncher.isAllowed("javascript:alert(1)"))
    assertFalse(CustomTabLauncher.isAllowed("intent://media.example#Intent;end"))
    assertFalse(CustomTabLauncher.isAllowed("https://user:pw@media.example/device"))
    assertFalse(CustomTabLauncher.isAllowed("/relative"))
  }
}

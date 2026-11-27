package com.doriyamedia.feature.library

import com.doriyamedia.core.network.ApiException
import com.doriyamedia.core.network.Device
import com.doriyamedia.core.network.NetworkException
import com.doriyamedia.core.network.Page
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ViewModelsTest {
  private val dispatcher = StandardTestDispatcher()

  @Before
  fun setUp() {
    Dispatchers.setMain(dispatcher)
  }

  @After
  fun tearDown() {
    Dispatchers.resetMain()
  }

  @Test
  fun homeLoadsAndReportsFailure() = runTest(dispatcher) {
    val api = FakeLibraryApi()
    val model = HomeViewModel(api)
    testScheduler.advanceUntilIdle()
    assertTrue(model.state.value.load is LoadState.Ready)

    api.homeError = NetworkException("offline")
    model.load()
    testScheduler.advanceUntilIdle()
    val failed = model.state.value.load as LoadState.Failed
    assertEquals("network_unavailable", failed.error.code)
    assertEquals(UiAction.RETRY, failed.error.action)
  }

  @Test
  fun revokedDeviceMapsToReauth() = runTest(dispatcher) {
    val api = FakeLibraryApi().apply {
      homeError = ApiException(ApiException.DEVICE_REVOKED, "revoked", 401)
    }
    val model = HomeViewModel(api)
    testScheduler.advanceUntilIdle()
    val failed = model.state.value.load as LoadState.Failed
    assertEquals(UiAction.REAUTH, failed.error.action)
  }

  @Test
  fun upgradeRequiredMapsToUpgrade() = runTest(dispatcher) {
    val api = FakeLibraryApi().apply {
      homeError = ApiException(ApiException.CLIENT_UPGRADE_REQUIRED, "old", 400)
    }
    val model = HomeViewModel(api)
    testScheduler.advanceUntilIdle()
    val failed = model.state.value.load as LoadState.Failed
    assertEquals(UiAction.UPGRADE, failed.error.action)
  }

  @Test
  fun forbiddenMapsToAccountUnavailable() = runTest(dispatcher) {
    val api = FakeLibraryApi().apply {
      homeError = ApiException(ApiException.FORBIDDEN, "server text", 403)
    }
    val model = HomeViewModel(api)
    testScheduler.advanceUntilIdle()
    val failed = model.state.value.load as LoadState.Failed
    assertEquals(UiAction.DISMISS, failed.error.action)
    assertEquals("当前账号无法使用客户端，请联系管理员。", failed.error.message)
  }

  @Test
  fun browseFiltersAndSearches() = runTest(dispatcher) {
    val api = FakeLibraryApi()
    val model = BrowseViewModel(api, 1)
    testScheduler.advanceUntilIdle()
    model.setType("movie")
    testScheduler.advanceUntilIdle()
    model.setQuery(" example ")
    model.load()
    testScheduler.advanceUntilIdle()
    assertEquals("movie", model.state.value.type)
    assertEquals(LoadState.Ready(Page(listOf(sampleItem()), 1)), model.state.value.load)
  }

  @Test
  fun detailUsesFirstFileProgress() = runTest(dispatcher) {
    val api = FakeLibraryApi()
    val model = DetailViewModel(api, 101)
    testScheduler.advanceUntilIdle()
    val ready = model.state.value.load as LoadState.Ready
    assertEquals("Example Movie", ready.value.item.name)
    assertEquals(null, model.state.value.progress)
  }

  @Test
  fun refreshReloadsAfterReauthorization() = runTest(dispatcher) {
    val api = FakeLibraryApi().apply {
      homeError = ApiException(ApiException.DEVICE_REVOKED, "revoked", 401)
    }
    val model = HomeViewModel(api)
    testScheduler.advanceUntilIdle()
    assertTrue(model.state.value.load is LoadState.Failed)

    api.homeError = null
    model.refresh()
    testScheduler.advanceUntilIdle()
    assertTrue(model.state.value.load is LoadState.Ready)
  }

  @Test
  fun devicesRevokeRefreshesList() = runTest(dispatcher) {
    val api = FakeLibraryApi().apply {
      devices = listOf(
        Device("dev_example_android_0001", "Pixel", "android", "0.1.0", null, null, null),
      )
    }
    val model = DevicesViewModel(api)
    testScheduler.advanceUntilIdle()
    model.revoke("dev_example_android_0001")
    testScheduler.advanceUntilIdle()
    assertEquals(listOf("dev_example_android_0001"), api.revoked)
    val ready = model.state.value.load as LoadState.Ready
    assertTrue(ready.value.single().revokedAt != null)
  }

  @Test
  fun settingsLogoutInvokesCallback() = runTest(dispatcher) {
    var loggedOut = false
    val model = SettingsViewModel(FakeLibraryApi(), onLogout = { loggedOut = true })
    testScheduler.advanceUntilIdle()
    model.logout()
    testScheduler.advanceUntilIdle()
    assertTrue(loggedOut)
  }
}

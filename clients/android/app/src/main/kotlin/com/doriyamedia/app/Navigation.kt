package com.doriyamedia.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.Saver
import androidx.compose.ui.platform.LocalContext
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.ui.Alignment
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import com.doriyamedia.core.network.ApiException
import com.doriyamedia.core.network.Library
import com.doriyamedia.core.network.ServerEndpoint
import com.doriyamedia.core.player.SessionPlaybackTicketApi
import com.doriyamedia.core.security.SessionState
import com.doriyamedia.core.security.SessionView
import com.doriyamedia.feature.library.DeviceAuthViewModel
import com.doriyamedia.feature.library.SessionLibraryApi
import com.doriyamedia.feature.library.ui.BrowseScreen
import com.doriyamedia.feature.library.ui.CenteredMessage
import com.doriyamedia.feature.library.ui.DetailScreen
import com.doriyamedia.feature.library.ui.DeviceAuthScreen
import com.doriyamedia.feature.library.ui.HomeScreen
import com.doriyamedia.feature.library.ui.LibrariesScreen
import com.doriyamedia.feature.library.ui.Palette
import com.doriyamedia.feature.library.ui.SettingsScreen
import com.doriyamedia.feature.library.ui.SurfaceCard
import com.doriyamedia.feature.player.PlayerProgressStore
import com.doriyamedia.feature.player.PlayerScreen
import com.doriyamedia.feature.player.PlayerFeatureFlags
import com.doriyamedia.feature.player.PlayerViewModel
import com.doriyamedia.feature.player.PlaybackIdentity
import kotlinx.coroutines.launch

internal sealed interface Dest {
  data object Login : Dest
  data object Home : Dest
  data object Libraries : Dest
  data object Settings : Dest
  data class Browse(val library: Library) : Dest
  data class Detail(val itemId: Long) : Dest
  data class Player(
    val fileId: Long,
    val title: String,
    val itemId: Long?,
  ) : Dest
}

private val DestSaver: Saver<MutableState<Dest>, Any> =
  Saver(
    save = { state ->
      val dest = state.value
      when (dest) {
        Dest.Login -> listOf("login")
        Dest.Home -> listOf("home")
        Dest.Libraries -> listOf("libraries")
        Dest.Settings -> listOf("settings")
        is Dest.Browse -> listOf("browse", dest.library.id, dest.library.name, dest.library.type)
        is Dest.Detail -> listOf("detail", dest.itemId)
        is Dest.Player -> listOf("player", dest.fileId, dest.title, dest.itemId ?: -1L)
      }
    },
    restore = { raw ->
      val restored =
        when (val values = raw as? List<*>) {
          null -> Dest.Login
          else -> when (values.firstOrNull()) {
        "login" -> Dest.Login
        "home" -> Dest.Home
        "libraries" -> Dest.Libraries
        "settings" -> Dest.Settings
        "browse" ->
          Dest.Browse(
            Library(
              id = (values.getOrNull(1) as? Long) ?: 0L,
              name = (values.getOrNull(2) as? String).orEmpty(),
              type = (values.getOrNull(3) as? String).orEmpty(),
            ),
          )
        "detail" -> Dest.Detail((values.getOrNull(1) as? Long) ?: 0L)
        "player" ->
          Dest.Player(
            fileId = (values.getOrNull(1) as? Long) ?: 0L,
            title = (values.getOrNull(2) as? String).orEmpty(),
            itemId = (values.getOrNull(3) as? Long)?.takeIf { it >= 0 },
          )
        else -> Dest.Login
          }
        }
      mutableStateOf(restored)
    },
  )

@Composable
fun DoriyaNavHost(
  app: DoriyaApp,
  openBrowser: (String) -> Unit,
  onEnterPictureInPicture: (() -> Boolean)? = null,
  pictureInPicture: Boolean = false,
  finish: () -> Unit,
) {
  val appSettings = remember { app.settings }
  val context = LocalContext.current
  var endpoint by remember { mutableStateOf(app.endpoint()) }
  var serverError by remember { mutableStateOf<String?>(null) }
  val lastInput = remember { appSettings.serverBaseUrl.orEmpty() }
  val scope = rememberCoroutineScope()
  var sessionView by remember { mutableStateOf(app.session.view()) }
  var upgradeRequired by remember { mutableStateOf<String?>(null) }
  var playerFlags by remember { mutableStateOf(PlayerFeatureFlags()) }
  var destState =
    rememberSaveable(saver = DestSaver) { mutableStateOf<Dest>(Dest.Login) }
  val dest = destState.value
  var metaCheck by remember { mutableIntStateOf(0) }

  LaunchedEffect(app) {
    app.session.views.collect { view ->
      sessionView = view
    }
  }

  if (endpoint == null) {
    ServerSetupScreen(
      initial = lastInput,
      error = serverError,
      onSubmit = { raw ->
        scope.launch {
          runCatching { app.bindOnce(raw) }
            .onSuccess {
              endpoint = it
              appSettings.lastServerProbeOk = true
              serverError = null
              sessionView = app.session.view()
              destState.value = if (sessionView.state == SessionState.AUTHENTICATED) Dest.Home else Dest.Login
            }
            .onFailure { error ->
              serverError = error.message ?: "服务器地址无效。"
            }
        }
      },
    )
    return
  }
  val activeEndpoint = endpoint ?: return

  LaunchedEffect(endpoint, metaCheck) {
    val active = endpoint ?: return@LaunchedEffect
    val result = runCatching {
      val meta = active.let { app.client()?.meta() }
      if (meta == null) return@LaunchedEffect
      val minimum = meta.minimumAndroidVersion
      playerFlags = PlayerFeatureFlags.from(meta.features)
      if (meta.contractVersion != 1) {
        upgradeRequired = "服务器契约版本 ${meta.contractVersion} 不受支持，请更新客户端。"
      } else if (minimum != null && VersionGate.isBelow(BuildConfig.CLIENT_VERSION, minimum)) {
        upgradeRequired = "当前客户端版本过低（需要 $minimum），请更新后重试。"
      } else {
        upgradeRequired = null
      }
    }
    if (result.isFailure) {
      // A meta failure is not fatal: the auth screen surfaces the real error.
      // Keep the last known flags rather than re-enabling a remotely stopped
      // player because of a transient network error.
      upgradeRequired = null
    }
  }

  upgradeRequired?.let { message ->
    UpgradeScreen(
      message = message,
      onChangeServer = {
        scope.launch {
          app.changeServer()
          endpoint = null
        }
      },
      onRetry = {
        upgradeRequired = null
        metaCheck += 1
      },
    )
    return
  }

  val api = remember(endpoint) { SessionLibraryApi(app.session) }

  // Restore the encrypted session on every process start, before any screen
  // issues an authenticated request.
  LaunchedEffect(endpoint) {
    val active = endpoint ?: return@LaunchedEffect
    val result = runCatching { app.bindOnce(active.display) }
    if (result.isSuccess) {
      appSettings.lastServerProbeOk = true
      sessionView = app.session.view()
      // Configuration changes restore the saved player destination. Only an
      // unauthenticated process start is forced back to Login.
      if (sessionView.state != SessionState.AUTHENTICATED) {
        destState.value = Dest.Login
      }
    } else {
      appSettings.lastServerProbeOk = false
      serverError = result.exceptionOrNull()?.message
      endpoint = null
    }
  }

  LaunchedEffect(sessionView.state) {
    when (sessionView.state) {
      SessionState.AUTHENTICATED -> if (dest == Dest.Login) destState.value = Dest.Home
      SessionState.SIGNED_OUT -> {
        app.playbackOwner.closeAll()
        if (dest != Dest.Login) destState.value = Dest.Login
      }
      SessionState.BLOCKED -> {
        app.playbackOwner.closeAll()
        destState.value = Dest.Login
      }
      else -> Unit
    }
  }

  when (val current = dest) {
    Dest.Login -> {
      val authModel: DeviceAuthViewModel = viewModel {
        DeviceAuthViewModel(
          api = app.client() ?: error("client not bound"),
          session = app.session,
          deviceName = android.os.Build.MODEL ?: "Android device",
          openBrowser = openBrowser,
        )
      }
      DeviceAuthScreen(
        model = authModel,
        serverUrl = activeEndpoint.toString(),
        notice = sessionView.notice?.takeIf { it.askReauth }?.message,
        onSuccess = { destState.value = Dest.Home },
        onCancel = { destState.value = Dest.Login },
      )
    }
    Dest.Home -> HomeScreen(
      api = api,
      onOpenItem = { destState.value = Dest.Detail(it) },
      onPlay = { fileId, itemId, title ->
        if (playerFlags.nativePlayerEnabled) {
          destState.value = Dest.Player(fileId = fileId, title = title, itemId = itemId)
        } else {
          openBrowser(activeEndpoint.url("/play/$fileId").toString())
        }
      },
      onOpenLibrary = { destState.value = Dest.Browse(it) },
      onReauth = { destState.value = Dest.Login },
      onOpenSettings = { destState.value = Dest.Settings },
      onOpenLibraries = { destState.value = Dest.Libraries },
    )
    Dest.Libraries -> LibrariesScreen(
      api = api,
      onOpenLibrary = { destState.value = Dest.Browse(it) },
      onReauth = { destState.value = Dest.Login },
      onBack = { destState.value = Dest.Home },
    )
    Dest.Settings -> SettingsScreen(
      api = api,
      serverUrl = activeEndpoint.toString(),
      appVersion = BuildConfig.CLIENT_VERSION,
      onLogout = {
        app.playbackOwner.closeAll()
        app.session.logout()
        destState.value = Dest.Login
      },
      onReauth = { destState.value = Dest.Login },
      onChangeServer = {
        scope.launch {
          app.changeServer()
          endpoint = null
          destState.value = Dest.Home
        }
      },
      onExportDiagnostics = {
        DiagnosticsReport.share(context)
      },
      onBack = { destState.value = Dest.Home },
    )
    is Dest.Browse -> BrowseScreen(
      api = api,
      library = current.library,
      onOpenItem = { destState.value = Dest.Detail(it) },
      onReauth = { destState.value = Dest.Login },
      onBack = { destState.value = Dest.Home },
    )
    is Dest.Detail -> DetailScreen(
      api = api,
      itemId = current.itemId,
      onOpenItem = { destState.value = Dest.Detail(it) },
      onPlay = { fileId, title, itemId ->
        if (playerFlags.nativePlayerEnabled) {
          destState.value = Dest.Player(fileId = fileId, title = title, itemId = itemId)
        } else {
          openBrowser(activeEndpoint.url("/play/$fileId").toString())
        }
      },
      onReauth = { destState.value = Dest.Login },
      onBack = { destState.value = Dest.Home },
    )
    is Dest.Player -> {
      if (!playerFlags.nativePlayerEnabled) {
        LaunchedEffect(current.fileId) {
          openBrowser(activeEndpoint.url("/play/${current.fileId}").toString())
          destState.value = current.itemId?.let { Dest.Detail(it) } ?: Dest.Home
        }
        return
      }
      val progressStore = remember(api) {
        object : PlayerProgressStore {
          override suspend fun read(fileId: Long): Double? =
            api.progress(fileId).position

          override suspend fun write(
            fileId: Long,
            position: Double,
            duration: Double,
          ) {
            api.writeProgress(fileId, position, duration)
          }
        }
      }
      val playerModel = remember(current.fileId) {
        val deviceId =
          checkNotNull(app.session.currentDeviceId()) {
            "The authenticated session has no device id."
          }
        val admitted = playerFlags.allowedTransports()
        app.playbackOwner
          .acquire(
            identity =
              PlaybackIdentity(
                fileId = current.fileId,
                deviceId = deviceId,
                admittedTransports = admitted,
              ),
          ) {
            PlayerViewModel(
              application = app,
              ticketApi = SessionPlaybackTicketApi(app.session),
              fileId = current.fileId,
              title = current.title,
              deviceId = deviceId,
              progressStore = progressStore,
              admittedTransports = admitted,
              playbackSessionHost = app.playbackSessionHost,
              engineDecision = playerFlags.effectiveEngine(),
            )
          }.also { model ->
          model.setExternalStopHandler {
            // The service may receive Stop after the player destination has
            // been left. Release the owner immediately instead of relying on
            // a Compose disposal that may already have happened.
            app.playbackOwner.release(model)
            val activeDest = destState.value
            if (activeDest is Dest.Player && activeDest.fileId == current.fileId) {
              destState.value = activeDest.itemId?.let(Dest::Detail) ?: Dest.Home
            }
          }
        }
      }
      PlayerScreen(
        model = playerModel,
        onBack = {
          destState.value = current.itemId?.let(Dest::Detail) ?: Dest.Home
        },
        onStop = {
          app.playbackOwner.release(playerModel)
          destState.value = current.itemId?.let(Dest::Detail) ?: Dest.Home
        },
        onReauth = {
          app.playbackOwner.release(playerModel)
          destState.value = Dest.Login
        },
        onEnterPictureInPicture = onEnterPictureInPicture,
        pictureInPicture = pictureInPicture,
      )
    }
  }
}

@Composable
private fun UpgradeScreen(
  message: String,
  onChangeServer: () -> Unit,
  onRetry: () -> Unit,
) {
  Column(
    modifier = Modifier
      .fillMaxSize()
      .background(Palette.Bg0)
      .padding(24.dp),
    verticalArrangement = Arrangement.Center,
  ) {
    Text("需要更新客户端", style = MaterialTheme.typography.displaySmall, color = Palette.Text1)
    Spacer(Modifier.height(12.dp))
    Text(message, style = MaterialTheme.typography.bodyMedium, color = Palette.Text2)
    Spacer(Modifier.height(20.dp))
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
      Button(
        onClick = onRetry,
        colors = ButtonDefaults.buttonColors(
          containerColor = Palette.Brand,
          contentColor = Palette.BrandInk,
        ),
      ) { Text("重新检查") }
      androidx.compose.material3.OutlinedButton(onClick = onChangeServer) { Text("更换服务器") }
    }
  }
}

@Composable
private fun ServerSetupScreen(
  initial: String,
  error: String?,
  onSubmit: (String) -> Unit,
) {
  var value by remember(initial) { mutableStateOf(initial) }
  Column(
    modifier = Modifier
      .fillMaxSize()
      .background(Palette.Bg0)
      .padding(24.dp),
    verticalArrangement = Arrangement.Center,
  ) {
    Text("Doriya", style = MaterialTheme.typography.displaySmall, color = Palette.Text1)
    Spacer(Modifier.height(8.dp))
    Text(
      "输入服务器地址以连接媒体库。",
      style = MaterialTheme.typography.bodyMedium,
      color = Palette.Text2,
    )
    Spacer(Modifier.height(24.dp))
    OutlinedTextField(
      value = value,
      onValueChange = { value = it },
      label = { Text("服务器地址") },
      placeholder = { Text("https://media.example") },
      singleLine = true,
      isError = error != null,
      keyboardOptions = KeyboardOptions(
        keyboardType = KeyboardType.Uri,
        imeAction = ImeAction.Done,
      ),
      colors = OutlinedTextFieldDefaults.colors(
        focusedBorderColor = Palette.Brand,
        unfocusedBorderColor = Palette.Line2,
        focusedTextColor = Palette.Text1,
        unfocusedTextColor = Palette.Text1,
        focusedLabelColor = Palette.Brand,
        unfocusedLabelColor = Palette.Text3,
      ),
      modifier = Modifier.fillMaxWidth(),
    )
    if (error != null) {
      Text(
        text = error,
        style = MaterialTheme.typography.bodySmall,
        color = Palette.Danger,
        modifier = Modifier.padding(top = 8.dp),
      )
    }
    Spacer(Modifier.height(16.dp))
    Button(
      onClick = { onSubmit(value) },
      colors = ButtonDefaults.buttonColors(
        containerColor = Palette.Brand,
        contentColor = Palette.BrandInk,
      ),
      modifier = Modifier.fillMaxWidth(),
    ) { Text("连接") }
    Spacer(Modifier.height(16.dp))
    Text(
      "服务器必须使用 HTTPS。调试版允许模拟器或本机回环地址使用 HTTP。",
      style = MaterialTheme.typography.bodySmall,
      color = Palette.Text3,
    )
  }
}





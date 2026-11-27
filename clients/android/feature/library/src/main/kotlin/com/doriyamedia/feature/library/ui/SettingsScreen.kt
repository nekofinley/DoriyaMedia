package com.doriyamedia.feature.library.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import com.doriyamedia.core.network.Device
import com.doriyamedia.feature.library.DevicesViewModel
import com.doriyamedia.feature.library.LibraryApi
import com.doriyamedia.feature.library.LoadState
import com.doriyamedia.feature.library.SettingsViewModel

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(
  api: LibraryApi,
  serverUrl: String,
  appVersion: String,
  onLogout: suspend () -> Unit,
  onReauth: () -> Unit,
  onChangeServer: () -> Unit = {},
  onExportDiagnostics: () -> Unit = {},
  onBack: () -> Unit,
) {
  val model: SettingsViewModel = viewModel {
    SettingsViewModel(api, onLogout)
  }
  val devicesModel: DevicesViewModel = viewModel { DevicesViewModel(api) }
  val user by model.user.collectAsState()
  val loggingOut by model.loggingOut.collectAsState()
  val devices by devicesModel.state.collectAsState()

  Scaffold(
    containerColor = Palette.Bg0,
    topBar = {
      TopAppBar(
        title = {
          Text("设置", style = MaterialTheme.typography.titleMedium, color = Palette.Text1)
        },
        navigationIcon = {
          Text(
            "返回",
            style = MaterialTheme.typography.labelMedium,
            color = Palette.Text2,
            modifier = Modifier
              .clickable(onClick = onBack)
              .padding(horizontal = 16.dp, vertical = 8.dp),
          )
        },
        colors = TopAppBarDefaults.topAppBarColors(containerColor = Palette.Bg0),
      )
    },
  ) { padding ->
    LazyColumn(
      modifier = Modifier.padding(padding).fillMaxSize(),
      contentPadding = PaddingValues(16.dp, 8.dp, 16.dp, 40.dp),
      verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
      item {
        SurfaceCard(modifier = Modifier.fillMaxWidth()) {
          Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text("账号", style = MaterialTheme.typography.bodySmall, color = Palette.Text3)
            when (val load = user) {
              LoadState.Idle, LoadState.Loading ->
                Text("读取中…", style = MaterialTheme.typography.bodyMedium, color = Palette.Text2)
              is LoadState.Failed ->
                Text(load.error.message, style = MaterialTheme.typography.bodyMedium, color = Palette.Danger)
              is LoadState.Ready ->
                Text(load.value.name, style = MaterialTheme.typography.titleMedium, color = Palette.Text1)
            }
          }
        }
      }
      item {
        SurfaceCard(modifier = Modifier.fillMaxWidth()) {
          Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text("服务器", style = MaterialTheme.typography.bodySmall, color = Palette.Text3)
            Text(
              serverUrl,
              style = MaterialTheme.typography.bodyMedium,
              color = Palette.Text1,
              maxLines = 2,
              overflow = TextOverflow.Ellipsis,
            )
            Text("客户端版本 $appVersion", style = MaterialTheme.typography.bodySmall, color = Palette.Text3)
          }
        }
      }
      item { SectionTitle("已登录设备") }
      when (val load = devices.load) {
        LoadState.Idle, LoadState.Loading -> item { LoadingBlock() }
        is LoadState.Failed -> item {
          ErrorBlock(load.error, devicesModel::load, onReauth)
        }
        is LoadState.Ready -> items(load.value, key = { it.id }) { device ->
          DeviceRow(
            device = device,
            onRevoke = { devicesModel.revoke(device.id) },
          )
        }
      }
      item {
        Text(
          "导出脱敏诊断",
          style = MaterialTheme.typography.titleMedium,
          color = Palette.Text1,
          modifier = Modifier
            .fillMaxWidth()
            .clip(androidx.compose.foundation.shape.RoundedCornerShape(12.dp))
            .background(Palette.Bg1)
            .clickable(onClick = onExportDiagnostics)
            .padding(16.dp),
        )
      }
      item {
        Text(
          "更换服务器",
          style = MaterialTheme.typography.titleMedium,
          color = Palette.Text1,
          modifier = Modifier
            .fillMaxWidth()
            .clip(androidx.compose.foundation.shape.RoundedCornerShape(12.dp))
            .background(Palette.Bg1)
            .clickable(onClick = onChangeServer)
            .padding(16.dp),
        )
      }
      item {
        Text(
          "退出登录",
          style = MaterialTheme.typography.titleMedium,
          color = if (loggingOut) Palette.Text3 else Palette.Danger,
          modifier = Modifier
            .fillMaxWidth()
            .clip(androidx.compose.foundation.shape.RoundedCornerShape(12.dp))
            .background(Palette.Bg1)
            .clickable(enabled = !loggingOut) { model.logout() }
            .padding(16.dp),
        )
      }
    }
  }
}

@Composable
private fun DeviceRow(device: Device, onRevoke: () -> Unit) {
  SurfaceCard(modifier = Modifier.fillMaxWidth()) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
      Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
      ) {
        Text(
          device.name,
          style = MaterialTheme.typography.titleMedium,
          color = Palette.Text1,
          modifier = Modifier.weight(1f),
          maxLines = 1,
          overflow = TextOverflow.Ellipsis,
        )
        if (device.revokedAt == null) {
          Text(
            "吊销",
            style = MaterialTheme.typography.labelMedium,
            color = Palette.Danger,
            modifier = Modifier
              .clickable(onClick = onRevoke)
              .padding(horizontal = 8.dp, vertical = 4.dp),
          )
        } else {
          Pill("已吊销")
        }
      }
      Text(
        listOfNotNull(
          device.platform,
          device.clientVersion.takeIf { it.isNotEmpty() },
          device.lastSeenAt?.take(10),
        ).joinToString(" · "),
        style = MaterialTheme.typography.bodySmall,
        color = Palette.Text3,
      )
    }
  }
}

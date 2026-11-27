package com.doriyamedia.feature.library.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.doriyamedia.feature.library.DeviceAuthUiState
import com.doriyamedia.feature.library.DeviceAuthViewModel
import com.doriyamedia.feature.library.UiError

/**
 * Approval screen. The short user code is displayed for manual entry; the
 * complete URL is opened in a Custom Tab and never copied into logs.
 */
@Composable
fun DeviceAuthScreen(
  model: DeviceAuthViewModel,
  serverUrl: String,
  notice: String? = null,
  onSuccess: () -> Unit,
  onCancel: () -> Unit,
) {
  val state by model.state.collectAsState()
  LaunchedEffect(state.phase) {
    if (state.phase == DeviceAuthUiState.Phase.SUCCESS) onSuccess()
  }
  if (state.phase == DeviceAuthUiState.Phase.SUCCESS) return
  Column(
    modifier = Modifier
      .fillMaxSize()
      .background(Palette.Bg0)
      .verticalScroll(rememberScrollState())
      .padding(24.dp),
    verticalArrangement = Arrangement.spacedBy(16.dp),
  ) {
    Spacer(Modifier.height(24.dp))
    Text("连接设备", style = MaterialTheme.typography.displaySmall, color = Palette.Text1)
    Text(
      "在浏览器中登录并确认设备。",
      style = MaterialTheme.typography.bodyMedium,
      color = Palette.Text2,
    )
    if (!notice.isNullOrBlank()) {
      androidx.compose.foundation.layout.Box(
        modifier = Modifier
          .fillMaxWidth()
          .clip(RoundedCornerShape(10.dp))
          .background(Palette.Bg1)
          .padding(12.dp),
      ) {
        Text(notice, style = MaterialTheme.typography.bodySmall, color = Palette.Warn)
      }
    }
    SurfaceCard(modifier = Modifier.fillMaxWidth()) {
      Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text("服务器", style = MaterialTheme.typography.bodySmall, color = Palette.Text3)
        Text(
          serverUrl,
          style = MaterialTheme.typography.bodyMedium,
          color = Palette.Text1,
        )
      }
    }
    when (state.phase) {
      DeviceAuthUiState.Phase.IDLE, DeviceAuthUiState.Phase.FAILED -> {
        val error = state.error
        if (error != null) {
          AuthError(error)
        }
        Button(
          onClick = model::start,
          enabled = true,
          colors = ButtonDefaults.buttonColors(
            containerColor = Palette.Brand,
            contentColor = Palette.BrandInk,
          ),
          modifier = Modifier.fillMaxWidth(),
        ) { Text(if (state.phase == DeviceAuthUiState.Phase.FAILED) "重新开始" else "开始授权") }
      }
      DeviceAuthUiState.Phase.STARTING -> {
        LoadingBlock()
        Text("正在创建授权…", style = MaterialTheme.typography.bodySmall, color = Palette.Text3)
      }
      DeviceAuthUiState.Phase.WAITING -> {
        Text("在浏览器中输入此代码", style = MaterialTheme.typography.bodySmall, color = Palette.Text3)
        Box(
          modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(Palette.Bg2)
            .padding(vertical = 18.dp),
          contentAlignment = Alignment.Center,
        ) {
          Text(
            text = state.userCode.orEmpty(),
            fontSize = 30.sp,
            fontWeight = FontWeight.SemiBold,
            fontFamily = FontFamily.Monospace,
            letterSpacing = 2.sp,
            color = Palette.Text1,
          )
        }
        Text(
          "已打开浏览器。若没有自动跳转，请点击下方按钮。",
          style = MaterialTheme.typography.bodySmall,
          color = Palette.Text3,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
          Button(
            onClick = model::openBrowserAgain,
            colors = ButtonDefaults.buttonColors(
              containerColor = Palette.Brand,
              contentColor = Palette.BrandInk,
            ),
          ) { Text("打开浏览器") }
          OutlinedButton(onClick = model::cancel) { Text("取消") }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
          androidx.compose.material3.CircularProgressIndicator(
            color = Palette.Brand,
            strokeWidth = 2.dp,
            modifier = Modifier.height(16.dp).padding(end = 8.dp),
          )
          Text("等待浏览器确认…", style = MaterialTheme.typography.bodySmall, color = Palette.Text2)
        }
      }
      DeviceAuthUiState.Phase.SUCCESS -> Unit
    }
    Text(
      "设备授权页会显示设备名称和平台。确认前请核对信息。",
      style = MaterialTheme.typography.bodySmall,
      color = Palette.Text3,
      textAlign = TextAlign.Start,
    )
    Spacer(Modifier.height(24.dp))
    Text(
      "返回",
      style = MaterialTheme.typography.labelMedium,
      color = Palette.Text2,
      modifier = Modifier.clickable(onClick = onCancel),
    )
  }
}

@Composable
private fun AuthError(error: UiError) {
  Box(
    modifier = Modifier
      .fillMaxWidth()
      .clip(RoundedCornerShape(10.dp))
      .background(Palette.Bg1)
      .padding(12.dp),
  ) {
    Text(error.message, style = MaterialTheme.typography.bodySmall, color = Palette.Danger)
  }
}

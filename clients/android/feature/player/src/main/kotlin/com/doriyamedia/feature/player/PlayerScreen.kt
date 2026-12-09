package com.doriyamedia.feature.player

import androidx.activity.compose.BackHandler
import androidx.annotation.OptIn
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.horizontalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.media3.common.util.UnstableApi
import androidx.media3.ui.AspectRatioFrameLayout
import androidx.media3.ui.PlayerView
import com.doriyamedia.core.network.PlaybackTransportKind
import com.doriyamedia.feature.library.ui.Palette

@OptIn(UnstableApi::class)
@Composable
fun PlayerScreen(
  model: PlayerViewModel,
  onBack: () -> Unit,
  onStop: () -> Unit,
  onReauth: () -> Unit,
  onEnterPictureInPicture: (() -> Boolean)? = null,
  pictureInPicture: Boolean = false,
) {
  val state by model.state.collectAsState()
  var dragging by remember { mutableStateOf(false) }
  var dragPosition by remember { mutableFloatStateOf(0f) }

  BackHandler(onBack = onBack)

  if (pictureInPicture) {
    Box(
      modifier = Modifier.fillMaxSize().background(Color.Black),
      contentAlignment = Alignment.Center,
    ) {
      PlayerSurface(model = model, modifier = Modifier.fillMaxSize())
    }
    return
  }

  Column(
    modifier = Modifier
      .fillMaxSize()
      .background(Palette.Bg0),
  ) {
    Row(
      modifier = Modifier
        .fillMaxWidth()
        .padding(horizontal = 12.dp, vertical = 10.dp),
      horizontalArrangement = Arrangement.spacedBy(12.dp),
      verticalAlignment = Alignment.CenterVertically,
    ) {
      Text(
        "返回",
        style = MaterialTheme.typography.labelMedium,
        color = Palette.Text2,
        modifier = Modifier.clickable(onClick = onBack).padding(4.dp),
      )
      Text(
        model.title.ifBlank { "正在播放" },
        style = MaterialTheme.typography.titleMedium,
        color = Palette.Text1,
        maxLines = 1,
        modifier = Modifier.weight(1f),
      )
      state.transport?.let { TransportBadge(it) }
      if (onEnterPictureInPicture != null) {
        Text(
          "画中画",
          style = MaterialTheme.typography.labelMedium,
          color = Palette.Text2,
          modifier = Modifier
            .clickable { onEnterPictureInPicture() }
            .padding(4.dp),
        )
      }
      Text(
        "停止",
        style = MaterialTheme.typography.labelMedium,
        color = Palette.Text2,
        modifier = Modifier.clickable(onClick = onStop).padding(4.dp),
      )
    }

    if (state.engineFallbackReason != null) {
      Text(
        "兼容内核未接入，当前使用 Media3。",
        style = MaterialTheme.typography.bodySmall,
        color = Palette.Warn,
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
      )
    }
    state.subtitleNotice?.let { notice ->
      Row(
        modifier =
          Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
      ) {
        Text(
          notice,
          style = MaterialTheme.typography.bodySmall,
          color = Palette.Warn,
          modifier = Modifier.weight(1f),
        )
        Text(
          "关闭",
          style = MaterialTheme.typography.labelMedium,
          color = Palette.Text2,
          modifier =
            Modifier
              .clickable { model.dismissSubtitleNotice() }
              .padding(8.dp),
        )
      }
    }

    Box(
      modifier = Modifier
        .fillMaxWidth()
        .aspectRatio(16f / 9f)
        .background(Color.Black),
      contentAlignment = Alignment.Center,
    ) {
      PlayerSurface(model = model, modifier = Modifier.fillMaxSize())
      if (state.phase == PlayerPhase.PREPARING || state.phase == PlayerPhase.BUFFERING) {
        CircularProgressIndicator(
          color = Palette.Brand,
          strokeWidth = 3.dp,
          modifier = Modifier.size(38.dp),
        )
      }
      if (state.phase != PlayerPhase.ERROR && state.phase != PlayerPhase.PREPARING) {
        Box(
          modifier = Modifier
            .size(54.dp)
            .clip(androidx.compose.foundation.shape.CircleShape)
            .background(Color.Black.copy(alpha = 0.55f))
            .clickable { model.togglePlayPause() },
          contentAlignment = Alignment.Center,
        ) {
          Text(
            if (state.playing) "Ⅱ" else "▶",
            style = MaterialTheme.typography.headlineSmall,
            color = Color.White,
          )
        }
      }
    }

    val duration = state.durationMs.coerceAtLeast(0)
    val sliderMax = if (duration > 0) duration.toFloat() else 1f
    val sliderValue = if (dragging) dragPosition else state.positionMs.coerceIn(0, duration).toFloat()
    Slider(
      value = sliderValue.coerceIn(0f, sliderMax),
      onValueChange = {
        dragging = true
        dragPosition = it
      },
      onValueChangeFinished = {
        model.seekTo(dragPosition.toLong())
        dragging = false
      },
      valueRange = 0f..sliderMax,
      enabled = duration > 0 && state.phase != PlayerPhase.ERROR,
      colors = SliderDefaults.colors(
        thumbColor = Palette.Brand,
        activeTrackColor = Palette.Brand,
        inactiveTrackColor = Palette.Bg3,
      ),
      modifier = Modifier.padding(horizontal = 12.dp),
    )
    Row(
      modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
      horizontalArrangement = Arrangement.SpaceBetween,
    ) {
      Text(formatTime(sliderValue.toLong()), style = MaterialTheme.typography.bodySmall, color = Palette.Text3)
      Text(formatTime(duration), style = MaterialTheme.typography.bodySmall, color = Palette.Text3)
    }

    if (state.audioTracks.size > 1) {
      TrackRow("音轨") {
        state.audioTracks.forEach { track ->
          FilterChip(
            selected = track.selected || state.selectedAudioTrack == track.id,
            onClick = { model.selectAudioTrack(track.id) },
            label = { Text(track.label) },
            colors = playerChipColors(),
          )
        }
      }
    }
    if (state.subtitleTracks.isNotEmpty()) {
      TrackRow("字幕") {
        FilterChip(
          selected = state.selectedSubtitle == null,
          onClick = { model.selectSubtitle(null) },
          label = { Text("关闭") },
          colors = playerChipColors(),
        )
        state.subtitleTracks.filter { it.selectable }.forEach { subtitle ->
          FilterChip(
            selected = state.selectedSubtitle == subtitle.id,
            onClick = { model.selectSubtitle(subtitle.id) },
            label = { Text(subtitle.label) },
            colors = playerChipColors(),
          )
        }
      }
    }

    if (state.errorCode != null && state.phase == PlayerPhase.ERROR) {
      Column(
        modifier = Modifier.fillMaxWidth().padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
      ) {
        Text(
          state.errorMessage ?: "播放失败。",
          style = MaterialTheme.typography.bodyMedium,
          color = Palette.Text2,
        )
        if (state.reauthRequired) {
          Button(
            onClick = onReauth,
            colors = ButtonDefaults.buttonColors(
              containerColor = Palette.Brand,
              contentColor = Palette.BrandInk,
            ),
          ) { Text("重新授权") }
        } else if (state.canRetry) {
          Button(
            onClick = model::retry,
            colors = ButtonDefaults.buttonColors(
              containerColor = Palette.Brand,
              contentColor = Palette.BrandInk,
            ),
          ) { Text("重试") }
        }
      }
    } else if (state.errorMessage != null && state.phase == PlayerPhase.PREPARING) {
      Text(
        state.errorMessage.orEmpty(),
        style = MaterialTheme.typography.bodySmall,
        color = Palette.Warn,
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
      )
    }

    Spacer(Modifier.height(16.dp))
    Text(
      "播放仅使用本次播放票据；媒体地址、请求头和授权信息不会显示或写入日志。",
      style = MaterialTheme.typography.bodySmall,
      color = Palette.Text3,
      modifier = Modifier.padding(horizontal = 16.dp),
    )
  }
}

@Composable
private fun PlayerSurface(model: PlayerViewModel, modifier: Modifier) {
  AndroidView(
    factory = { context ->
      PlayerView(context).apply {
        player = model.player
        useController = false
        resizeMode = AspectRatioFrameLayout.RESIZE_MODE_FIT
        setShowBuffering(PlayerView.SHOW_BUFFERING_NEVER)
      }
    },
    update = { it.player = model.player },
    modifier = modifier,
  )
}

@Composable
private fun TrackRow(title: String, content: @Composable () -> Unit) {
  Column(
    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
    verticalArrangement = Arrangement.spacedBy(4.dp),
  ) {
    Text(title, style = MaterialTheme.typography.labelMedium, color = Palette.Text3)
    Row(
      modifier = Modifier.horizontalScroll(rememberScrollState()),
      horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
      content()
    }
  }
}

@Composable
private fun playerChipColors() = FilterChipDefaults.filterChipColors(
  selectedContainerColor = Palette.Brand,
  selectedLabelColor = Palette.BrandInk,
  containerColor = Palette.Bg2,
  labelColor = Palette.Text2,
)

@Composable
private fun TransportBadge(kind: PlaybackTransportKind) {
  val label = when (kind) {
    PlaybackTransportKind.DIRECT_HTTP -> "直连"
    PlaybackTransportKind.SERVER_PROXY -> "代理"
    PlaybackTransportKind.SERVER_HLS -> "HLS"
    PlaybackTransportKind.DIRECT_DASH -> "双流合流"
  }
  Text(
    label,
    style = MaterialTheme.typography.labelMedium,
    color = Palette.Text3,
    modifier = Modifier
      .clip(androidx.compose.foundation.shape.RoundedCornerShape(999.dp))
      .background(Palette.Bg2)
      .padding(horizontal = 10.dp, vertical = 4.dp),
  )
}

internal fun formatTime(ms: Long): String {
  val total = (ms.coerceAtLeast(0) / 1000)
  val h = total / 3600
  val m = (total % 3600) / 60
  val s = total % 60
  return if (h > 0) "%d:%02d:%02d".format(h, m, s) else "%d:%02d".format(m, s)
}

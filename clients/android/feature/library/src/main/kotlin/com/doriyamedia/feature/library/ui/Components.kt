package com.doriyamedia.feature.library.ui

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.doriyamedia.core.network.Item
import com.doriyamedia.feature.library.LibraryApi
import com.doriyamedia.feature.library.UiAction
import com.doriyamedia.feature.library.UiError

@Composable
fun PosterCard(
  item: Item,
  api: LibraryApi,
  onClick: () -> Unit,
  modifier: Modifier = Modifier,
) {
  Column(
    modifier = modifier
      .clip(RoundedCornerShape(10.dp))
      .clickable(onClick = onClick),
  ) {
    ArtworkImage(
      itemId = item.id,
      kind = "poster",
      api = api,
      modifier = Modifier
        .fillMaxWidth()
        .aspectRatio(2f / 3f)
        .clip(RoundedCornerShape(10.dp))
        .background(Palette.Bg2)
        .border(1.dp, Palette.Line1, RoundedCornerShape(10.dp)),
    )
    Text(
      text = item.name,
      style = MaterialTheme.typography.bodySmall,
      color = Palette.Text1,
      maxLines = 1,
      overflow = TextOverflow.Ellipsis,
      modifier = Modifier.padding(top = 6.dp, start = 2.dp, end = 2.dp),
    )
    val subtitle = listOfNotNull(
      item.year?.toString(),
      item.episode?.let { "E$it" },
    ).joinToString(" · ")
    if (subtitle.isNotEmpty()) {
      Text(
        text = subtitle,
        style = MaterialTheme.typography.bodySmall,
        color = Palette.Text3,
        maxLines = 1,
        modifier = Modifier.padding(start = 2.dp, end = 2.dp, bottom = 2.dp),
      )
    }
  }
}

@Composable
fun ArtworkImage(
  itemId: Long,
  kind: String,
  api: LibraryApi,
  modifier: Modifier = Modifier,
) {
  val bitmap by produceState<androidx.compose.ui.graphics.ImageBitmap?>(null, itemId, kind) {
    value = runCatching {
      val bytes = api.artwork(itemId, kind)
      BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
    }.getOrNull()
  }
  if (bitmap != null) {
    Image(
      bitmap = bitmap!!,
      contentDescription = null,
      contentScale = ContentScale.Crop,
      modifier = modifier,
    )
  } else {
    Box(modifier = modifier, contentAlignment = Alignment.Center) {
      Text(
        text = "D",
        style = MaterialTheme.typography.headlineSmall,
        color = Palette.Brand.copy(alpha = 0.35f),
      )
    }
  }
}

@Composable
fun SectionTitle(text: String, modifier: Modifier = Modifier) {
  Text(
    text = text,
    style = MaterialTheme.typography.titleMedium,
    color = Palette.Text1,
    modifier = modifier,
  )
}

@Composable
fun LoadingBlock(modifier: Modifier = Modifier) {
  Box(modifier = modifier.fillMaxWidth().padding(32.dp), contentAlignment = Alignment.Center) {
    CircularProgressIndicator(color = Palette.Brand, strokeWidth = 2.dp, modifier = Modifier.size(28.dp))
  }
}

@Composable
fun ErrorBlock(
  error: UiError,
  onRetry: () -> Unit,
  onReauth: () -> Unit,
  modifier: Modifier = Modifier,
) {
  Column(
    modifier = modifier
      .fillMaxWidth()
      .padding(24.dp),
    horizontalAlignment = Alignment.CenterHorizontally,
    verticalArrangement = Arrangement.spacedBy(12.dp),
  ) {
    Text(
      text = error.message,
      style = MaterialTheme.typography.bodyMedium,
      color = Palette.Text2,
    )
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
      when (error.action) {
        UiAction.REAUTH -> Button(
          onClick = onReauth,
          colors = ButtonDefaults.buttonColors(
            containerColor = Palette.Brand,
            contentColor = Palette.BrandInk,
          ),
        ) { Text("重新授权") }
        UiAction.UPGRADE -> OutlinedButton(onClick = onRetry) { Text("重新检查") }
        UiAction.DISMISS -> Unit
        UiAction.RETRY -> Button(
          onClick = onRetry,
          colors = ButtonDefaults.buttonColors(
            containerColor = Palette.Brand,
            contentColor = Palette.BrandInk,
          ),
        ) { Text("重试") }
      }
    }
  }
}

@Composable
fun Pill(text: String) {
  Box(
    modifier = Modifier
      .clip(RoundedCornerShape(999.dp))
      .background(Palette.Bg3)
      .padding(horizontal = 10.dp, vertical = 4.dp),
  ) {
    Text(text = text, style = MaterialTheme.typography.labelMedium, color = Palette.Text2)
  }
}

@Composable
fun SurfaceCard(
  modifier: Modifier = Modifier,
  content: @Composable () -> Unit,
) {
  Box(
    modifier = modifier
      .clip(RoundedCornerShape(14.dp))
      .background(Palette.Bg1)
      .border(1.dp, Palette.Line1, RoundedCornerShape(14.dp))
      .padding(16.dp),
  ) {
    content()
  }
}

@Composable
fun CenteredMessage(text: String, hint: String? = null) {
  Column(
    modifier = Modifier.fillMaxSize().padding(32.dp),
    horizontalAlignment = Alignment.CenterHorizontally,
    verticalArrangement = Arrangement.Center,
  ) {
    Text(text = text, style = MaterialTheme.typography.titleMedium, color = Palette.Text1)
    if (hint != null) {
      Text(
        text = hint,
        style = MaterialTheme.typography.bodySmall,
        color = Palette.Text3,
        modifier = Modifier.padding(top = 8.dp),
      )
    }
  }
}

package com.doriyamedia.feature.library.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import com.doriyamedia.core.network.ContinueWatching
import com.doriyamedia.core.network.Item
import com.doriyamedia.core.network.ItemDetail
import com.doriyamedia.core.network.Library
import com.doriyamedia.core.network.MediaFile
import com.doriyamedia.feature.library.BrowseViewModel
import com.doriyamedia.feature.library.DetailViewModel
import com.doriyamedia.feature.library.HomeViewModel
import com.doriyamedia.feature.library.LibrariesViewModel
import com.doriyamedia.feature.library.LibraryApi
import com.doriyamedia.feature.library.LoadState
import com.doriyamedia.feature.library.UiAction
import com.doriyamedia.feature.library.UiError

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeScreen(
  api: LibraryApi,
  onOpenItem: (Long) -> Unit,
  onPlay: (fileId: Long, itemId: Long, title: String) -> Unit,
  onOpenLibrary: (Library) -> Unit,
  onReauth: () -> Unit,
  onOpenSettings: () -> Unit,
  onOpenLibraries: () -> Unit = {},
) {
  val model: HomeViewModel = viewModel { HomeViewModel(api) }
  val state by model.state.collectAsState()
  LaunchedEffect(model, api) { model.refresh() }
  Scaffold(
    containerColor = Palette.Bg0,
    topBar = {
      TopAppBar(
        title = {
          Column {
            Text("Doriya", style = MaterialTheme.typography.headlineSmall, color = Palette.Text1)
            Text(
              "媒体库",
              style = MaterialTheme.typography.bodySmall,
              color = Palette.Text3,
            )
          }
        },
        actions = {
          Text(
            "浏览",
            style = MaterialTheme.typography.labelMedium,
            color = Palette.Text2,
            modifier = Modifier
              .clickable(onClick = onOpenLibraries)
              .padding(horizontal = 12.dp, vertical = 8.dp),
          )
          Text(
            "设置",
            style = MaterialTheme.typography.labelMedium,
            color = Palette.Text2,
            modifier = Modifier
              .clickable(onClick = onOpenSettings)
              .padding(horizontal = 16.dp, vertical = 8.dp),
          )
        },
        colors = TopAppBarDefaults.topAppBarColors(containerColor = Palette.Bg0),
      )
    },
  ) { padding ->
    when (val load = state.load) {
      LoadState.Idle, LoadState.Loading -> LoadingBlock(Modifier.padding(padding))
      is LoadState.Failed -> ErrorBlock(load.error, model::refresh, onReauth, Modifier.padding(padding))
      is LoadState.Ready -> {
        val home = load.value
        LazyColumn(
          modifier = Modifier.padding(padding).fillMaxSize(),
          contentPadding = PaddingValues(bottom = 40.dp),
          verticalArrangement = Arrangement.spacedBy(20.dp),
        ) {
          if (home.continueWatching.isNotEmpty()) {
            item {
              Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                SectionTitle("继续观看", Modifier.padding(horizontal = 16.dp))
                LazyRow(
                  contentPadding = PaddingValues(horizontal = 16.dp),
                  horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                  items(home.continueWatching, key = { "${it.item.id}:${it.fileId}" }) { row ->
                    ContinueCard(
                      row,
                      api,
                      onClick = { onPlay(row.fileId, row.item.id, row.item.name) },
                    )
                  }
                }
              }
            }
          }
          if (home.libraries.isNotEmpty()) {
            item {
              Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                SectionTitle("我的媒体库", Modifier.padding(horizontal = 16.dp))
                Row(
                  modifier = Modifier.padding(horizontal = 16.dp).fillMaxWidth(),
                  horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                  home.libraries.take(2).forEach { library ->
                    SurfaceCard(
                      modifier = Modifier.weight(1f).clickable { onOpenLibrary(library) },
                    ) {
                      Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(
                          library.name,
                          style = MaterialTheme.typography.titleMedium,
                          color = Palette.Text1,
                          maxLines = 1,
                          overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                          if (library.type == "series") "${home.showTotal} 部剧集" else "${home.movieTotal} 部电影",
                          style = MaterialTheme.typography.bodySmall,
                          color = Palette.Text3,
                        )
                      }
                    }
                  }
                }
              }
            }
          }
          if (home.recentMovies.isNotEmpty()) {
            item {
              Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                SectionTitle("最近添加的电影", Modifier.padding(horizontal = 16.dp))
                LazyRow(
                  contentPadding = PaddingValues(horizontal = 16.dp),
                  horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                  items(home.recentMovies, key = { it.id }) { item ->
                    PosterCard(
                      item = item,
                      api = api,
                      onClick = { onOpenItem(item.id) },
                      modifier = Modifier.width(132.dp),
                    )
                  }
                }
              }
            }
          }
          if (home.recentShows.isNotEmpty()) {
            item {
              Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                SectionTitle("最近添加的剧集", Modifier.padding(horizontal = 16.dp))
                LazyRow(
                  contentPadding = PaddingValues(horizontal = 16.dp),
                  horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                  items(home.recentShows, key = { it.id }) { item ->
                    PosterCard(
                      item = item,
                      api = api,
                      onClick = { onOpenItem(item.id) },
                      modifier = Modifier.width(132.dp),
                    )
                  }
                }
              }
            }
          }
          if (home.continueWatching.isEmpty() &&
            home.recentMovies.isEmpty() &&
            home.recentShows.isEmpty()
          ) {
            item { CenteredMessage("媒体库还是空的", "在网页端添加媒体源并扫描后，这里会出现内容。") }
          }
        }
      }
    }
  }
}

@Composable
private fun ContinueCard(row: ContinueWatching, api: LibraryApi, onClick: () -> Unit) {
  Column(
    modifier = Modifier
      .width(220.dp)
      .clip(RoundedCornerShape(10.dp))
      .clickable(onClick = onClick),
    verticalArrangement = Arrangement.spacedBy(6.dp),
  ) {
    ArtworkImage(
      itemId = row.item.id,
      kind = "still",
      api = api,
      modifier = Modifier
        .fillMaxWidth()
        .aspectRatio(16f / 9f)
        .clip(RoundedCornerShape(10.dp))
        .background(Palette.Bg2),
    )
    LinearProgressIndicator(
      progress = { (row.percent / 100.0).toFloat().coerceIn(0f, 1f) },
      color = Palette.Brand,
      trackColor = Palette.Bg3,
      modifier = Modifier.fillMaxWidth().height(3.dp).clip(RoundedCornerShape(2.dp)),
    )
    Text(
      row.item.name,
      style = MaterialTheme.typography.bodySmall,
      color = Palette.Text1,
      maxLines = 1,
      overflow = TextOverflow.Ellipsis,
    )
  }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LibrariesScreen(
  api: LibraryApi,
  onOpenLibrary: (Library) -> Unit,
  onReauth: () -> Unit,
  onBack: () -> Unit,
) {
  val model: LibrariesViewModel = viewModel { LibrariesViewModel(api) }
  val state by model.state.collectAsState()
  LaunchedEffect(model, api) { model.refresh() }
  Scaffold(
    containerColor = Palette.Bg0,
    topBar = { ScreenBar("浏览", onBack) },
  ) { padding ->
    when (val load = state.load) {
      LoadState.Idle, LoadState.Loading -> LoadingBlock(Modifier.padding(padding))
      is LoadState.Failed -> ErrorBlock(load.error, model::refresh, onReauth, Modifier.padding(padding))
      is LoadState.Ready -> {
        if (load.value.isEmpty()) {
          CenteredMessage("没有可见的媒体库")
        } else {
          LazyColumn(
            modifier = Modifier.padding(padding).fillMaxSize(),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
          ) {
            items(load.value, key = { it.id }) { library ->
              SurfaceCard(modifier = Modifier.fillMaxWidth().clickable { onOpenLibrary(library) }) {
                Row(
                  modifier = Modifier.fillMaxWidth(),
                  horizontalArrangement = Arrangement.SpaceBetween,
                  verticalAlignment = Alignment.CenterVertically,
                ) {
                  Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(library.name, style = MaterialTheme.typography.titleMedium, color = Palette.Text1)
                    Text(
                      if (library.type == "series") "剧集" else "电影",
                      style = MaterialTheme.typography.bodySmall,
                      color = Palette.Text3,
                    )
                  }
                  Pill("打开")
                }
              }
            }
          }
        }
      }
    }
  }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BrowseScreen(
  api: LibraryApi,
  library: Library,
  onOpenItem: (Long) -> Unit,
  onReauth: () -> Unit,
  onBack: () -> Unit,
) {
  val model: BrowseViewModel = viewModel(key = "browse-${library.id}") {
    BrowseViewModel(api, library.id)
  }
  val state by model.state.collectAsState()
  var query by remember { mutableStateOf(state.query) }
  LaunchedEffect(model, api) { model.refresh() }
  Scaffold(
    containerColor = Palette.Bg0,
    topBar = { ScreenBar(library.name, onBack) },
  ) { padding ->
    Column(modifier = Modifier.padding(padding).fillMaxSize()) {
      OutlinedTextField(
        value = query,
        onValueChange = {
          query = it
          model.setQuery(it)
        },
        placeholder = { Text("搜索", color = Palette.Text3) },
        singleLine = true,
        colors = OutlinedTextFieldDefaults.colors(
          focusedBorderColor = Palette.Brand,
          unfocusedBorderColor = Palette.Line2,
          focusedTextColor = Palette.Text1,
          unfocusedTextColor = Palette.Text1,
        ),
        modifier = Modifier
          .padding(horizontal = 16.dp, vertical = 8.dp)
          .fillMaxWidth(),
      )
      Row(
        modifier = Modifier.padding(horizontal = 16.dp).fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
      ) {
        FilterChip(
          selected = state.type == null,
          onClick = { model.setType(null) },
          label = { Text("全部") },
          colors = chipColors(),
        )
        FilterChip(
          selected = state.type == "movie",
          onClick = { model.setType("movie") },
          label = { Text("电影") },
          colors = chipColors(),
        )
        FilterChip(
          selected = state.type == "show",
          onClick = { model.setType("show") },
          label = { Text("剧集") },
          colors = chipColors(),
        )
        Text(
          "搜索",
          style = MaterialTheme.typography.labelMedium,
          color = Palette.Brand,
          modifier = Modifier
            .clickable { model.load() }
            .padding(horizontal = 8.dp, vertical = 12.dp),
        )
      }
      when (val load = state.load) {
        LoadState.Idle, LoadState.Loading -> LoadingBlock()
        is LoadState.Failed -> ErrorBlock(load.error, model::refresh, onReauth)
        is LoadState.Ready -> {
          if (load.value.items.isEmpty()) {
            CenteredMessage("没有匹配的内容")
          } else {
            LazyColumn(
              contentPadding = PaddingValues(16.dp, 4.dp, 16.dp, 40.dp),
              verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
              items(load.value.items, key = { it.id }) { item ->
                ItemRow(item, api) { onOpenItem(item.id) }
              }
            }
          }
        }
      }
    }
  }
}

@Composable
private fun ItemRow(item: Item, api: LibraryApi, onClick: () -> Unit) {
  Row(
    modifier = Modifier
      .fillMaxWidth()
      .clip(RoundedCornerShape(10.dp))
      .clickable(onClick = onClick)
      .padding(vertical = 4.dp),
    horizontalArrangement = Arrangement.spacedBy(12.dp),
  ) {
    ArtworkImage(
      itemId = item.id,
      kind = "poster",
      api = api,
      modifier = Modifier
        .width(64.dp)
        .aspectRatio(2f / 3f)
        .clip(RoundedCornerShape(8.dp))
        .background(Palette.Bg2),
    )
    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
      Text(
        item.name,
        style = MaterialTheme.typography.titleMedium,
        color = Palette.Text1,
        maxLines = 2,
        overflow = TextOverflow.Ellipsis,
      )
      Text(
        listOfNotNull(
          item.year?.toString(),
          item.episode?.let { "第 $it 集" },
          item.rating?.let { "★ %.1f".format(it) },
        ).joinToString(" · "),
        style = MaterialTheme.typography.bodySmall,
        color = Palette.Text3,
      )
      if (!item.overview.isNullOrBlank()) {
        Text(
          item.overview.orEmpty(),
          style = MaterialTheme.typography.bodySmall,
          color = Palette.Text2,
          maxLines = 2,
          overflow = TextOverflow.Ellipsis,
        )
      }
    }
  }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DetailScreen(
  api: LibraryApi,
  itemId: Long,
  onOpenItem: (Long) -> Unit,
  onPlay: (fileId: Long, title: String, itemId: Long) -> Unit,
  onReauth: () -> Unit,
  onBack: () -> Unit,
) {
  val model: DetailViewModel = viewModel(key = "detail-$itemId") {
    DetailViewModel(api, itemId)
  }
  val state by model.state.collectAsState()
  LaunchedEffect(model, api) { model.refresh() }
  Scaffold(
    containerColor = Palette.Bg0,
    topBar = { ScreenBar("详情", onBack) },
  ) { padding ->
    when (val load = state.load) {
      LoadState.Idle, LoadState.Loading -> LoadingBlock(Modifier.padding(padding))
      is LoadState.Failed -> ErrorBlock(load.error, model::refresh, onReauth, Modifier.padding(padding))
      is LoadState.Ready -> DetailContent(
        detail = load.value,
        progressPercent = state.progress?.let {
          if (it.duration > 0) (it.position / it.duration) * 100 else null
        },
        api = api,
        onOpenItem = onOpenItem,
        onPlay = onPlay,
        modifier = Modifier.padding(padding),
      )
    }
  }
}

@Composable
private fun DetailContent(
  detail: ItemDetail,
  progressPercent: Double?,
  api: LibraryApi,
  onOpenItem: (Long) -> Unit,
  onPlay: (fileId: Long, title: String, itemId: Long) -> Unit,
  modifier: Modifier = Modifier,
) {
  val item = detail.item
  LazyColumn(
    modifier = modifier.fillMaxSize(),
    contentPadding = PaddingValues(bottom = 40.dp),
    verticalArrangement = Arrangement.spacedBy(16.dp),
  ) {
    item {
      Box(modifier = Modifier.fillMaxWidth().height(240.dp)) {
        ArtworkImage(
          itemId = item.id,
          kind = "backdrop",
          api = api,
          modifier = Modifier.fillMaxSize(),
        )
        Box(
          modifier = Modifier
            .fillMaxSize()
            .background(
              androidx.compose.ui.graphics.Brush.verticalGradient(
                listOf(
                  androidx.compose.ui.graphics.Color.Transparent,
                  Palette.Bg0,
                ),
              ),
            ),
        )
      }
    }
    item {
      Column(
        modifier = Modifier.padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
      ) {
        Text(item.name, style = MaterialTheme.typography.displaySmall, color = Palette.Text1)
        Text(
          listOfNotNull(
            item.originalTitle?.takeIf { it != item.name },
            item.year?.toString(),
            item.rating?.let { "★ %.1f".format(it) },
            detail.library?.name,
          ).joinToString(" · "),
          style = MaterialTheme.typography.bodySmall,
          color = Palette.Text3,
        )
        if (progressPercent != null && progressPercent > 1) {
          LinearProgressIndicator(
            progress = { (progressPercent / 100.0).toFloat().coerceIn(0f, 1f) },
            color = Palette.Brand,
            trackColor = Palette.Bg3,
            modifier = Modifier.fillMaxWidth().height(3.dp).clip(RoundedCornerShape(2.dp)),
          )
          Text(
            "已观看 %.0f%%".format(progressPercent),
            style = MaterialTheme.typography.bodySmall,
            color = Palette.Text3,
          )
        }
        if (!item.overview.isNullOrBlank()) {
          Text(item.overview.orEmpty(), style = MaterialTheme.typography.bodyMedium, color = Palette.Text2)
        }
        val genres = parseGenres(item.genres)
        if (genres.isNotEmpty()) {
          Text(genres.joinToString(" · "), style = MaterialTheme.typography.bodySmall, color = Palette.Text3)
        }
      }
    }
    if (detail.files.isNotEmpty()) {
      item {
        Column(
          modifier = Modifier.padding(horizontal = 16.dp),
          verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
          SectionTitle("文件")
          detail.files.forEach { file ->
            MediaFileRow(file) {
              onPlay(
                file.id,
                file.label.ifEmpty { item.name },
                item.id,
              )
            }
          }
        }
      }
    }
    if (detail.seasons.isNotEmpty()) {
      item {
        Column(
          modifier = Modifier.padding(horizontal = 16.dp),
          verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
          SectionTitle("季")
          detail.seasons.forEach { season ->
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
              Text(
                season.item.name,
                style = MaterialTheme.typography.titleMedium,
                color = Palette.Text1,
                modifier = Modifier
                  .clickable { onOpenItem(season.item.id) }
                  .padding(vertical = 4.dp),
              )
              season.episodes.forEach { episode ->
                val episodeFileId = detail.episodes
                  .firstOrNull { it.item.id == episode.id }
                  ?.fileId
                EpisodeRow(
                  item = episode,
                  api = api,
                  onClick = { onOpenItem(episode.id) },
                  onPlay = episodeFileId?.let { fileId ->
                    { onPlay(fileId, episode.name, episode.id) }
                  },
                )
              }
            }
          }
        }
      }
    }
    if (detail.episodes.isNotEmpty()) {
      item {
        Column(
          modifier = Modifier.padding(horizontal = 16.dp),
          verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
          SectionTitle("剧集")
          detail.episodes.forEach { episode ->
            EpisodeRow(
              item = episode.item,
              api = api,
              onClick = { onOpenItem(episode.item.id) },
              onPlay = episode.fileId?.let { fileId ->
                { onPlay(fileId, episode.item.name, episode.item.id) }
              },
            )
          }
        }
      }
    }
  }
}

@Composable
private fun EpisodeRow(
  item: Item,
  api: LibraryApi,
  onClick: () -> Unit,
  onPlay: (() -> Unit)? = null,
) {
  Row(
    modifier = Modifier
      .fillMaxWidth()
      .clip(RoundedCornerShape(8.dp))
      .clickable(onClick = onClick)
      .padding(vertical = 6.dp),
    horizontalArrangement = Arrangement.spacedBy(12.dp),
    verticalAlignment = Alignment.CenterVertically,
  ) {
    Text(
      item.episode?.toString() ?: "·",
      style = MaterialTheme.typography.titleMedium,
      color = Palette.Text3,
      modifier = Modifier.width(28.dp),
    )
    Column(modifier = Modifier.weight(1f)) {
      Text(
        item.name,
        style = MaterialTheme.typography.bodyMedium,
        color = Palette.Text1,
        maxLines = 2,
        overflow = TextOverflow.Ellipsis,
      )
      if (!item.airDate.isNullOrBlank()) {
        Text(item.airDate.orEmpty(), style = MaterialTheme.typography.bodySmall, color = Palette.Text3)
      }
    }
    if (onPlay != null) {
      Text(
        "播放",
        style = MaterialTheme.typography.labelMedium,
        color = Palette.Brand,
        modifier = Modifier
          .clickable(onClick = onPlay)
          .padding(horizontal = 8.dp, vertical = 6.dp),
      )
    }
  }
}

@Composable
private fun MediaFileRow(file: MediaFile, onPlay: () -> Unit) {
  SurfaceCard(
    modifier = Modifier.fillMaxWidth().clickable(onClick = onPlay),
  ) {
    Row(
      horizontalArrangement = Arrangement.spacedBy(12.dp),
      verticalAlignment = Alignment.CenterVertically,
    ) {
      Column(
        modifier = Modifier.weight(1f),
        verticalArrangement = Arrangement.spacedBy(4.dp),
      ) {
        Text(
          file.label.ifEmpty { "文件 #${file.id}" },
          style = MaterialTheme.typography.bodyMedium,
          color = Palette.Text1,
          maxLines = 2,
          overflow = TextOverflow.Ellipsis,
        )
        val facts = buildList {
          add(formatSize(file.size))
          file.durationSeconds?.let { add(formatDuration(it)) }
          file.width?.let { width -> file.height?.let { height -> add("${width}×$height") } }
          file.videoCodec?.let(::add)
          if (file.audioCodecs.isNotEmpty()) add(file.audioCodecs.joinToString("/"))
          if (file.subtitleLanguages.isNotEmpty()) add("字幕 ${file.subtitleLanguages.joinToString("/")}")
        }
        Text(
          facts.joinToString(" · "),
          style = MaterialTheme.typography.bodySmall,
          color = Palette.Text3,
        )
      }
      Text("播放", style = MaterialTheme.typography.labelMedium, color = Palette.Brand)
    }
  }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ScreenBar(title: String, onBack: () -> Unit) {
  TopAppBar(
    title = {
      Text(
        title,
        style = MaterialTheme.typography.titleMedium,
        color = Palette.Text1,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
      )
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
}

@Composable
private fun chipColors() = FilterChipDefaults.filterChipColors(
  selectedContainerColor = Palette.Brand,
  selectedLabelColor = Palette.BrandInk,
  containerColor = Palette.Bg2,
  labelColor = Palette.Text2,
)

internal fun parseGenres(raw: String?): List<String> {
  if (raw.isNullOrBlank()) return emptyList()
  return runCatching {
    com.google.gson.JsonParser.parseString(raw).asJsonArray.mapNotNull { element ->
      element.asString?.takeIf { it.isNotBlank() }
    }
      .take(6)
  }.getOrElse { emptyList() }
}

internal fun formatSize(bytes: Long): String = when {
  bytes >= 1_000_000_000 -> "%.1f GB".format(bytes / 1_000_000_000.0)
  bytes >= 1_000_000 -> "%.0f MB".format(bytes / 1_000_000.0)
  else -> "%.0f KB".format(bytes / 1_000.0)
}

internal fun formatDuration(seconds: Double): String {
  val total = seconds.toLong()
  val h = total / 3600
  val m = (total % 3600) / 60
  return if (h > 0) "%d:%02d:%02d".format(h, m, total % 60) else "%d:%02d".format(m, total % 60)
}

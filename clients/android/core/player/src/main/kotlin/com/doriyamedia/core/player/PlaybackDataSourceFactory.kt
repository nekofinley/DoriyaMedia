package com.doriyamedia.core.player

import android.content.Context
import android.net.Uri
import androidx.annotation.OptIn
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.HttpDataSource
import androidx.media3.datasource.TransferListener
import androidx.media3.datasource.okhttp.OkHttpDataSource
import java.io.IOException
import okhttp3.OkHttpClient

/**
 * Builds all player I/O from a validated stream. Every nested URI (HLS
 * playlist, segment, subtitle, key) passes through [HttpsOnlyDataSource], so a
 * remote manifest cannot pivot the player to file/content/udp/data.
 */
@OptIn(UnstableApi::class)
class PlaybackDataSourceFactory(
  private val context: Context,
  private val httpClientFactory:
    (StreamSpec, com.doriyamedia.core.network.PlaybackTransportKind) -> OkHttpClient =
    { stream, kind -> PlaybackHttpClientFactory.create(stream, kind) },
) {
  fun createHttp(stream: StreamSpec, kind: com.doriyamedia.core.network.PlaybackTransportKind): HttpDataSource.Factory {
    val headers = PlaybackHeaders.sanitize(stream.headers)
    return OkHttpDataSource.Factory(httpClientFactory(stream, kind))
      .setDefaultRequestProperties(headers)
  }

  fun create(
    stream: StreamSpec,
    kind: com.doriyamedia.core.network.PlaybackTransportKind,
  ): DataSource.Factory =
    HttpsOnlyDataSourceFactory(
      androidx.media3.datasource.DefaultDataSource.Factory(
        context,
        createHttp(stream, kind),
      ),
    )

  private class HttpsOnlyDataSourceFactory(
    private val delegate: DataSource.Factory,
  ) : DataSource.Factory {
    override fun createDataSource(): DataSource =
      HttpsOnlyDataSource(delegate.createDataSource())
  }

  private class HttpsOnlyDataSource(
    private val delegate: DataSource,
  ) : DataSource {
    override fun addTransferListener(transferListener: TransferListener) {
      delegate.addTransferListener(transferListener)
    }

    override fun open(dataSpec: DataSpec): Long {
      val uri = dataSpec.uri
      if (
        !uri.scheme.equals("https", ignoreCase = true) ||
          uri.userInfo != null
      ) {
        throw IOException(UNSUPPORTED_SOURCE)
      }
      return delegate.open(dataSpec)
    }

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int =
      delegate.read(buffer, offset, length)

    override fun getUri(): Uri? = delegate.uri

    override fun getResponseHeaders(): Map<String, List<String>> =
      delegate.responseHeaders

    override fun close() {
      delegate.close()
    }
  }

  private companion object {
    const val UNSUPPORTED_SOURCE = "Playback data source requires HTTPS"
  }
}

/**
 * Extracts an HTTP response status from a playback failure without depending
 * on exception messages, which may contain a URL or source response fragment.
 */
object PlaybackErrorInspector {
  fun httpStatusCode(error: Throwable?): Int? {
    var current = error
    val seen = HashSet<Throwable>()
    while (current != null && seen.add(current)) {
      when (current) {
        is HttpDataSource.InvalidResponseCodeException -> {
          if (current.responseCode in 100..599) {
            return current.responseCode
          }
        }
        is HttpDataSource.HttpDataSourceException -> {
          // Generic HttpDataSourceException carries no status; walk its cause.
        }
        else -> Unit
      }
      current = current.cause
    }
    return null
  }

  fun failingUrl(error: Throwable?): String? {
    var current = error
    val seen = HashSet<Throwable>()
    while (current != null && seen.add(current)) {
      if (current is HttpDataSource.HttpDataSourceException) {
        return current.dataSpec.uri.toString()
      }
      current = current.cause
    }
    return null
  }

  fun isSubtitleParserFailure(error: Throwable?): Boolean {
    var current = error
    val seen = HashSet<Throwable>()
    while (current != null && seen.add(current)) {
      if (
        current.stackTrace.any {
          it.className == "androidx.media3.extractor.text.SubtitleExtractor"
        } ||
        current.message?.contains("SubtitleParser failed") == true
      ) {
        return true
      }
      current = current.cause
    }
    return false
  }
}

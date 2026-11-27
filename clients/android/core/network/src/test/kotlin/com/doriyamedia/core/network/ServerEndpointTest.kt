package com.doriyamedia.core.network

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class ServerEndpointTest {
  @Test
  fun acceptsHttpsAndNormalizesTrailingSlash() {
    val endpoint = ServerEndpoint.parse("https://media.example:8443/base/", allowDevHttp = false)
    assertEquals("https://media.example:8443/base", endpoint.display)
    assertEquals("https://media.example:8443/base/api/v1/meta", endpoint.url("/api/v1/meta").toString())
  }

  @Test
  fun rejectsCredentialsQueryAndFragment() {
    listOf(
      "https://user:pass@media.example",
      "https://user@media.example",
      "https://media.example/?x=1",
      "https://media.example/#frag",
    ).forEach {
      assertThrows(ApiException::class.java) { ServerEndpoint.parse(it, allowDevHttp = false) }
    }
  }

  @Test
  fun rejectsPlainHttpUnlessLoopbackDevIsAllowed() {
    assertThrows(ApiException::class.java) {
      ServerEndpoint.parse("http://media.example", allowDevHttp = false)
    }
    val local = ServerEndpoint.parse("http://10.0.2.2:8080", allowDevHttp = true)
    assertEquals("http://10.0.2.2:8080", local.display)
    assertThrows(ApiException::class.java) {
      ServerEndpoint.parse("http://192.168.1.10:8080", allowDevHttp = true)
    }
  }

  @Test
  fun rejectsControlCharactersAndRelativePaths() {
    assertThrows(ApiException::class.java) { ServerEndpoint.parse("https://a.example/\n", false) }
    assertThrows(ApiException::class.java) { ServerEndpoint.parse("media.example", false) }
  }
}

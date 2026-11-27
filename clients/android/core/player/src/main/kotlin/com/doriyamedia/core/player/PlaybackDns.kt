package com.doriyamedia.core.player

import java.net.InetAddress
import java.net.UnknownHostException
import okhttp3.Dns

/**
 * The direct-http mode must not be usable as a private-network oracle. Domain
 * results are checked in full; a mixed public/private answer is rejected.
 */
object PlaybackDns {
  fun publicOnly(delegate: Dns = Dns.SYSTEM): Dns =
    object : Dns {
      override fun lookup(hostname: String): List<InetAddress> {
        val addresses = delegate.lookup(hostname)
        if (addresses.isEmpty() || addresses.any { !isPublicAddress(it) }) {
          throw UnknownHostException("Playback host is not publicly routable")
        }
        return addresses
      }
    }

  fun requirePublicLiteral(host: String) {
    val withoutBrackets = host.removePrefix("[").removeSuffix("]")
    val isIpLiteral =
      withoutBrackets.contains(':') ||
        withoutBrackets.all { it.isDigit() || it == '.' }
    if (!isIpLiteral) {
      return
    }
    val literal =
      try {
        InetAddress.getByName(withoutBrackets)
      } catch (_: UnknownHostException) {
        return
      }
    if (!isPublicAddress(literal)) {
      throw PlaybackUrlException("Playback target must use a public IP address")
    }
  }

  fun isPublicAddress(address: InetAddress): Boolean {
    if (
      address.isAnyLocalAddress ||
        address.isLoopbackAddress ||
        address.isLinkLocalAddress ||
        address.isSiteLocalAddress ||
        address.isMulticastAddress
    ) {
      return false
    }

    val bytes = address.address
    return when (bytes.size) {
      4 -> isPublicIpv4(bytes)
      16 ->
        IPV6_PUBLIC_ALLOCATIONS.any { it.matches(bytes) } &&
          IPV6_SPECIAL_EXCLUSIONS.none { it.matches(bytes) }
      else -> false
    }
  }

  private fun isPublicIpv4(bytes: ByteArray): Boolean {
    val first = bytes[0].toInt() and 0xFF
    val second = bytes[1].toInt() and 0xFF
    val third = bytes[2].toInt() and 0xFF
    return first !in intArrayOf(0, 10, 127) &&
      first < 224 &&
      !(first == 100 && second in 64..127) &&
      !(first == 169 && second == 254) &&
      !(first == 172 && second in 16..31) &&
      !(first == 192 && second == 0 && third in intArrayOf(0, 2)) &&
      !(first == 192 && second == 88 && third == 99) &&
      !(first == 192 && second == 168) &&
      !(first == 198 && second in intArrayOf(18, 19)) &&
      !(first == 198 && second == 51 && third == 100) &&
      !(first == 203 && second == 0 && third == 113)
  }

  private fun prefix(network: String, prefixLength: Int): Ipv6Prefix {
    require(prefixLength in 0..128)
    val bytes = InetAddress.getByName(network).address
    require(bytes.size == 16)
    return Ipv6Prefix(bytes, prefixLength)
  }

  private val IPV6_PUBLIC_ALLOCATIONS =
    listOf(
      prefix("2001:200::", 23),
      prefix("2001:400::", 23),
      prefix("2001:600::", 23),
      prefix("2001:800::", 22),
      prefix("2001:c00::", 23),
      prefix("2001:e00::", 23),
      prefix("2001:1200::", 23),
      prefix("2001:1400::", 22),
      prefix("2001:1800::", 23),
      prefix("2001:1a00::", 23),
      prefix("2001:1c00::", 22),
      prefix("2001:2000::", 19),
      prefix("2001:4000::", 23),
      prefix("2001:4200::", 23),
      prefix("2001:4400::", 23),
      prefix("2001:4600::", 23),
      prefix("2001:4800::", 23),
      prefix("2001:4a00::", 23),
      prefix("2001:4c00::", 23),
      prefix("2001:5000::", 20),
      prefix("2001:8000::", 19),
      prefix("2001:a000::", 20),
      prefix("2001:b000::", 20),
      prefix("2003::", 18),
      prefix("2400::", 12),
      prefix("2410::", 12),
      prefix("2600::", 12),
      prefix("2610::", 23),
      prefix("2620::", 23),
      prefix("2630::", 12),
      prefix("2800::", 12),
      prefix("2a00::", 12),
      prefix("2a10::", 12),
      prefix("2c00::", 12),
    )

  private val IPV6_SPECIAL_EXCLUSIONS =
    listOf(
      prefix("2001:db8::", 32),
    )

  private class Ipv6Prefix(
    private val network: ByteArray,
    private val prefixLength: Int,
  ) {
    fun matches(address: ByteArray): Boolean {
      val fullBytes = prefixLength / 8
      for (index in 0 until fullBytes) {
        if (address[index] != network[index]) {
          return false
        }
      }
      val remainingBits = prefixLength % 8
      if (remainingBits == 0) {
        return true
      }
      val mask = 0xFF shl (8 - remainingBits)
      return (address[fullBytes].toInt() and mask) ==
        (network[fullBytes].toInt() and mask)
    }
  }
}

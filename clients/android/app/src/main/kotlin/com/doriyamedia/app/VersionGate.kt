package com.doriyamedia.app

/**
 * Compares dotted numeric versions. A non-numeric segment compares as 0 and
 * any pre-release suffix is ignored: the server only needs a monotonic floor.
 */
object VersionGate {
  fun isBelow(current: String, minimum: String): Boolean =
    compare(current, minimum) < 0

  fun compare(a: String, b: String): Int {
    val left = numericParts(a)
    val right = numericParts(b)
    val size = maxOf(left.size, right.size)
    for (index in 0 until size) {
      val l = left.getOrElse(index) { 0 }
      val r = right.getOrElse(index) { 0 }
      if (l != r) return l.compareTo(r)
    }
    return 0
  }

  private fun numericParts(value: String): List<Int> {
    val core = value.trim().removePrefix("v").substringBefore('-').substringBefore('+')
    if (core.isEmpty()) return emptyList()
    return core.split('.').map { part ->
      part.takeWhile { it.isDigit() }.toIntOrNull() ?: 0
    }
  }
}

package tech.mehran.moonporter.link

const val DEFAULT_PORT = 47620

/** A PC to send to: an IPv4 address or host name and a UDP port. */
data class PcAddress(val host: String, val port: Int)

/** Parses `host` or `host:port`; returns null for anything else. The port defaults to 47620. */
fun parseAddress(text: String): PcAddress? {
  val trimmed = text.trim()
  if (trimmed.isEmpty()) return null
  val parts = trimmed.split(':')
  if (parts.size > 2 || parts[0].isEmpty() || parts[0].any { it.isWhitespace() }) return null
  val port = if (parts.size == 2) parts[1].toIntOrNull() else DEFAULT_PORT
  return if (port != null && port in 1..65535) PcAddress(parts[0], port) else null
}

/** Parses a pairing code of exactly six digits. */
fun parseCode(text: String): Long? =
  if (text.length == 6 && text.all { it in '0'..'9' }) text.toLong() else null

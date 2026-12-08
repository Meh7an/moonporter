package tech.mehran.moonporter.wire

import java.nio.BufferUnderflowException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction

/**
 * Wire format v0 of the MoonPorter phone link. The Rust receiver in `spikes/phone-link` implements
 * the same format; both sides run the same test vectors (`spikes/phone-link/vectors/wire-v0.txt`).
 *
 * Every packet is one UDP datagram, little-endian, with a 12-byte header:
 * `magic "MP" (2) | version (1) | kind (1) | session u32 | seq u32`.
 *
 * Bodies, by kind:
 * - 1 Hello (phone to PC): `code u32 | name_len u8 | name utf-8` (name at most 32 bytes).
 * - 2 Welcome (PC to phone): `accepted u8` (0 or 1); the header session is the one the PC assigned.
 * - 3 Samples (phone to PC): `sent_ns u64 | count u8 | count x sample`, count at most 50. A sample is
 *   `sensor u8 | timestamp_ns u64 | x f32 | y f32 | z f32` (21 bytes). Sensor 0 is the accelerometer
 *   in m/s^2 with gravity, sensor 1 the gyroscope in rad/s, both in the Android device frame.
 *   Timestamps and `sent_ns` are the phone's elapsed-realtime clock in nanoseconds.
 * - 4 Ping (PC to phone): `id u32 | pc_ns u64`.
 * - 5 Pong (phone to PC): `id u32 | pc_ns u64 (echoed) | phone_ns u64`.
 * - 6 Bye (either way): no body.
 *
 * The session is 0 until the PC assigns one in Welcome. Seq counts per sender and wraps.
 */
const val WIRE_VERSION = 0
const val HEADER_LEN = 12
const val SAMPLE_LEN = 21
const val MAX_SAMPLES_PER_PACKET = 50
const val MAX_NAME_BYTES = 32

private const val MAGIC_0: Byte = 0x4D
private const val MAGIC_1: Byte = 0x50
private const val U32_MASK = 0xFFFF_FFFFL

enum class Sensor(val id: Int) {
  Accelerometer(0),
  Gyroscope(1);

  companion object {
    fun fromId(id: Int): Sensor? = entries.firstOrNull { it.id == id }
  }
}

data class Sample(val sensor: Sensor, val timestampNs: Long, val x: Float, val y: Float, val z: Float)

sealed interface Body {
  data class Hello(val code: Long, val name: String) : Body

  data class Welcome(val accepted: Boolean) : Body

  data class Samples(val sentNs: Long, val samples: List<Sample>) : Body

  data class Ping(val id: Long, val pcNs: Long) : Body

  data class Pong(val id: Long, val pcNs: Long, val phoneNs: Long) : Body

  data object Bye : Body
}

/** u32 values are held in a Long between 0 and 2^32 - 1. */
data class Packet(val session: Long, val seq: Long, val body: Body)

/** The reasons a datagram is rejected; the names match the error column of the test vectors. */
enum class WireError(val vectorName: String) {
  Truncated("truncated"),
  BadMagic("bad_magic"),
  BadVersion("bad_version"),
  UnknownKind("unknown_kind"),
  TrailingBytes("trailing_bytes"),
  BadCount("bad_count"),
  BadSensor("bad_sensor"),
  BadName("bad_name"),
  BadFlag("bad_flag"),
}

class WireException(val error: WireError) : Exception(error.vectorName)

private const val KIND_HELLO = 1
private const val KIND_WELCOME = 2
private const val KIND_SAMPLES = 3
private const val KIND_PING = 4
private const val KIND_PONG = 5
private const val KIND_BYE = 6

private fun ByteBuffer.putU32(value: Long) {
  putInt(value.toInt())
}

private fun ByteBuffer.getU32(): Long = getInt().toLong() and U32_MASK

/** Encodes [packet] into one datagram payload. */
fun encode(packet: Packet): ByteArray {
  val body = packet.body
  val buffer = ByteBuffer.allocate(HEADER_LEN + bodyLen(body)).order(ByteOrder.LITTLE_ENDIAN)
  buffer.put(MAGIC_0).put(MAGIC_1).put(WIRE_VERSION.toByte()).put(kindOf(body).toByte())
  buffer.putU32(packet.session)
  buffer.putU32(packet.seq)
  when (body) {
    is Body.Hello -> {
      val name = body.name.toByteArray(Charsets.UTF_8)
      require(name.size <= MAX_NAME_BYTES) { "name longer than $MAX_NAME_BYTES bytes" }
      buffer.putU32(body.code)
      buffer.put(name.size.toByte())
      buffer.put(name)
    }
    is Body.Welcome -> buffer.put(if (body.accepted) 1 else 0)
    is Body.Samples -> {
      require(body.samples.size <= MAX_SAMPLES_PER_PACKET) { "too many samples" }
      buffer.putLong(body.sentNs)
      buffer.put(body.samples.size.toByte())
      for (sample in body.samples) {
        buffer.put(sample.sensor.id.toByte())
        buffer.putLong(sample.timestampNs)
        buffer.putFloat(sample.x)
        buffer.putFloat(sample.y)
        buffer.putFloat(sample.z)
      }
    }
    is Body.Ping -> {
      buffer.putU32(body.id)
      buffer.putLong(body.pcNs)
    }
    is Body.Pong -> {
      buffer.putU32(body.id)
      buffer.putLong(body.pcNs)
      buffer.putLong(body.phoneNs)
    }
    Body.Bye -> Unit
  }
  return buffer.array()
}

private fun kindOf(body: Body): Int =
  when (body) {
    is Body.Hello -> KIND_HELLO
    is Body.Welcome -> KIND_WELCOME
    is Body.Samples -> KIND_SAMPLES
    is Body.Ping -> KIND_PING
    is Body.Pong -> KIND_PONG
    Body.Bye -> KIND_BYE
  }

private fun bodyLen(body: Body): Int =
  when (body) {
    is Body.Hello -> 4 + 1 + body.name.toByteArray(Charsets.UTF_8).size
    is Body.Welcome -> 1
    is Body.Samples -> 8 + 1 + body.samples.size * SAMPLE_LEN
    is Body.Ping -> 12
    is Body.Pong -> 20
    Body.Bye -> 0
  }

/**
 * Decodes one datagram payload.
 *
 * @throws WireException when the datagram is not a valid v0 packet.
 */
fun decode(bytes: ByteArray, length: Int = bytes.size): Packet {
  if (length < HEADER_LEN) throw WireException(WireError.Truncated)
  val buffer = ByteBuffer.wrap(bytes, 0, length).order(ByteOrder.LITTLE_ENDIAN)
  try {
    if (buffer.get() != MAGIC_0 || buffer.get() != MAGIC_1) throw WireException(WireError.BadMagic)
    if (buffer.get().toInt() != WIRE_VERSION) throw WireException(WireError.BadVersion)
    val kind = buffer.get().toInt()
    val session = buffer.getU32()
    val seq = buffer.getU32()
    val body =
      when (kind) {
        KIND_HELLO -> decodeHello(buffer)
        KIND_WELCOME -> decodeWelcome(buffer)
        KIND_SAMPLES -> decodeSamples(buffer)
        KIND_PING -> Body.Ping(buffer.getU32(), buffer.getLong())
        KIND_PONG -> Body.Pong(buffer.getU32(), buffer.getLong(), buffer.getLong())
        KIND_BYE -> Body.Bye
        else -> throw WireException(WireError.UnknownKind)
      }
    if (buffer.hasRemaining()) throw WireException(WireError.TrailingBytes)
    return Packet(session, seq, body)
  } catch (_: BufferUnderflowException) {
    throw WireException(WireError.Truncated)
  }
}

private fun decodeHello(buffer: ByteBuffer): Body.Hello {
  val code = buffer.getU32()
  val nameLen = buffer.get().toInt() and 0xFF
  if (nameLen > MAX_NAME_BYTES) throw WireException(WireError.BadName)
  val raw = ByteArray(nameLen)
  buffer.get(raw)
  val decoder =
    Charsets.UTF_8.newDecoder()
      .onMalformedInput(CodingErrorAction.REPORT)
      .onUnmappableCharacter(CodingErrorAction.REPORT)
  val name =
    try {
      decoder.decode(ByteBuffer.wrap(raw)).toString()
    } catch (_: CharacterCodingException) {
      throw WireException(WireError.BadName)
    }
  return Body.Hello(code, name)
}

private fun decodeWelcome(buffer: ByteBuffer): Body.Welcome =
  when (buffer.get().toInt()) {
    0 -> Body.Welcome(false)
    1 -> Body.Welcome(true)
    else -> throw WireException(WireError.BadFlag)
  }

private fun decodeSamples(buffer: ByteBuffer): Body.Samples {
  val sentNs = buffer.getLong()
  val count = buffer.get().toInt() and 0xFF
  if (count > MAX_SAMPLES_PER_PACKET) throw WireException(WireError.BadCount)
  val samples = ArrayList<Sample>(count)
  repeat(count) {
    val sensor = Sensor.fromId(buffer.get().toInt() and 0xFF) ?: throw WireException(WireError.BadSensor)
    samples += Sample(sensor, buffer.getLong(), buffer.getFloat(), buffer.getFloat(), buffer.getFloat())
  }
  return Body.Samples(sentNs, samples)
}

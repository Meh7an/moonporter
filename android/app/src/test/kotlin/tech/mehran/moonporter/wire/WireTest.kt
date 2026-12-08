package tech.mehran.moonporter.wire

import java.io.File
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

/** Runs the same vectors as the Rust tests (`spikes/phone-link/src/wire.rs`). */
class WireTest {
  // Gradle runs unit tests with the module folder (android/app) as the working directory.
  private val vectorFile = File("../../spikes/phone-link/vectors/wire-v0.txt")

  private fun vectorLines(): List<List<String>> =
    vectorFile
      .readLines()
      .map(String::trim)
      .filter { it.isNotEmpty() && !it.startsWith("#") }
      .map { line -> line.split('|').map(String::trim) }

  private fun hexToBytes(text: String): ByteArray {
    val digits = text.filter { !it.isWhitespace() }
    return ByteArray(digits.length / 2) { digits.substring(2 * it, 2 * it + 2).toInt(16).toByte() }
  }

  private fun expected(name: String): Packet =
    when (name) {
      "hello" -> Packet(0, 1, Body.Hello(123_456, "Test"))
      "welcome_accepted" -> Packet(0xA1B2C3D4L, 7, Body.Welcome(true))
      "welcome_rejected" -> Packet(0, 0, Body.Welcome(false))
      "samples" ->
        Packet(
          0xA1B2C3D4L,
          0x00010203,
          Body.Samples(
            1_000_000_000,
            listOf(
              Sample(Sensor.Accelerometer, 999_000_000, 0f, 0f, 9.5f),
              Sample(Sensor.Gyroscope, 999_500_000, 1.5f, -2f, 0.25f),
            ),
          ),
        )
      "samples_empty" -> Packet(1, 0, Body.Samples(0, emptyList()))
      "ping" -> Packet(0xA1B2C3D4L, 8, Body.Ping(5, 2_000_000_000))
      "pong" -> Packet(0xA1B2C3D4L, 9, Body.Pong(5, 2_000_000_000, 5_000_000_000))
      "bye" -> Packet(0xA1B2C3D4L, 10, Body.Bye)
      else -> error("vector $name has no expected packet in the test")
    }

  @Test
  fun validVectors_decodeAndEncodeToTheExpectedPackets() {
    var checked = 0
    for (fields in vectorLines().filter { it[0] == "ok" }) {
      val bytes = hexToBytes(fields[2])
      val packet = expected(fields[1])
      assertEquals("decode ${fields[1]}", packet, decode(bytes))
      assertArrayEquals("encode ${fields[1]}", bytes, encode(packet))
      checked++
    }
    assertEquals(8, checked)
  }

  @Test
  fun invalidVectors_areRejectedWithTheNamedError() {
    var checked = 0
    for (fields in vectorLines().filter { it[0] == "err" }) {
      val error = assertThrows(WireException::class.java) { decode(hexToBytes(fields[3])) }
      assertEquals("vector ${fields[2]}", fields[1], error.error.vectorName)
      checked++
    }
    assertEquals(12, checked)
  }

  @Test
  fun encode_nameOverTheLimit_throws() {
    val packet = Packet(0, 0, Body.Hello(1, "x".repeat(MAX_NAME_BYTES + 1)))
    assertThrows(IllegalArgumentException::class.java) { encode(packet) }
  }

  @Test
  fun encode_fullSamplesPacket_roundTripsWithinOneMtu() {
    val samples = List(MAX_SAMPLES_PER_PACKET) { Sample(Sensor.Accelerometer, 42, 1f, 2f, 3f) }
    val packet = Packet(9, 0xFFFFFFFFL, Body.Samples(7, samples))
    val bytes = encode(packet)
    assertEquals(HEADER_LEN + 9 + MAX_SAMPLES_PER_PACKET * SAMPLE_LEN, bytes.size)
    assertEquals(packet, decode(bytes))
  }
}

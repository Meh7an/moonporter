package tech.mehran.moonporter.link

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import tech.mehran.moonporter.wire.Sample
import tech.mehran.moonporter.wire.Sensor

class LinkLogicTest {
  private fun sample(timestampNs: Long) = Sample(Sensor.Gyroscope, timestampNs, 0f, 0f, 0f)

  @Test
  fun parseAddress_hostOnly_usesTheDefaultPort() {
    assertEquals(PcAddress("192.168.1.100", 47620), parseAddress(" 192.168.1.100 "))
  }

  @Test
  fun parseAddress_hostAndPort_readsThePort() {
    assertEquals(PcAddress("10.0.0.2", 5000), parseAddress("10.0.0.2:5000"))
  }

  @Test
  fun parseAddress_invalidInput_returnsNull() {
    for (text in listOf("", "   ", ":5000", "a:b:c", "10.0.0.2:0", "10.0.0.2:70000", "10.0.0.2:x", "a b")) {
      assertNull(text, parseAddress(text))
    }
  }

  @Test
  fun parseCode_sixDigitsOnly() {
    assertEquals(123L, parseCode("000123"))
    assertNull(parseCode("12345"))
    assertNull(parseCode("1234567"))
    assertNull(parseCode("12a456"))
  }

  @Test
  fun batcher_fullBatch_isReleasedAtTheSampleLimit() {
    val batcher = SampleBatcher(maxSamples = 3, maxAgeNs = 1_000_000_000)
    assertNull(batcher.add(sample(1), 0))
    assertNull(batcher.add(sample(2), 1))
    assertEquals(listOf(sample(1), sample(2), sample(3)), batcher.add(sample(3), 2))
    assertNull(batcher.add(sample(4), 3))
  }

  @Test
  fun batcher_oldBatch_isReleasedAtTheAgeLimit() {
    val batcher = SampleBatcher(maxSamples = 10, maxAgeNs = 8_000_000)
    assertNull(batcher.add(sample(1), 0))
    assertNull(batcher.add(sample(2), 7_999_999))
    assertEquals(listOf(sample(1), sample(2), sample(3)), batcher.add(sample(3), 8_000_000))
  }

  @Test
  fun batcher_drain_returnsWhatIsPendingAndEmptiesIt() {
    val batcher = SampleBatcher(maxSamples = 10, maxAgeNs = 1_000_000_000)
    batcher.add(sample(1), 0)
    assertNotNull(batcher.drain())
    assertEquals(emptyList<Sample>(), batcher.drain())
  }
}

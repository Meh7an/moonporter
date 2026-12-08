package tech.mehran.moonporter.ui.main

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import tech.mehran.moonporter.link.LinkState

class MainScreenViewModelTest {
  private fun stateWith(address: String, code: String) =
    MainScreenUiState(Form(address, code, lowLatencyWifi = true), LinkState(), sensorInfo = "")

  @Test
  fun canConnect_validAddressAndCode_isTrue() {
    assertTrue(stateWith("192.168.1.100", "123456").canConnect)
  }

  @Test
  fun canConnect_missingOrMalformedInput_isFalse() {
    assertFalse(stateWith("", "123456").canConnect)
    assertFalse(stateWith("192.168.1.100", "").canConnect)
    assertFalse(stateWith("192.168.1.100", "12345").canConnect)
  }
}

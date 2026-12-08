package tech.mehran.moonporter.ui.main

import androidx.activity.ComponentActivity
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import tech.mehran.moonporter.link.LinkState

/** UI test for the stateless [MainScreen]. */
class MainScreenTest {

  @get:Rule val composeTestRule = createAndroidComposeRule<ComponentActivity>()

  @Before
  fun setup() {
    composeTestRule.setContent {
      MainScreen(
        state = MainScreenUiState(Form("192.168.1.100", "123456", true), LinkState(), "sensors"),
        onAddress = {},
        onCode = {},
        onLowLatencyWifi = {},
        onConnect = {},
        onDisconnect = {},
      )
    }
  }

  @Test
  fun connectButton_exists() {
    composeTestRule.onNodeWithText("Connect").assertExists()
  }
}

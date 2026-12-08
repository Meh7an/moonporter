package tech.mehran.moonporter.ui.main

import android.app.Application
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CenterAlignedTopAppBar
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import tech.mehran.moonporter.R
import tech.mehran.moonporter.link.LinkState
import tech.mehran.moonporter.link.Phase
import tech.mehran.moonporter.ui.theme.MoonPorterTheme

@Composable
fun MainScreen(modifier: Modifier = Modifier) {
  val application = LocalContext.current.applicationContext as Application
  val viewModel: MainScreenViewModel = viewModel { MainScreenViewModel(application) }
  val uiState by viewModel.uiState.collectAsStateWithLifecycle()
  KeepScreenOn()
  MainScreen(
    state = uiState,
    onAddress = viewModel::setAddress,
    onCode = viewModel::setCode,
    onLowLatencyWifi = viewModel::setLowLatencyWifi,
    onConnect = viewModel::connect,
    onDisconnect = viewModel::disconnect,
    modifier = modifier,
  )
}

@Composable
private fun KeepScreenOn() {
  val view = LocalView.current
  DisposableEffect(view) {
    view.keepScreenOn = true
    onDispose { view.keepScreenOn = false }
  }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun MainScreen(
  state: MainScreenUiState,
  onAddress: (String) -> Unit,
  onCode: (String) -> Unit,
  onLowLatencyWifi: (Boolean) -> Unit,
  onConnect: () -> Unit,
  onDisconnect: () -> Unit,
  modifier: Modifier = Modifier,
) {
  val active = state.link.phase == Phase.Connecting || state.link.phase == Phase.Streaming
  Scaffold(
    modifier = modifier,
    topBar = {
      CenterAlignedTopAppBar(
        title = { Text(stringResource(R.string.app_name)) },
        colors =
          TopAppBarDefaults.topAppBarColors(
            containerColor = MaterialTheme.colorScheme.primaryContainer,
            titleContentColor = MaterialTheme.colorScheme.primary,
          ),
      )
    },
  ) { innerPadding ->
    Column(
      modifier = Modifier.padding(innerPadding).padding(16.dp).verticalScroll(rememberScrollState()),
      verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
      OutlinedTextField(
        value = state.form.address,
        onValueChange = onAddress,
        label = { Text("PC address (IP or IP:port)") },
        singleLine = true,
        enabled = !active,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
        modifier = Modifier.fillMaxWidth(),
      )
      OutlinedTextField(
        value = state.form.code,
        onValueChange = onCode,
        label = { Text("Pairing code (6 digits)") },
        singleLine = true,
        enabled = !active,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
        modifier = Modifier.fillMaxWidth(),
      )
      Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Switch(checked = state.form.lowLatencyWifi, onCheckedChange = onLowLatencyWifi, enabled = !active)
        Text("Low-latency Wi-Fi lock")
      }
      if (active) {
        Button(onClick = onDisconnect, modifier = Modifier.fillMaxWidth()) { Text("Disconnect") }
      } else {
        Button(onClick = onConnect, enabled = state.canConnect, modifier = Modifier.fillMaxWidth()) {
          Text("Connect")
        }
      }
      StatusText(state.link)
      Text(state.sensorInfo, style = MaterialTheme.typography.bodySmall)
    }
  }
}

@Composable
private fun StatusText(link: LinkState) {
  Text(
    text =
      buildString {
        appendLine("${link.phase}: ${link.message}")
        appendLine("Packets sent: ${link.packetsSent}, samples sent: ${link.samplesSent}")
        append("Accelerometer %.0f Hz, gyroscope %.0f Hz".format(link.accelerometerHz, link.gyroscopeHz))
      },
    style = MaterialTheme.typography.bodyLarge,
  )
}

@Preview(showBackground = true, showSystemUi = true)
@Composable
fun MainScreenPreview() {
  MoonPorterTheme {
    MainScreen(
      state =
        MainScreenUiState(
          form = Form("192.168.1.100", "123456", true),
          link = LinkState(Phase.Streaming, "Streaming to 192.168.1.100", 1200, 11800, 498f, 502f),
          sensorInfo = "accelerometer: example, up to 500 Hz",
        ),
      onAddress = {},
      onCode = {},
      onLowLatencyWifi = {},
      onConnect = {},
      onDisconnect = {},
    )
  }
}

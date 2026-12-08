package tech.mehran.moonporter.ui.main

import android.app.Application
import android.content.Context
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import tech.mehran.moonporter.link.LinkState
import tech.mehran.moonporter.link.PhoneLink
import tech.mehran.moonporter.link.parseAddress
import tech.mehran.moonporter.link.parseCode

private const val PREFS = "phone-link"
private const val KEY_ADDRESS = "address"
private const val KEY_CODE = "code"
private const val KEY_LOW_LATENCY = "lowLatency"
private const val CODE_LENGTH = 6

/** What the user typed, kept between runs so every recording take does not need retyping. */
data class Form(val address: String, val code: String, val lowLatencyWifi: Boolean)

data class MainScreenUiState(val form: Form, val link: LinkState, val sensorInfo: String) {
  val canConnect: Boolean
    get() = parseAddress(form.address) != null && parseCode(form.code) != null
}

class MainScreenViewModel(application: Application) : AndroidViewModel(application) {
  private val prefs = application.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
  private val link = PhoneLink(application)
  private val form =
    MutableStateFlow(
      Form(
        address = prefs.getString(KEY_ADDRESS, "").orEmpty(),
        code = prefs.getString(KEY_CODE, "").orEmpty(),
        lowLatencyWifi = prefs.getBoolean(KEY_LOW_LATENCY, true),
      )
    )

  val uiState: StateFlow<MainScreenUiState> =
    combine(form, link.state) { form, state -> MainScreenUiState(form, state, link.sensorInfo) }
      .stateIn(
        viewModelScope,
        SharingStarted.WhileSubscribed(5000),
        MainScreenUiState(form.value, link.state.value, link.sensorInfo),
      )

  fun setAddress(text: String) = form.update { it.copy(address = text) }

  fun setCode(text: String) =
    form.update { it.copy(code = text.filter(Char::isDigit).take(CODE_LENGTH)) }

  fun setLowLatencyWifi(enabled: Boolean) = form.update { it.copy(lowLatencyWifi = enabled) }

  fun connect() {
    val current = form.value
    val address = parseAddress(current.address) ?: return
    val code = parseCode(current.code) ?: return
    prefs
      .edit()
      .putString(KEY_ADDRESS, current.address)
      .putString(KEY_CODE, current.code)
      .putBoolean(KEY_LOW_LATENCY, current.lowLatencyWifi)
      .apply()
    link.start(address, code, current.lowLatencyWifi)
  }

  fun disconnect() = link.stop()

  override fun onCleared() = link.stop()
}

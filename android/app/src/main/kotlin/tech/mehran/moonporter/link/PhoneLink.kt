package tech.mehran.moonporter.link

import android.content.Context
import android.hardware.Sensor as AndroidSensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import java.io.IOException
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.PortUnreachableException
import java.net.SocketTimeoutException
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import tech.mehran.moonporter.wire.Body
import tech.mehran.moonporter.wire.MAX_NAME_BYTES
import tech.mehran.moonporter.wire.Packet
import tech.mehran.moonporter.wire.Sample
import tech.mehran.moonporter.wire.Sensor
import tech.mehran.moonporter.wire.WireException
import tech.mehran.moonporter.wire.decode
import tech.mehran.moonporter.wire.encode

enum class Phase {
  Idle,
  Connecting,
  Streaming,
  Failed,
}

data class LinkState(
  val phase: Phase = Phase.Idle,
  val message: String = "",
  val packetsSent: Long = 0,
  val samplesSent: Long = 0,
  val accelerometerHz: Float = 0f,
  val gyroscopeHz: Float = 0f,
)

private const val RECEIVE_TIMEOUT_MS = 50
private const val PAIR_TIMEOUT_MS = 15_000L
private const val HELLO_EVERY_MS = 500L
private const val RATE_WINDOW_MS = 1000L
private const val STOP_JOIN_MS = 500L
private const val BATCH_SAMPLES = 10
private const val BATCH_MAX_AGE_NS = 8_000_000L
private const val U32_MASK = 0xFFFF_FFFFL

/**
 * Pairs with the PC and streams accelerometer and gyroscope samples over UDP (spike version).
 *
 * One worker thread owns the socket and answers the PC's pings; a second thread receives sensor
 * events and sends them in batches.
 */
class PhoneLink(context: Context) {
  private val appContext = context.applicationContext
  private val sensorManager = appContext.getSystemService(SensorManager::class.java)
  private val mutableState = MutableStateFlow(LinkState())
  private var worker: Thread? = null

  @Volatile private var stopRequested = false

  val state: StateFlow<LinkState> = mutableState.asStateFlow()

  /** What the phone reports about its two sensors, for the screen and the findings. */
  val sensorInfo: String = describeSensors()

  fun start(address: PcAddress, code: Long, lowLatencyWifi: Boolean) {
    stop()
    stopRequested = false
    mutableState.value = LinkState(Phase.Connecting, "Contacting ${address.host}:${address.port}")
    worker = Thread({ runSession(address, code, lowLatencyWifi) }, "phone-link").also { it.start() }
  }

  fun stop() {
    stopRequested = true
    worker?.join(STOP_JOIN_MS)
    worker = null
  }

  private fun describeSensors(): String =
    listOf(AndroidSensor.TYPE_ACCELEROMETER to "accelerometer", AndroidSensor.TYPE_GYROSCOPE to "gyroscope")
      .joinToString("\n") { (type, label) ->
        val sensor = sensorManager.getDefaultSensor(type)
        if (sensor == null) {
          "$label: missing"
        } else {
          val maxHz = if (sensor.minDelay > 0) 1_000_000 / sensor.minDelay else 0
          "$label: ${sensor.name}, up to $maxHz Hz, range ${sensor.maximumRange}, ${sensor.resolution} resolution"
        }
      }

  private fun fail(message: String) {
    mutableState.update { it.copy(phase = Phase.Failed, message = message) }
  }

  private fun runSession(address: PcAddress, code: Long, lowLatencyWifi: Boolean) {
    var connection: Connection? = null
    var wifiLock: WifiManager.WifiLock? = null
    var streaming: Streaming? = null
    try {
      val socket = DatagramSocket()
      socket.soTimeout = RECEIVE_TIMEOUT_MS
      socket.connect(InetAddress.getByName(address.host), address.port)
      connection = Connection(socket)
      if (lowLatencyWifi) wifiLock = acquireWifiLock()
      if (pair(connection, code)) {
        streaming = Streaming(connection).also { it.start() }
        mutableState.update { it.copy(phase = Phase.Streaming, message = "Streaming to ${address.host}") }
        serve(connection, streaming)
      }
    } catch (error: IOException) {
      fail(error.message ?: error.javaClass.simpleName)
    } catch (error: SecurityException) {
      fail(error.message ?: "permission denied")
    } finally {
      streaming?.stop()
      runCatching { connection?.send(Body.Bye) }
      connection?.socket?.close()
      wifiLock?.release()
      mutableState.update { if (it.phase == Phase.Failed) it else LinkState() }
    }
  }

  private fun acquireWifiLock(): WifiManager.WifiLock {
    val manager = appContext.getSystemService(WifiManager::class.java)
    val mode =
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        WifiManager.WIFI_MODE_FULL_LOW_LATENCY
      } else {
        @Suppress("DEPRECATION") WifiManager.WIFI_MODE_FULL_HIGH_PERF
      }
    return manager.createWifiLock(mode, "moonporter-phone-link").apply {
      setReferenceCounted(false)
      acquire()
    }
  }

  /** Sends Hello until the PC welcomes this phone; returns true when paired. */
  private fun pair(connection: Connection, code: Long): Boolean {
    val deadline = SystemClock.elapsedRealtime() + PAIR_TIMEOUT_MS
    var nextHello = 0L
    val buffer = ByteArray(2048)
    while (!stopRequested && SystemClock.elapsedRealtime() < deadline) {
      val now = SystemClock.elapsedRealtime()
      if (now >= nextHello) {
        try {
          connection.send(Body.Hello(code, deviceName()))
        } catch (_: PortUnreachableException) {
          // The PC is not listening yet; keep trying until the deadline.
        }
        nextHello = now + HELLO_EVERY_MS
      }
      val (packet, _) = receive(connection.socket, buffer) ?: continue
      val body = packet.body
      if (body is Body.Welcome) {
        if (!body.accepted) {
          fail("The PC rejected the pairing code")
          return false
        }
        connection.session = packet.session
        return true
      }
    }
    if (!stopRequested) fail("No answer from the PC: check address, code and firewall")
    return false
  }

  /** Answers the PC's pings and publishes counters until stopped or the PC says goodbye. */
  private fun serve(connection: Connection, streaming: Streaming) {
    val buffer = ByteArray(2048)
    var windowStart = SystemClock.elapsedRealtime()
    var lastAccelerometer = 0L
    var lastGyroscope = 0L
    while (!stopRequested) {
      val received = receive(connection.socket, buffer)
      if (received != null) {
        val (packet, receivedNs) = received
        when (val body = packet.body) {
          is Body.Ping -> connection.send(Body.Pong(body.id, body.pcNs, receivedNs))
          Body.Bye -> return
          is Body.Hello,
          is Body.Welcome,
          is Body.Samples,
          is Body.Pong -> Unit
        }
      }
      val now = SystemClock.elapsedRealtime()
      if (now - windowStart >= RATE_WINDOW_MS) {
        val seconds = (now - windowStart) / 1000f
        val accelerometer = streaming.accelerometerCount.get()
        val gyroscope = streaming.gyroscopeCount.get()
        mutableState.update {
          it.copy(
            packetsSent = connection.packetsSent.get(),
            samplesSent = accelerometer + gyroscope,
            accelerometerHz = (accelerometer - lastAccelerometer) / seconds,
            gyroscopeHz = (gyroscope - lastGyroscope) / seconds,
          )
        }
        lastAccelerometer = accelerometer
        lastGyroscope = gyroscope
        windowStart = now
      }
    }
  }

  /** Returns the next valid packet with its arrival time, or null on timeout or garbage. */
  private fun receive(socket: DatagramSocket, buffer: ByteArray): Pair<Packet, Long>? {
    val datagram = DatagramPacket(buffer, buffer.size)
    try {
      socket.receive(datagram)
    } catch (_: SocketTimeoutException) {
      return null
    } catch (_: PortUnreachableException) {
      return null
    }
    val receivedNs = SystemClock.elapsedRealtimeNanos()
    return try {
      decode(buffer, datagram.length) to receivedNs
    } catch (_: WireException) {
      null
    }
  }

  private fun deviceName(): String {
    var name = Build.MODEL
    while (name.toByteArray(Charsets.UTF_8).size > MAX_NAME_BYTES) name = name.dropLast(1)
    return name
  }

  /** A connected socket plus the numbering shared by every thread that sends on it. */
  private class Connection(val socket: DatagramSocket) {
    @Volatile var session: Long = 0
    val packetsSent = AtomicLong(0)
    private val seq = AtomicInteger(0)

    fun send(body: Body) {
      val packet = Packet(session, seq.getAndIncrement().toLong() and U32_MASK, body)
      val bytes = encode(packet)
      socket.send(DatagramPacket(bytes, bytes.size))
      packetsSent.incrementAndGet()
    }
  }

  /** Registers both sensors at the fastest rate and sends their events in batches. */
  private inner class Streaming(private val connection: Connection) : SensorEventListener {
    val accelerometerCount = AtomicLong(0)
    val gyroscopeCount = AtomicLong(0)
    private val thread = HandlerThread("phone-link-sensors")
    private val batcher = SampleBatcher(BATCH_SAMPLES, BATCH_MAX_AGE_NS)

    fun start() {
      thread.start()
      val handler = Handler(thread.looper)
      for (type in listOf(AndroidSensor.TYPE_ACCELEROMETER, AndroidSensor.TYPE_GYROSCOPE)) {
        val sensor = sensorManager.getDefaultSensor(type) ?: continue
        sensorManager.registerListener(this, sensor, SensorManager.SENSOR_DELAY_FASTEST, 0, handler)
      }
    }

    fun stop() {
      sensorManager.unregisterListener(this)
      thread.quitSafely()
    }

    override fun onSensorChanged(event: SensorEvent) {
      val sensor =
        when (event.sensor.type) {
          AndroidSensor.TYPE_ACCELEROMETER -> Sensor.Accelerometer
          AndroidSensor.TYPE_GYROSCOPE -> Sensor.Gyroscope
          else -> return
        }
      when (sensor) {
        Sensor.Accelerometer -> accelerometerCount.incrementAndGet()
        Sensor.Gyroscope -> gyroscopeCount.incrementAndGet()
      }
      val sample = Sample(sensor, event.timestamp, event.values[0], event.values[1], event.values[2])
      val batch = batcher.add(sample, SystemClock.elapsedRealtimeNanos()) ?: return
      try {
        connection.send(Body.Samples(SystemClock.elapsedRealtimeNanos(), batch))
      } catch (_: IOException) {
        // A lost or refused datagram is part of what the spike measures; keep streaming.
      }
    }

    override fun onAccuracyChanged(sensor: AndroidSensor, accuracy: Int) = Unit
  }
}

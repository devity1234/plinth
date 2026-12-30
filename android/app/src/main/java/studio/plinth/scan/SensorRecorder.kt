package studio.plinth.scan

import android.content.Context
import android.hardware.*
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import kotlin.math.max
import kotlin.math.sqrt

class SensorRecorder(context: Context) : AutoCloseable {
    private val manager = context.getSystemService(SensorManager::class.java)
    private val rates = mapOf(
        Sensor.TYPE_GYROSCOPE to 200, Sensor.TYPE_ACCELEROMETER to 100, Sensor.TYPE_GRAVITY to 50,
        Sensor.TYPE_ROTATION_VECTOR to 100, Sensor.TYPE_GAME_ROTATION_VECTOR to 100,
        Sensor.TYPE_MAGNETIC_FIELD to 25, Sensor.TYPE_LIGHT to 5, Sensor.TYPE_PRESSURE to 5
    )
    val sensors = buildSet {
        if (manager?.getDefaultSensor(Sensor.TYPE_GYROSCOPE) != null ||
            manager?.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) != null) add("imu")
        if (manager?.getDefaultSensor(Sensor.TYPE_PRESSURE) != null) add("barometer")
    }
    private var thread: HandlerThread? = null
    private var listener: SensorEventListener? = null
    private var latest = SensorTelemetry()
    private var lastGyro = 0L

    @Synchronized fun snapshot() =
        if (SystemClock.elapsedRealtimeNanos() - lastGyro > 250_000_000) latest.copy(angularSpeedRadS = null) else latest

    @Synchronized fun start() {
        val sm = manager ?: return
        if (thread != null) return
        val worker = HandlerThread("Scan IMU").apply { start() }
        thread = worker
        val handler = Handler(worker.looper)
        val samples = DoubleArray(20) // 100 ms at the requested rate
        var i = 0
        var sum = 0.0
        val receiver = object : SensorEventListener {
            override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) = Unit
            override fun onSensorChanged(event: SensorEvent) = synchronized(this@SensorRecorder) {
                if (worker !== thread) return@synchronized
                val v = event.values
                if (v.any { !it.isFinite() }) return@synchronized
                latest = when (event.sensor.type) {
                    Sensor.TYPE_GYROSCOPE -> {
                        val p = Vec3.of(v)
                        val slot = i % samples.size
                        sum -= samples[slot]
                        samples[slot] = p.dot(p)
                        sum += samples[slot]
                        lastGyro = event.timestamp
                        latest.copy(angularSpeedRadS = sqrt(max(0.0, sum) / minOf(++i, samples.size)))
                    }
                    Sensor.TYPE_ACCELEROMETER -> latest.copy(acceleration = Vec3.of(v))
                    Sensor.TYPE_GRAVITY -> latest.copy(gravity = Vec3.of(v))
                    Sensor.TYPE_MAGNETIC_FIELD -> latest.copy(magneticField = Vec3.of(v))
                    Sensor.TYPE_LIGHT -> latest.copy(lux = v[0].toDouble())
                    Sensor.TYPE_PRESSURE -> latest.copy(pressurePa = v[0] * 100.0)
                    Sensor.TYPE_ROTATION_VECTOR, Sensor.TYPE_GAME_ROTATION_VECTOR -> {
                        val q = FloatArray(4)
                        SensorManager.getQuaternionFromVector(q, v)
                        val xyzw = listOf(q[1], q[2], q[3], q[0])
                        if (event.sensor.type == Sensor.TYPE_ROTATION_VECTOR) latest.copy(rotationXyzw = xyzw)
                        else latest.copy(gameRotationXyzw = xyzw)
                    }
                    else -> latest
                }
            }
        }
        listener = receiver
        rates.forEach { (type, hz) ->
            sm.getDefaultSensor(type)?.let { sm.registerListener(receiver, it, 1_000_000 / hz, handler) }
        }
    }

    @Synchronized override fun close() {
        listener?.let { manager?.unregisterListener(it) }
        listener = null
        thread?.quitSafely()
        thread = null
        lastGyro = 0L
        latest = SensorTelemetry()
    }
}

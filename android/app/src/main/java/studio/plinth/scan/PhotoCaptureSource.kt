package studio.plinth.scan

import android.content.Context
import android.hardware.camera2.*
import androidx.camera.camera2.interop.Camera2CameraInfo
import androidx.camera.camera2.interop.Camera2Interop
import androidx.camera.camera2.interop.ExperimentalCamera2Interop
import androidx.camera.core.*
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleOwner
import java.io.File
import java.util.concurrent.Executors
import kotlin.math.max

@ExperimentalCamera2Interop
class PhotoCaptureSource(private val context: Context, private val owner: LifecycleOwner,
                         private val preview: PreviewView) : AutoCloseable {
    private val main = ContextCompat.getMainExecutor(context)
    private val worker = Executors.newSingleThreadExecutor()
    private var provider: ProcessCameraProvider? = null
    private val still = ImageCapture.Builder().setCaptureMode(ImageCapture.CAPTURE_MODE_MAXIMIZE_QUALITY).build()
    private val view = Preview.Builder().build()
    private var analysis: ImageAnalysis? = null
    private var closed = false
    @Volatile private var exposureSec: Double? = null
    @Volatile var intrinsics: Intrinsics? = null
        private set

    fun start(onMeter: (FrameSelector.Metrics, Double?, Double?) -> Unit, ready: (Exception?) -> Unit) {
        val future = ProcessCameraProvider.getInstance(context)
        future.addListener({
            if (closed) return@addListener
            try {
                val cameraProvider = future.get()
                provider = cameraProvider
                val builder = ImageAnalysis.Builder()
                    .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                Camera2Interop.Extender(builder).setSessionCaptureCallback(object : CameraCaptureSession.CaptureCallback() {
                    override fun onCaptureCompleted(session: CameraCaptureSession, request: CaptureRequest,
                                                    result: TotalCaptureResult) {
                        exposureSec = result.get(CaptureResult.SENSOR_EXPOSURE_TIME)?.times(1e-9)
                    }
                })
                val meter = builder.build()
                analysis = meter
                view.setSurfaceProvider(preview.surfaceProvider)
                val camera = cameraProvider.bindToLifecycle(owner, CameraSelector.DEFAULT_BACK_CAMERA, view, still, meter)
                val cameraInfo = Camera2CameraInfo.from(camera.cameraInfo)
                val lens = cameraInfo.getCameraCharacteristic(CameraCharacteristics.LENS_INTRINSIC_CALIBRATION)
                val sensor = cameraInfo.getCameraCharacteristic(CameraCharacteristics.SENSOR_INFO_PRE_CORRECTION_ACTIVE_ARRAY_SIZE)
                meter.setAnalyzer(worker) { image ->
                    try {
                        val w = image.width
                        val h = image.height
                        if (lens != null && sensor != null && lens[0] > 0 && lens[1] > 0) {
                            // Approximate the centered analysis crop for motion metering only. No synthetic world pose.
                            val s = max(w.toDouble()/sensor.width(), h.toDouble()/sensor.height())
                            intrinsics = Intrinsics(w, h, lens[0]*s, lens[1]*s,
                                (lens[2]+.5-sensor.width()/2.0)*s + (w-1)*.5,
                                (lens[3]+.5-sensor.height()/2.0)*s + (h-1)*.5)
                        }
                        val y = image.planes[0]
                        onMeter(FrameSelector.measure(y.buffer, w, h, y.rowStride, y.pixelStride),
                            intrinsics?.let { max(it.fx, it.fy) }, exposureSec)
                    } finally {
                        image.close()
                    }
                }
                ready(null)
            } catch (e: Exception) {
                ready(e)
            }
        }, main)
    }

    fun capture(file: File, done: (Exception?) -> Unit) {
        check(!closed)
        still.targetRotation = preview.display?.rotation ?: 0
        still.takePicture(ImageCapture.OutputFileOptions.Builder(file).build(), main,
            object : ImageCapture.OnImageSavedCallback {
                override fun onImageSaved(result: ImageCapture.OutputFileResults) = done(null)
                override fun onError(exception: ImageCaptureException) = done(exception)
            })
    }

    override fun close() {
        closed = true
        analysis?.clearAnalyzer()
        provider?.unbind(*listOfNotNull(view, still, analysis).toTypedArray())
        worker.shutdown()
    }
}

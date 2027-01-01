package studio.plinth.scan

import android.opengl.GLES11Ext.GL_TEXTURE_EXTERNAL_OES
import android.opengl.GLES20.*
import android.opengl.GLES30
import android.opengl.GLSurfaceView
import android.opengl.Matrix
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import com.google.ar.core.Coordinates2d
import com.google.ar.core.Frame
import com.google.ar.core.TrackingState
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import javax.microedition.khronos.egl.EGLConfig
import javax.microedition.khronos.opengles.GL10
import kotlin.math.*

class ScanRenderer(private val onPick: (List<Vec3>) -> Unit, private val onError: (Exception) -> Unit) :
    GLSurfaceView.Renderer {
    @Volatile internal var source: ArCaptureSource? = null
    @Volatile var orbit = false
    @Volatile var confidenceColors = true
    @Volatile var rotation = 0
    /** Off shows the camera alone while scanning. */
    @Volatile var showOverlay = true
    private var pointSize = 5f
    private var bound: ArCaptureSource? = null
    private var width = 1
    private var height = 1
    private var oldRotation = -1
    private var yaw = .5
    private var pitch = .35
    private var zoom = 1.0
    private var cameraProgram = 0
    private var geometryProgram = 0
    private var oes = 0
    private var vbo = 0
    private val coords = floatArrayOf(-1f,-1f, 1f,-1f, -1f,1f, 1f,1f)
    private val uv = FloatArray(8)
    private val quad = floats(8).apply { put(coords).rewind() }
    private val textureUv = floats(8)
    private val projection = FloatArray(16)
    private val view = FloatArray(16)
    private val model = FloatArray(16)
    private val vm = FloatArray(16)
    private val mvp = FloatArray(16)
    private val lines = floats(72)
    private val zoneLines = floats(420)
    private var zoneVertexCount = 0
    private val points = floats(VoxelCloud.LIMIT * 7).apply { limit(0) }
    private val picks = mutableListOf<Vec3>()
    private var bounds: Pair<Vec3, Vec3>? = null
    private var dirty = false

    private fun floats(count: Int) = ByteBuffer.allocateDirect(count*4).order(ByteOrder.nativeOrder()).asFloatBuffer()

    // GestureDetector confirms a click asynchronously, after it rules out a double tap.
    @android.annotation.SuppressLint("ClickableViewAccessibility")
    fun attach(surface: GLSurfaceView) {
        surface.setEGLContextClientVersion(3)
        pointSize = max(5f, 2.2f * surface.resources.displayMetrics.density)
        surface.setRenderer(this)
        var tap: Pair<Float, Float>? = null
        surface.setOnClickListener {
            // A keyboard or accessibility action selects the point at the centre of the view.
            val (x, y) = tap ?: (surface.width * .5f to surface.height * .5f)
            surface.queueEvent { pick(x, y) }
        }
        val scale = ScaleGestureDetector(surface.context, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScale(detector: ScaleGestureDetector): Boolean {
                val factor = detector.scaleFactor
                surface.queueEvent { zoom = (zoom * factor).coerceIn(.2, 12.0) }
                return true
            }
        })
        val touch = GestureDetector(surface.context, object : GestureDetector.SimpleOnGestureListener() {
            override fun onDown(e: MotionEvent) = true
            override fun onScroll(e1: MotionEvent?, e2: MotionEvent, distanceX: Float, distanceY: Float): Boolean {
                if (!scale.isInProgress) surface.queueEvent {
                    yaw += distanceX * .008
                    pitch = (pitch - distanceY * .008).coerceIn(-1.55, 1.55)
                }
                return true
            }
            override fun onDoubleTap(e: MotionEvent): Boolean {
                surface.queueEvent { reset() }
                return true
            }
            override fun onSingleTapConfirmed(e: MotionEvent): Boolean {
                tap = e.x to e.y
                surface.performClick()
                tap = null
                return true
            }
        })
        surface.setOnTouchListener { _, e ->
            if (!orbit) false else {
                scale.onTouchEvent(e)
                touch.onTouchEvent(e)
                true
            }
        }
    }

    private fun reset() {
        yaw = .5
        pitch = .35
        zoom = 1.0
        picks.clear()
        onPick(emptyList())
    }

    fun publish(cloud: VoxelCloud, extents: Pair<Vec3, Vec3>?) = synchronized(points) {
        cloud.pack(points)
        bounds = extents
        dirty = true
    }

    /** Shows points packed by [VoxelCloud.pack] or read from a saved preview. */
    fun publish(packed: FloatBuffer, extents: Pair<Vec3, Vec3>) = synchronized(points) {
        val copy = packed.duplicate()
        copy.limit(minOf(copy.limit(), points.capacity()))
        points.clear()
        points.put(copy).flip()
        bounds = extents
        dirty = true
    }

    /** Marks the measured points, for a view that was rebuilt. */
    fun select(selected: List<Vec3>) = synchronized(points) {
        picks.clear()
        picks.addAll(selected.take(2))
    }

    /** Configures a subtle wireframe cylindrical scan zone around [center] with radius [radiusM]. */
    fun setScanZone(center: Vec3, radiusM: Double) = synchronized(points) {
        require(radiusM.isFinite() && radiusM > 0.0)
        zoneLines.clear()
        val segments = 32
        val topY = (center.y + radiusM * 0.75).toFloat()
        val baseY = center.y.toFloat()
        fun ring(y: Float) {
            for (s in 0 until segments) {
                val a0 = 2.0 * PI * s / segments
                val a1 = 2.0 * PI * (s + 1) / segments
                zoneLines.put((center.x + radiusM * cos(a0)).toFloat()).put(y).put((center.z + radiusM * sin(a0)).toFloat())
                zoneLines.put((center.x + radiusM * cos(a1)).toFloat()).put(y).put((center.z + radiusM * sin(a1)).toFloat())
            }
        }
        ring(baseY)
        ring(topY)
        for (q in 0 until 4) {
            val a = q * PI * 0.5
            val px = (center.x + radiusM * cos(a)).toFloat()
            val pz = (center.z + radiusM * sin(a)).toFloat()
            zoneLines.put(px).put(baseY).put(pz)
            zoneLines.put(px).put(topY).put(pz)
        }
        val tick = min(0.03, radiusM * 0.15)
        zoneLines.put((center.x - tick).toFloat()).put(baseY).put(center.z.toFloat())
        zoneLines.put((center.x + tick).toFloat()).put(baseY).put(center.z.toFloat())
        zoneLines.put(center.x.toFloat()).put(baseY).put((center.z - tick).toFloat())
        zoneLines.put(center.x.toFloat()).put(baseY).put((center.z + tick).toFloat())
        zoneLines.flip()
        zoneVertexCount = zoneLines.limit() / 3
    }

    /** Configures a subtle wireframe box scan zone matching an explicit crop volume. */
    fun setScanZone(crop: Bounds) = synchronized(points) {
        zoneLines.clear()
        for (i in 0..7) for (axis in 0..2) {
            val bit = 1 shl axis
            if (i and bit != 0) continue
            for (j in i..i + bit step bit) {
                zoneLines.put((if (j and 1 == 0) crop.min.x else crop.max.x).toFloat())
                zoneLines.put((if (j and 2 == 0) crop.min.y else crop.max.y).toFloat())
                zoneLines.put((if (j and 4 == 0) crop.min.z else crop.max.z).toFloat())
            }
        }
        zoneLines.flip()
        zoneVertexCount = zoneLines.limit() / 3
    }

    fun clearScanZone() = synchronized(points) {
        zoneLines.clear().limit(0)
        zoneVertexCount = 0
    }

    private fun program(vertex: String, fragment: String): Int {
        val program = glCreateProgram()
        fun shader(type: Int, source: String) {
            val shader = glCreateShader(type)
            glShaderSource(shader, source)
            glCompileShader(shader)
            val status = IntArray(1)
            glGetShaderiv(shader, GL_COMPILE_STATUS, status, 0)
            check(status[0] == GL_TRUE) { glGetShaderInfoLog(shader) }
            glAttachShader(program, shader)
            glDeleteShader(shader)
        }
        shader(GL_VERTEX_SHADER, "#version 300 es\n$vertex")
        shader(GL_FRAGMENT_SHADER, "#version 300 es\n$fragment")
        glLinkProgram(program)
        val linked = IntArray(1)
        glGetProgramiv(program, GL_LINK_STATUS, linked, 0)
        check(linked[0] == GL_TRUE) { glGetProgramInfoLog(program) }
        return program
    }

    override fun onSurfaceCreated(gl: GL10?, config: EGLConfig?) {
        bound = null
        oldRotation = -1
        synchronized(points) { dirty = true }
        try {
            cameraProgram = program("""
                layout(location=0) in vec2 p;
                layout(location=1) in vec2 uv;
                out vec2 t;
                void main(){ t=uv; gl_Position=vec4(p,0.,1.); }
            """, """
                #extension GL_OES_EGL_image_external_essl3 : require
                precision mediump float;
                uniform samplerExternalOES camera;
                in vec2 t;
                out vec4 color;
                void main(){ color=texture(camera,t); }
            """)
            geometryProgram = program("""
                layout(location=0) in vec3 p;
                layout(location=1) in vec3 rgb;
                layout(location=2) in float confidence;
                uniform mat4 mvp;
                uniform int mode;
                uniform float size;
                out vec4 tint;
                void main(){
                    gl_Position=mvp*vec4(p,1.);
                    gl_PointSize=mode==3 ? size*3. : size;
                    tint=mode==0 ? vec4(rgb,1.) : mode==1 ?
                        vec4(confidence>=1. ? vec3(.063,.725,.506) : vec3(.961,.620,.043),1.) :
                        mode==2 ? vec4(.56,.61,.70,1.) :
                        mode==3 ? vec4(1.,.23,.19,1.) :
                        vec4(.38,.78,.96,.42);
                }
            """, """
                precision mediump float;
                in vec4 tint;
                out vec4 color;
                void main(){ color=tint; }
            """)
            val names = IntArray(1)
            glGenTextures(1, names, 0)
            oes = names[0]
            glBindTexture(GL_TEXTURE_EXTERNAL_OES, oes)
            for (axis in listOf(GL_TEXTURE_WRAP_S, GL_TEXTURE_WRAP_T))
                glTexParameteri(GL_TEXTURE_EXTERNAL_OES, axis, GL_CLAMP_TO_EDGE)
            for (filter in listOf(GL_TEXTURE_MIN_FILTER, GL_TEXTURE_MAG_FILTER))
                glTexParameteri(GL_TEXTURE_EXTERNAL_OES, filter, GL_LINEAR)
            glGenBuffers(1, names, 0)
            vbo = names[0]
            glClearColor(.047f,.055f,.071f,1f)
        } catch (e: Exception) {
            geometryProgram = 0
            onError(e)
        }
    }

    override fun onSurfaceChanged(gl: GL10?, w: Int, h: Int) {
        width = max(w,1)
        height = max(h,1)
        oldRotation = -1
        glViewport(0, 0, width, height)
    }

    private fun attribute(index: Int, size: Int, buffer: FloatBuffer) {
        glEnableVertexAttribArray(index)
        glVertexAttribPointer(index, size, GL_FLOAT, false, 0, buffer)
    }

    private fun background(frame: Frame) {
        frame.transformCoordinates2d(Coordinates2d.OPENGL_NORMALIZED_DEVICE_COORDINATES,
            coords, Coordinates2d.TEXTURE_NORMALIZED, uv)
        textureUv.clear()
        textureUv.put(uv).rewind()
        glDisable(GL_DEPTH_TEST)
        glUseProgram(cameraProgram)
        glActiveTexture(GL_TEXTURE0)
        glBindTexture(GL_TEXTURE_EXTERNAL_OES, oes)
        attribute(0, 2, quad)
        attribute(1, 2, textureUv)
        glDrawArrays(GL_TRIANGLE_STRIP, 0, 4)
        glDisableVertexAttribArray(1)
    }

    private fun live(ar: ArCaptureSource): Boolean {
        if (bound !== ar) {
            ar.texture(oes)
            bound = ar
            oldRotation = -1
        }
        if (oldRotation != rotation) {
            oldRotation = rotation
            ar.geometry(oldRotation, width, height)
        }
        val frame = ar.update(width, height)
        if (frame.timestamp == 0L) return false
        background(frame)
        val anchor = ar.anchorPose ?: return false
        val camera = frame.camera
        if (camera.trackingState != TrackingState.TRACKING) return false
        camera.getProjectionMatrix(projection, 0, .01f, 100f)
        camera.getViewMatrix(view, 0)
        anchor.toMatrix(model, 0)
        Matrix.multiplyMM(vm, 0, view, 0, model, 0)
        Matrix.multiplyMM(mvp, 0, projection, 0, vm, 0)
        return true
    }

    private fun inspect(lo: Vec3, hi: Vec3) {
        val center = (lo + hi) * .5
        val aspect = width.toFloat()/height
        val radius = max(.005, (hi-lo).length() * .5)
        val d = radius * 3 / (zoom * min(1f,aspect))
        val eye = center + Vec3(sin(yaw)*cos(pitch), sin(pitch), cos(yaw)*cos(pitch)) * d
        Matrix.perspectiveM(projection, 0, 45f, aspect, (radius*.005).toFloat(), (d+radius*2).toFloat())
        Matrix.setLookAtM(view, 0, eye.x.toFloat(), eye.y.toFloat(), eye.z.toFloat(),
            center.x.toFloat(), center.y.toFloat(), center.z.toFloat(), 0f,1f,0f)
        Matrix.multiplyMM(mvp, 0, projection, 0, view, 0)
    }

    override fun onDrawFrame(gl: GL10?) {
        glClear(GL_COLOR_BUFFER_BIT or GL_DEPTH_BUFFER_BIT)
        if (geometryProgram == 0) return
        val inspecting = orbit
        if (!inspecting) {
            val ar = source ?: return
            try {
                if (!live(ar)) return
            } catch (e: Exception) {
                source = null
                onError(e)
                return
            }
        }
        synchronized(points) {
            val box = bounds
            if (inspecting) {
                val (lo, hi) = box ?: return
                inspect(lo, hi)
            } else if (!showOverlay || (box == null && zoneVertexCount == 0)) {
                return
            }
            glEnable(GL_DEPTH_TEST)
            glUseProgram(geometryProgram)
            val mode = glGetUniformLocation(geometryProgram, "mode")
            glUniformMatrix4fv(glGetUniformLocation(geometryProgram, "mvp"), 1, false, mvp, 0)
            glUniform1f(glGetUniformLocation(geometryProgram, "size"), pointSize)
            if (!inspecting && zoneVertexCount > 0) {
                glEnable(GL_BLEND)
                glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA)
                glLineWidth(2f)
                glUniform1i(mode, 4)
                zoneLines.rewind()
                attribute(0, 3, zoneLines)
                glDrawArrays(GL_LINES, 0, zoneVertexCount)
                glDisableVertexAttribArray(0)
                glDisable(GL_BLEND)
            }
            if (box == null) return
            val (lo, hi) = box
            glUniform1i(mode, if (confidenceColors) 1 else 0)
            glBindBuffer(GL_ARRAY_BUFFER, vbo)
            if (dirty) {
                glBufferData(GL_ARRAY_BUFFER, points.limit()*4, points, GL_DYNAMIC_DRAW)
                dirty = false
            }
            for (i in 0..2) {
                glEnableVertexAttribArray(i)
                glVertexAttribPointer(i, if (i == 2) 1 else 3, GL_FLOAT, false, 28, i*12)
            }
            glDrawArrays(GLES30.GL_POINTS, 0, points.limit()/7)
            glBindBuffer(GL_ARRAY_BUFFER, 0)
            glDisableVertexAttribArray(1)
            glDisableVertexAttribArray(2)
            glDisable(GL_DEPTH_TEST)
            glUniform1i(mode, 2)
            lines.clear()
            for (i in 0..7) for (axis in 0..2) {
                val bit = 1 shl axis
                if (i and bit != 0) continue
                for (j in i..i+bit step bit) {
                    lines.put((if (j and 1 == 0) lo.x else hi.x).toFloat())
                    lines.put((if (j and 2 == 0) lo.y else hi.y).toFloat())
                    lines.put((if (j and 4 == 0) lo.z else hi.z).toFloat())
                }
            }
            lines.flip()
            attribute(0, 3, lines)
            glDrawArrays(GL_LINES, 0, 24)
            if (inspecting && picks.isNotEmpty()) {
                glUniform1i(mode, 3)
                lines.clear()
                for (p in picks) lines.put(p.x.toFloat()).put(p.y.toFloat()).put(p.z.toFloat())
                lines.flip()
                attribute(0, 3, lines)
                glDrawArrays(GL_POINTS, 0, picks.size)
                if (picks.size == 2) glDrawArrays(GL_LINES, 0, 2)
            }
            glDisableVertexAttribArray(0)
        }
    }

    private fun pick(x: Float, y: Float) = synchronized(points) {
        if (!orbit) return@synchronized
        val p = floatArrayOf(0f,0f,0f,1f)
        val q = FloatArray(4)
        var best = (pointSize * 6) * (pointSize * 6)
        var nearest = Float.POSITIVE_INFINITY
        var selected: Vec3? = null
        for (i in 0 until points.limit() step 7) {
            for (axis in 0..2) p[axis] = points.get(i+axis)
            Matrix.multiplyMV(q, 0, mvp, 0, p, 0)
            if (q[3] <= 0 || abs(q[2]) > q[3]) continue
            val dx = (1 + q[0]/q[3]) * width/2 - x
            val dy = (1 - q[1]/q[3]) * height/2 - y
            // Resolve overlapping point sprites at the front surface, as the depth buffer does.
            val half = pointSize / 2
            val score = if (abs(dx) <= half && abs(dy) <= half) 0f else dx*dx + dy*dy
            if (score < best || score == best && q[3] < nearest) {
                best = score
                nearest = q[3]
                selected = Vec3.of(p)
            }
        }
        selected?.let {
            if (picks.size == 2) picks.clear()
            picks.add(it)
            onPick(picks.toList())
        }
    }
}

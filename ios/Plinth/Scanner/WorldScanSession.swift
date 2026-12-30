import ARKit
import AVFoundation
import CoreImage
import Foundation
import ImageIO
import simd

struct CameraImage {
    static let context = CIContext(options: [.cacheIntermediates: false])

    static func jpeg(_ buffer: CVPixelBuffer, maxEdge: CGFloat? = nil) throws -> Data {
        var image = CIImage(cvPixelBuffer: buffer)
        if let maxEdge {
            let s = min(1, maxEdge / max(image.extent.width, image.extent.height))
            image = image.transformed(by: CGAffineTransform(scaleX: s, y: s))
        }
        guard let data = context.jpegRepresentation(of: image, colorSpace: CGColorSpaceCreateDeviceRGB(),
                                                    options: [CIImageRepresentationOption(rawValue: kCGImageDestinationLossyCompressionQuality as String): 0.91]) else {
            throw ScanError("Camera image could not be encoded.")
        }
        return data
    }

    // Input is full-range bi-planar YCbCr. Sample the central ROI without copying it.
    static func quality(_ image: CVPixelBuffer) -> (sharp: Bool, glare: Bool) {
        CVPixelBufferLockBaseAddress(image, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(image, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddressOfPlane(image, 0) else { return (false, false) }
        let y = base.assumingMemoryBound(to: UInt8.self)
        let w = CVPixelBufferGetWidth(image), h = CVPixelBufferGetHeight(image)
        let row = CVPixelBufferGetBytesPerRowOfPlane(image, 0)
        var sum = 0.0, squared = 0.0, clipped = 0.0, count = 0.0
        for j in stride(from: h / 4, to: h * 3 / 4, by: 5) {
            for i in stride(from: w / 4, to: w * 3 / 4, by: 5) {
                let k = j * row + i
                let vertical = Int(y[k-row]) + Int(y[k+row])
                let lap = Double(vertical + Int(y[k-1]) + Int(y[k+1]) - 4 * Int(y[k]))
                sum += lap
                squared += lap * lap
                if y[k] >= 250 { clipped += 1 }
                count += 1
            }
        }
        return (squared / count - pow(sum / count, 2) >= 45, clipped / count > 0.06)
    }

    // Caller holds a read lock for the whole depth projection.
    static func color(_ image: CVPixelBuffer, x: Int, y: Int) -> ScanPoint {
        guard let luma = CVPixelBufferGetBaseAddressOfPlane(image, 0),
              let chroma = CVPixelBufferGetBaseAddressOfPlane(image, 1) else { return ScanPoint(repeating: 0.7) }
        let l = Float(luma.load(fromByteOffset: y * CVPixelBufferGetBytesPerRowOfPlane(image, 0) + x, as: UInt8.self))
        let uv = chroma + (y / 2) * CVPixelBufferGetBytesPerRowOfPlane(image, 1) + (x / 2) * 2
        let u = Float(uv.load(as: UInt8.self)) - 128
        let v = Float(uv.load(fromByteOffset: 1, as: UInt8.self)) - 128
        let rgb = ScanPoint(l + 1.402*v, l - 0.344*u - 0.714*v, l + 1.772*u)
        return simd_clamp(rgb / 255, .zero, ScanPoint(repeating: 1))
    }
}

private struct VoxelCloud {
    struct Cell {
        var point: ColoredPoint
        var weight: Float
        var frame: Int
        var confirmed = false
    }
    var cells: [SIMD3<Int32>: Cell] = [:]
    var confirmed = 0
    var box: ScanBounds?

    mutating func add(_ p: ScanPoint, color: ScanPoint, confidence: UInt8, frame: Int) {
        let key = SIMD3<Int32>((p / 0.003).rounded(.down))
        let w = Float(confidence)
        if var cell = cells[key] {
            guard cell.frame != frame else { return }
            if !cell.confirmed { cell.confirmed = true; confirmed += 1 }
            let f = w / (cell.weight + w)
            cell.point.position += (p - cell.point.position) * f
            cell.point.color += (color - cell.point.color) * f
            cell.point.confidence = max(cell.point.confidence, w / 2)
            cell.weight += w
            cell.frame = frame
            cells[key] = cell
        } else if cells.count < 180_000 {
            let point = ColoredPoint(position: p, color: color, confidence: w / 2)
            cells[key] = Cell(point: point, weight: w, frame: frame)
            if box == nil { box = ScanBounds(min: p, max: p) }
            box?.include(p)
        }
    }
}

final class WorldScanSession: NSObject, ARSessionDelegate {
    let session = ARSession()
    private let queue = DispatchQueue(label: "studio.plinth.world", qos: .userInitiated)
    private let motion = MotionSampler()
    private let folder: URL
    private let update: (ScanUpdate) -> Void
    private let failure: (Error) -> Void
    private var frames: [ScanFrame] = []
    private var anchors: [UUID: [ScanTriangle]] = [:]
    private var cloud = VoxelCloud()
    private var coverage = CoverageEngine()
    private var stats = SensorTelemetry()
    private var lastPose: ScanPose?
    private var startTime = 0.0, lastCheck = 0.0, lastRender = 0.0, lastSnapshot = -12.0
    private var focusSince = 0.0
    private var running = false
    private var camera: AVCaptureDevice?
    private var bytes = 0
    #if targetEnvironment(simulator)
    private var timer: DispatchSourceTimer?
    #endif

    init(folder: URL, update: @escaping (ScanUpdate) -> Void, failure: @escaping (Error) -> Void) {
        self.folder = folder
        self.update = update
        self.failure = failure
        super.init()
        session.delegateQueue = queue
        session.delegate = self
    }

    func start() {
        queue.async {
            self.running = true
            #if targetEnvironment(simulator)
            self.simulate()
            #else
            let config = ARWorldTrackingConfiguration()
            config.worldAlignment = .gravity
            config.isAutoFocusEnabled = true
            config.isLightEstimationEnabled = true
            config.planeDetection = []
            if ARWorldTrackingConfiguration.supportsFrameSemantics(.sceneDepth) { config.frameSemantics.insert(.sceneDepth) }
            if ARWorldTrackingConfiguration.supportsFrameSemantics([.sceneDepth, .smoothedSceneDepth]) {
                config.frameSemantics.insert(.smoothedSceneDepth)
            }
            if ARWorldTrackingConfiguration.supportsSceneReconstruction(.meshWithClassification) {
                config.sceneReconstruction = .meshWithClassification
            } else if ARWorldTrackingConfiguration.supportsSceneReconstruction(.mesh) {
                config.sceneReconstruction = .mesh
            }
            if let format = ARWorldTrackingConfiguration.recommendedVideoFormatFor4KResolution
                ?? ARWorldTrackingConfiguration.recommendedVideoFormatForHighResolutionFrameCapturing {
                config.videoFormat = format
            }
            self.camera = ARWorldTrackingConfiguration.configurableCaptureDeviceForPrimaryCamera
            self.motion.start()
            self.session.run(config, options: [.resetTracking, .removeExistingAnchors])
            #endif
        }
    }

    private func stop() {
        running = false
        #if targetEnvironment(simulator)
        timer?.cancel()
        timer = nil
        #else
        session.pause()
        motion.stop()
        #endif
    }

    func cancel() { queue.async { self.stop() } }

    func finish() async -> CapturedScan {
        await withCheckedContinuation { continuation in
            queue.async {
                self.stop()
                let surface = self.surface()
                if let box = ScaleCalibration.bounds(surface) { self.coverage.rebin(around: box.center) }
                continuation.resume(returning: CapturedScan(frames: self.frames, surface: surface,
                                                           coverage: self.coverage, gravity: ScanPoint(0, -1, 0)))
            }
        }
    }

    private func surface() -> ScanSurface {
        ScanSurface(points: cloud.cells.values.map(\.point), triangles: anchors.values.flatMap { $0 })
    }

    func session(_ session: ARSession, didAdd anchors: [ARAnchor]) { collect(anchors) }
    func session(_ session: ARSession, didUpdate anchors: [ARAnchor]) { collect(anchors) }
    func session(_ session: ARSession, didRemove anchors: [ARAnchor]) {
        for anchor in anchors { self.anchors[anchor.identifier] = nil }
    }
    private func collect(_ changes: [ARAnchor]) {
        guard running else { return }
        for case let anchor as ARMeshAnchor in changes { anchors[anchor.identifier] = BinarySTLWriter.triangles(anchor) }
    }

    func session(_ session: ARSession, didFailWithError error: Error) {
        guard running else { return }
        stop()
        failure(error)
    }

    func sessionWasInterrupted(_ session: ARSession) {
        guard running else { return }
        stop()
        failure(ScanError("Tracking was interrupted. Finish this scan before starting a new origin."))
    }

    func session(_ session: ARSession, didUpdate frame: ARFrame) {
        guard running, frame.timestamp - lastCheck >= 0.09 else { return }
        lastCheck = frame.timestamp
        if startTime == 0 { startTime = frame.timestamp }
        let time = Int64((frame.timestamp - startTime) * 1e6)
        let k = frame.camera.intrinsics, image = frame.capturedImage
        let rgb = ScanIntrinsics(width: CVPixelBufferGetWidth(image), height: CVPixelBufferGetHeight(image),
                                 fx: k.columns.0.x, fy: k.columns.1.y, cx: k.columns.2.x, cy: k.columns.2.y)
        let pose = ScanPose.optical(frame.camera.transform)
        let quality = motion.quality(at: frame.timestamp, focalPixels: max(rgb.fx, rgb.fy),
                                     exposure: frame.camera.exposureDuration)
        switch frame.camera.trackingState {
        case .normal: stats.tracking = .normal
        case .limited: stats.tracking = .limited
        case .notAvailable: stats.tracking = .lost
        @unknown default: stats.tracking = .lost
        }
        stats.timeUs = time
        stats.lidarActive = frame.sceneDepth != nil
        stats.angularSpeedRadS = quality?.speed
        stats.accelerationRMS = quality?.accelerationRMS
        stats.stable = quality?.stable == true
        stats.pressurePa = motion.pressurePa
        stats.thermalState = ProcessInfo.processInfo.thermalState
        stats.lightIntensity = frame.lightEstimate.map { Double($0.ambientIntensity) }
        let detail = CameraImage.quality(image)
        stats.glare = detail.glare
        if camera?.isAdjustingFocus == true || !detail.sharp { focusSince = 0 }
        else if focusSince == 0 { focusSince = frame.timestamp }
        let focused = focusSince > 0 && frame.timestamp - focusSince >= 0.15
        if !detail.sharp || !stats.stable { stats.rejectedBlurryFrames += 1 }
        var snapshot: Data?
        var valid = 0, pixels = 0
        if stats.tracking == .normal, focused, stats.stable, !detail.glare,
           separated(pose), let depth = frame.sceneDepth, let confidence = depth.confidenceMap,
           frames.count < 2048, bytes < 450 * 1024 * 1024 {
            do {
                let name = String(format: "f%06d", frames.count)
                let path = name + ".jpg"
                let jpg = try CameraImage.jpeg(image)
                let d = try save(depth.depthMap, confidence, image, rgb, pose, name, time)
                valid = d.valid
                pixels = d.pixels
                if valid > 0 {
                    try jpg.write(to: folder.appendingPathComponent(path), options: .atomic)
                    bytes += jpg.count + pixels * 3
                    let color = ScanRGB(path: path, timeUs: time, intrinsics: rgb, rgbToWorld: pose)
                    let gravity = quality?.worldGravity(camera: frame.camera.transform)
                    frames.append(ScanFrame(timeUs: time, tracking: .normal, cameraToWorld: pose, depth: d.depth,
                                            rgb: color, gravity: gravity, angularSpeedRadS: quality?.speed, pressurePa: stats.pressurePa))
                    lastPose = pose
                    if let box = cloud.box {
                        coverage.record(camera: pose.translationM, center: box.center)
                        stats.dimensionsMm = ScaleCalibration.dimensions(box)
                    }
                    coverage.support(confirmed: cloud.confirmed, occupied: cloud.cells.count)
                    stats.acceptedKeyframes = frames.count
                    stats.pointCount = cloud.cells.count
                }
            } catch { stop(); failure(error); return }
        }
        coverage.observe(tracking: stats.tracking, validDepth: valid, depthPixels: pixels)
        if frame.timestamp - lastSnapshot >= 12, stats.tracking == .normal {
            snapshot = try? CameraImage.jpeg(image, maxEdge: 768)
            lastSnapshot = frame.timestamp
        }
        let render = frame.timestamp - lastRender >= 0.3
        if render { lastRender = frame.timestamp }
        update(ScanUpdate(telemetry: stats, coverage: coverage, surface: render ? surface() : nil, snapshot: snapshot))
    }

    private func separated(_ pose: ScanPose) -> Bool {
        guard let lastPose else { return true }
        let dot = abs(simd_dot(lastPose.quaternionXyzw, pose.quaternionXyzw))
        return simd_distance(lastPose.translationM, pose.translationM) >= 0.02 || dot <= cos(Float.pi / 60)
    }

    private func save(_ depth: CVPixelBuffer, _ confidence: CVPixelBuffer, _ image: CVPixelBuffer,
                      _ rgb: ScanIntrinsics, _ pose: ScanPose, _ name: String, _ time: Int64) throws
    -> (depth: ScanDepth, valid: Int, pixels: Int) {
        let w = CVPixelBufferGetWidth(depth), h = CVPixelBufferGetHeight(depth)
        let k = rgb.resized(w, h)
        for buffer in [depth, confidence, image] { CVPixelBufferLockBaseAddress(buffer, .readOnly) }
        defer { for buffer in [depth, confidence, image] { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) } }
        guard let zBase = CVPixelBufferGetBaseAddress(depth), let cBase = CVPixelBufferGetBaseAddress(confidence),
              CVPixelBufferGetWidth(confidence) == w, CVPixelBufferGetHeight(confidence) == h else {
            throw ScanError("Invalid depth buffers.")
        }
        var axial = [UInt16](repeating: 0, count: w*h), conf = Data(count: w*h)
        var depths: [Float] = []
        for y in 0..<h {
            let row = (zBase + y * CVPixelBufferGetBytesPerRow(depth)).assumingMemoryBound(to: Float.self)
            let flags = (cBase + y * CVPixelBufferGetBytesPerRow(confidence)).assumingMemoryBound(to: UInt8.self)
            for x in 0..<w {
                let z = row[x], index = y*w+x, q = flags[x]
                let units = (z * 10000).rounded()
                guard units >= 1, units <= 65535, q <= 2 else { continue }
                axial[index] = UInt16(units).littleEndian
                conf[index] = q
                guard q > 0 else { continue }
                depths.append(z)
                let color = CameraImage.color(image, x: (2*x+1)*rgb.width/(2*w), y: (2*y+1)*rgb.height/(2*h))
                cloud.add(pose.world(k.project(x, y, z)), color: color, confidence: q, frame: frames.count)
            }
        }
        let descriptor = ScanDepth(path: name + ".d16", timeUs: time, source: .lidar, intrinsics: k,
                                   confidence: ScanConfidence(path: name + ".c8"))
        if !depths.isEmpty {
            depths.sort()
            stats.depthMedianMm = Double(depths[depths.count / 2]) * 1000
            try axial.withUnsafeBytes { try Data($0).write(to: folder.appendingPathComponent(descriptor.path)) }
            try conf.write(to: folder.appendingPathComponent(name + ".c8"))
        }
        return (descriptor, depths.count, w*h)
    }

    #if targetEnvironment(simulator)
    // Ray-cast a 120 x 80 x 60 mm gauge block so simulator bundles exercise
    // the same optical poses, depth units, confidence and RGB as the device.
    private func syntheticFrame(eye: ScanPoint, extent: ScanPoint, tick: Int) throws {
        let k = ScanIntrinsics(width: 160, height: 120, fx: 220, fy: 220, cx: 79.5, cy: 59.5)
        let forward = simd_normalize(-eye)
        let right = simd_normalize(simd_cross(forward, ScanPoint(0, 1, 0)))
        let down = simd_cross(forward, right)
        let rotation = simd_float3x3(columns: (right, down, forward))
        let pose = ScanPose(translationM: eye, quaternionXyzw: simd_normalize(simd_quatf(rotation).vector))
        var axial = [UInt16](repeating: 0, count: k.width*k.height)
        var confidence = Data(count: axial.count)
        var rgba = Data(count: axial.count * 4)
        var count = 0
        for y in 0..<k.height {
            for x in 0..<k.width {
                let i = y*k.width + x
                rgba[4*i+3] = 255
                let direction = rotation * k.project(x, y, 1)
                let a = (-extent - eye) / direction
                let b = (extent - eye) / direction
                let near = simd_min(a, b), far = simd_max(a, b)
                let z = max(near.x, near.y, near.z)
                guard z > 0, z <= min(far.x, far.y, far.z) else { continue }
                let p = eye + direction * z
                let rgb = simd_clamp((p / extent + 1) / 2, .zero, ScanPoint(repeating: 1))
                for channel in 0..<3 { rgba[4*i+channel] = UInt8(rgb[channel] * 255) }
                axial[i] = UInt16((z * 10000).rounded()).littleEndian
                confidence[i] = 2
                cloud.add(p, color: rgb, confidence: 2, frame: tick)
                count += 1
            }
        }
        let space = CGColorSpaceCreateDeviceRGB()
        let image = CIImage(bitmapData: rgba, bytesPerRow: k.width * 4, size: CGSize(width: k.width, height: k.height),
                            format: .RGBA8, colorSpace: space)
        guard let jpg = CameraImage.context.jpegRepresentation(of: image, colorSpace: space) else {
            throw ScanError("Could not render synthetic frame.")
        }
        let name = String(format: "f%06d", tick)
        let t = Int64(tick * 125000)
        try jpg.write(to: folder.appendingPathComponent(name + ".jpg"))
        try axial.withUnsafeBytes { try Data($0).write(to: folder.appendingPathComponent(name + ".d16")) }
        try confidence.write(to: folder.appendingPathComponent(name + ".c8"))
        let d = ScanDepth(path: name + ".d16", timeUs: t, source: .lidar, intrinsics: k, confidence: ScanConfidence(path: name + ".c8"))
        let color = ScanRGB(path: name + ".jpg", timeUs: t, intrinsics: k, rgbToWorld: pose)
        frames.append(ScanFrame(timeUs: t, tracking: .normal, cameraToWorld: pose, depth: d, rgb: color, gravity: ScanPoint(0,-1,0)))
        stats.acceptedKeyframes = frames.count
        coverage.record(camera: eye, center: .zero)
        coverage.observe(tracking: .normal, validDepth: count, depthPixels: axial.count)
    }

    private func simulate() {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        self.timer = timer
        let id = UUID()
        var tick = 0
        timer.schedule(deadline: .now(), repeating: .milliseconds(125))
        timer.setEventHandler { [weak self] in
            guard let self, self.running else { return }
            let i = tick % 73, a = Float(i % 24) * .pi / 12 + 0.1
            let e = Float(i / 24) * .pi / 8 + 0.12
            let p = ScanPoint(cos(a)*cos(e), sin(e), -sin(a)*cos(e))
            let extent = ScanPoint(0.06, 0.04, 0.03)
            do { try self.syntheticFrame(eye: p * 0.38, extent: extent, tick: tick) }
            catch { self.stop(); self.failure(error); return }
            let vertices = (0..<8).map { (v: Int) -> ScanPoint in
                ScanPoint(v & 1 == 0 ? -1 : 1, v & 2 == 0 ? -1 : 1, v & 4 == 0 ? -1 : 1) * extent
            }
            let faces = [[0,2,3],[0,3,1],[4,5,7],[4,7,6],[0,1,5],[0,5,4],[2,6,7],[2,7,3],[0,4,6],[0,6,2],[1,3,7],[1,7,5]]
            self.anchors[id] = faces.map { ScanTriangle(a: vertices[$0[0]], b: vertices[$0[1]], c: vertices[$0[2]]) }
            self.coverage.support(confirmed: self.cloud.confirmed, occupied: self.cloud.cells.count)
            self.stats.tracking = .normal
            self.stats.stable = true
            self.stats.dimensionsMm = extent * 2000
            self.stats.pointCount = self.cloud.cells.count
            self.stats.timeUs = Int64(tick * 125000)
            self.update(ScanUpdate(telemetry: self.stats, coverage: self.coverage, surface: self.surface()))
            tick += 1
            if tick == 73 { self.timer?.cancel() }
        }
        timer.resume()
    }
    #endif
}

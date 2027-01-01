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
        let detail = metrics(image)
        return (detail.variance.map { $0 > 0 } ?? false, detail.highlights > 0.12)
    }

    static func metrics(_ image: CVPixelBuffer) -> (variance: Double?, highlights: Double) {
        CVPixelBufferLockBaseAddress(image, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(image, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddressOfPlane(image, 0) else { return (nil, 0) }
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
        guard count > 0 else { return (nil, 0) }
        return (max(0, squared / count - pow(sum / count, 2)), clipped / count)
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

final class WorldScanSession: NSObject, ARSessionDelegate {
    let session = ARSession()
    private let queue = DispatchQueue(label: "studio.plinth.world", qos: .userInitiated)
    private let motion = MotionSampler()
    private let folder: URL
    private let mode: ScanMode
    private let update: (ScanUpdate) -> Void
    private let failure: (Error) -> Void
    // The delegate owns tracking, gate and latest anchor revisions. Only the
    // serial writer mutates the archive, cloud and coverage during capture.
    private let io = DispatchQueue(label: "studio.plinth.world.io", qos: .userInitiated)
    private let slots = DispatchSemaphore(value: 4)
    private var anchors: [UUID: ARMeshAnchor] = [:]
    private var gate = FrameGate()
    private var startTime: Double?
    private var lastReport = -Double.infinity
    private var running = false
    private var frames: [ScanFrame] = []
    private var bytes = 0
    private var cloud = VoxelCloud()
    private var coverage = CoverageEngine()
    private var stats = SensorTelemetry()
    private var scanRadiusM: Float
    private var roi: ScanROI?
    private var lastPose: ScanPose?
    private var areaTarget = 0.0
    private var footprint = Set<SIMD3<Int32>>()
    #if targetEnvironment(simulator)
    private var timer: DispatchSourceTimer?
    private var simulatedFaces = [ScanTriangle]()
    #endif

    init(folder: URL, mode: ScanMode = .object, scanRadiusM: Float? = nil,
         update: @escaping (ScanUpdate) -> Void, failure: @escaping (Error) -> Void) {
        self.folder = folder
        self.mode = mode
        self.scanRadiusM = max(0.10, min(3.0, scanRadiusM ?? ScanROI.defaultRadius(for: mode)))
        self.update = update
        self.failure = failure
        super.init()
        session.delegateQueue = queue
        session.delegate = self
    }

    func setScanRadius(_ radiusM: Float) {
        let clamped = max(0.10, min(3.0, radiusM))
        io.async {
            guard abs(self.scanRadiusM - clamped) > 1e-4 else { return }
            self.scanRadiusM = clamped
            guard var current = self.roi else { return }
            let shrank = clamped < current.radiusM
            current.radiusM = clamped
            self.roi = current
            if shrank {
                self.cloud.prune(to: current)
                self.footprint = self.footprint.filter { cell in
                    let p = (ScanPoint(Float(cell.x), Float(cell.y), Float(cell.z)) + ScanPoint(repeating: 0.5)) * 0.01
                    return current.contains(p)
                }
                self.areaTarget = min(self.areaTarget, max(0.005, Double(clamped * clamped) * 1.5))
                self.stats.pointCount = self.cloud.cells.count
                self.stats.dimensionsMm = self.cloud.box.map { ScaleCalibration.dimensions($0) } ?? .zero
                self.coverage.support(confirmed: self.cloud.confirmed, occupied: self.cloud.cells.count)
            }
            self.update(ScanUpdate(telemetry: self.stats, coverage: self.coverage, roi: current))
        }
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
            if ARWorldTrackingConfiguration.supportsSceneReconstruction(.mesh) {
                config.sceneReconstruction = .mesh
            }
            let hd = ARWorldTrackingConfiguration.supportedVideoFormats.filter {
                $0.framesPerSecond == 60 && (1280...1920).contains($0.imageResolution.width)
            }
            if let format = hd.max(by: { $0.imageResolution.width < $1.imageResolution.width }) {
                config.videoFormat = format
            }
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
                #if !targetEnvironment(simulator)
                let snapshotAnchors = Array(self.anchors.values)
                #endif
                self.io.async {
                    #if targetEnvironment(simulator)
                    let rawFaces = self.simulatedFaces
                    #else
                    let rawFaces = snapshotAnchors.flatMap { BinarySTLWriter.triangles($0) }
                    #endif
                    let activeROI: ScanROI?
                    if let locked = self.roi {
                        activeROI = locked
                    } else if let pose = self.lastPose {
                        let fallbackZ: Float = self.mode == .area ? 1.0 : 0.5
                        activeROI = ScanROI(center: pose.world(ScanPoint(0, 0, fallbackZ)), radiusM: self.scanRadiusM)
                    } else {
                        activeROI = nil
                    }
                    let faces = activeROI.map { $0.clip(rawFaces) } ?? rawFaces
                    if let activeROI { self.cloud.prune(to: activeROI) }
                    var surface = ScanSurface(points: self.cloud.cells.values.map(\.point), triangles: faces)
                    if let box = ScaleCalibration.bounds(surface) {
                        surface.modelBounds = box
                        self.coverage.rebin(around: box.center)
                    }
                    continuation.resume(returning: CapturedScan(frames: self.frames, surface: surface,
                                                               coverage: self.coverage, gravity: ScanPoint(0, -1, 0)))
                }
            }
        }
    }

    func session(_ session: ARSession, didAdd anchors: [ARAnchor]) { collect(anchors) }
    func session(_ session: ARSession, didUpdate anchors: [ARAnchor]) { collect(anchors) }
    func session(_ session: ARSession, didRemove anchors: [ARAnchor]) {
        guard running else { return }
        for anchor in anchors { self.anchors[anchor.identifier] = nil }
    }
    private func collect(_ changes: [ARAnchor]) {
        guard running else { return }
        for case let anchor as ARMeshAnchor in changes {
            anchors[anchor.identifier] = anchor.geometry.faces.count > 0 ? anchor : nil
        }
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
        guard running else { return }
        let stamp = frame.timestamp
        guard stamp.isFinite else { return }
        if startTime == nil { startTime = stamp }
        let time = Int64((stamp - (startTime ?? stamp)) * 1e6)
        let camera = frame.camera, pose = ScanPose.optical(camera.transform)
        let tracking: Tracking
        switch camera.trackingState {
        case .normal: tracking = .normal
        case .limited: tracking = .limited
        default: tracking = .lost
        }
        let k = camera.intrinsics, image = frame.capturedImage
        let rgb = ScanIntrinsics(width: CVPixelBufferGetWidth(image), height: CVPixelBufferGetHeight(image),
                                 fx: k.columns.0.x, fy: k.columns.1.y, cx: k.columns.2.x, cy: k.columns.2.y)
        let focal = max(rgb.fx, rgb.fy), exposure = camera.exposureDuration
        let motionReading = motion.quality(at: stamp, focalPixels: focal, exposure: exposure)
        let depth = frame.sceneDepth
        var buffers: (CVPixelBuffer, CVPixelBuffer)?
        var validDepth = 0
        if tracking == .normal, gate.isNovel(pose), let depth, let confidence = depth.confidenceMap,
           slots.wait(timeout: .now()) == .success {
            let valid = Self.countDepth(depth.depthMap, confidence)
            if valid >= FrameGate.minimumDepthPixels,
               let z = Self.copyBuffer(depth.depthMap), let q = Self.copyBuffer(confidence) {
                validDepth = valid
                buffers = (z, q)
            } else { slots.signal() }
        }
        let report = stamp - lastReport >= 0.1
        let detail = buffers != nil || report ? CameraImage.metrics(image) : (variance: nil, highlights: 0.0)
        // Update adjacent-pose velocity on every tick, even between keyframes.
        let decision = gate.evaluate(time: stamp, tracking: tracking, pose: pose, validDepth: validDepth,
                                     imuSpeed: motionReading?.speed, exposure: exposure, focalPixels: Double(focal),
                                     width: rgb.width, laplacian: detail.variance, highlightFraction: detail.highlights)
        if !decision.acceptDepth, buffers != nil { slots.signal(); buffers = nil }
        guard report || buffers != nil else { return }
        if report { lastReport = stamp }
        let pair = buffers
        let color = decision.saveRGB ? Self.copyBuffer(image) : nil
        let gravity = motionReading?.worldGravity(camera: camera.transform)
        let light = frame.lightEstimate.map { Double($0.ambientIntensity) }
        let pressure = motion.pressurePa, hasMesh = !anchors.isEmpty, lidar = depth != nil
        // Capture only owned copies and value types. No ARFrame or pooled ARKit
        // pixel buffer may be held while the encoder or filesystem is busy.
        io.async {
            defer { if pair != nil { self.slots.signal() } }
            autoreleasepool {
                self.lastPose = pose
                self.stats.timeUs = time
                self.stats.tracking = tracking
                self.stats.hasMesh = hasMesh
                self.stats.lidarActive = lidar
                self.stats.glare = decision.glare
                self.stats.stable = !decision.warnSpeed
                self.stats.angularSpeedRadS = decision.speed
                self.stats.accelerationRMS = motionReading?.accelerationRMS
                self.stats.lightIntensity = light
                self.stats.pressurePa = pressure
                self.stats.thermalState = ProcessInfo.processInfo.thermalState
                var valid = 0, pixels = 0
                if let pair, self.frames.count < 2048, self.bytes < 450 * 1024 * 1024 {
                    do {
                        let name = String(format: "f%06d", self.frames.count)
                        let d = try self.save(pair.0, pair.1, color, rgb, pose, name, time)
                        valid = d.valid
                        pixels = d.pixels
                        var photo: ScanRGB?
                        if let color, let jpg = try? CameraImage.jpeg(color),
                           (try? jpg.write(to: self.folder.appendingPathComponent(name + ".jpg"))) != nil {
                            self.bytes += jpg.count
                            photo = ScanRGB(path: name + ".jpg", timeUs: time, intrinsics: rgb, rgbToWorld: pose)
                        } else { self.stats.rejectedBlurryFrames += 1 }
                        self.bytes += pixels * 3
                        self.frames.append(ScanFrame(timeUs: time, tracking: .normal, cameraToWorld: pose, depth: d.depth,
                                                     rgb: photo, gravity: gravity, angularSpeedRadS: decision.speed, pressurePa: pressure))
                        self.stats.acceptedKeyframes = self.frames.count
                        self.stats.pointCount = self.cloud.cells.count
                        if let box = self.cloud.box { self.stats.dimensionsMm = ScaleCalibration.dimensions(box) }
                        self.coverage.support(confirmed: self.cloud.confirmed, occupied: self.cloud.cells.count)
                    } catch {
                        self.queue.async {
                            guard self.running else { return }
                            self.stop()
                            self.failure(error)
                        }
                        return
                    }
                }
                self.coverage.observe(tracking: tracking, validDepth: valid, depthPixels: pixels)
                if report || (pair != nil && self.frames.count == 1) {
                    self.update(ScanUpdate(telemetry: self.stats, coverage: self.coverage, roi: self.roi))
                }
            }
        }
    }

    // Stop counting as soon as the gate has sufficient support. The writer
    // computes the full frame fraction while it serializes the samples.
    private static func countDepth(_ depth: CVPixelBuffer, _ confidence: CVPixelBuffer) -> Int {
        let w = CVPixelBufferGetWidth(depth), h = CVPixelBufferGetHeight(depth)
        guard CVPixelBufferGetWidth(confidence) == w, CVPixelBufferGetHeight(confidence) == h,
              [kCVPixelFormatType_DepthFloat32, kCVPixelFormatType_OneComponent32Float].contains(CVPixelBufferGetPixelFormatType(depth)),
              CVPixelBufferGetPixelFormatType(confidence) == kCVPixelFormatType_OneComponent8 else { return 0 }
        CVPixelBufferLockBaseAddress(depth, .readOnly)
        CVPixelBufferLockBaseAddress(confidence, .readOnly)
        defer {
            CVPixelBufferUnlockBaseAddress(depth, .readOnly)
            CVPixelBufferUnlockBaseAddress(confidence, .readOnly)
        }
        guard let z = CVPixelBufferGetBaseAddress(depth), let q = CVPixelBufferGetBaseAddress(confidence) else { return 0 }
        var count = 0
        for y in 0..<h {
            let row = (z + y * CVPixelBufferGetBytesPerRow(depth)).assumingMemoryBound(to: Float.self)
            let flags = (q + y * CVPixelBufferGetBytesPerRow(confidence)).assumingMemoryBound(to: UInt8.self)
            for x in 0..<w where flags[x] == 1 || flags[x] == 2 {
                let units = (row[x] * 10000).rounded()
                if units >= 1 && units <= 65535 { count += 1 }
                if count == FrameGate.minimumDepthPixels { return count }
            }
        }
        return count
    }

    private static func copyBuffer(_ source: CVPixelBuffer) -> CVPixelBuffer? {
        var result: CVPixelBuffer?
        guard CVPixelBufferCreate(nil, CVPixelBufferGetWidth(source), CVPixelBufferGetHeight(source),
                                  CVPixelBufferGetPixelFormatType(source), nil, &result) == kCVReturnSuccess,
              let copy = result else { return nil }
        CVPixelBufferLockBaseAddress(source, .readOnly)
        CVPixelBufferLockBaseAddress(copy, [])
        defer {
            CVPixelBufferUnlockBaseAddress(copy, [])
            CVPixelBufferUnlockBaseAddress(source, .readOnly)
        }
        let planar = CVPixelBufferIsPlanar(source)
        for i in 0..<max(1, CVPixelBufferGetPlaneCount(source)) {
            guard let src = planar ? CVPixelBufferGetBaseAddressOfPlane(source, i) : CVPixelBufferGetBaseAddress(source),
                  let dst = planar ? CVPixelBufferGetBaseAddressOfPlane(copy, i) : CVPixelBufferGetBaseAddress(copy) else { return nil }
            let h = planar ? CVPixelBufferGetHeightOfPlane(source, i) : CVPixelBufferGetHeight(source)
            let a = planar ? CVPixelBufferGetBytesPerRowOfPlane(source, i) : CVPixelBufferGetBytesPerRow(source)
            let b = planar ? CVPixelBufferGetBytesPerRowOfPlane(copy, i) : CVPixelBufferGetBytesPerRow(copy)
            if a == b { memcpy(dst, src, h * a) }
            else { for y in 0..<h { memcpy(dst + y*b, src + y*a, min(a, b)) } }
        }
        CVBufferPropagateAttachments(source, copy)
        return copy
    }

    private func save(_ depth: CVPixelBuffer, _ confidence: CVPixelBuffer, _ image: CVPixelBuffer?,
                      _ rgb: ScanIntrinsics, _ pose: ScanPose, _ name: String, _ time: Int64) throws
    -> (depth: ScanDepth, valid: Int, pixels: Int) {
        let w = CVPixelBufferGetWidth(depth), h = CVPixelBufferGetHeight(depth)
        let k = rgb.resized(w, h)
        let buffers: [CVPixelBuffer] = [depth, confidence, image].compactMap { $0 }
        for buffer in buffers { CVPixelBufferLockBaseAddress(buffer, .readOnly) }
        defer { for buffer in buffers { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) } }
        guard let zBase = CVPixelBufferGetBaseAddress(depth), let cBase = CVPixelBufferGetBaseAddress(confidence),
              CVPixelBufferGetWidth(confidence) == w, CVPixelBufferGetHeight(confidence) == h else {
            throw ScanError("Invalid depth buffers.")
        }
        let zStride = CVPixelBufferGetBytesPerRow(depth)
        let cStride = CVPixelBufferGetBytesPerRow(confidence)
        let depthAt: (Int, Int) -> Float = { x, y in
            (zBase + y * zStride).assumingMemoryBound(to: Float.self)[x]
        }
        let confidenceAt: (Int, Int) -> UInt8 = { x, y in
            (cBase + y * cStride).assumingMemoryBound(to: UInt8.self)[x]
        }
        var axial = [UInt16](repeating: 0, count: w*h), conf = Data(count: w*h)
        var samples = [(Int, Int, Float, UInt8)]()
        var valid = 0
        for y in 0..<h {
            let row = (zBase + y * zStride).assumingMemoryBound(to: Float.self)
            let flags = (cBase + y * cStride).assumingMemoryBound(to: UInt8.self)
            for x in 0..<w {
                let z = row[x], index = y*w+x, q = flags[x]
                let units = (z * 10000).rounded()
                guard z.isFinite, units >= 1, units <= 65535, q <= 2 else { continue }
                axial[index] = UInt16(units).littleEndian
                conf[index] = q
                guard q > 0 else { continue }
                valid += 1
                // Preserve every pixel in the archive. Filter flying pixels and subsample for guidance cloud.
                if valid <= 20 || (x % 3 == 0 && y % 3 == 0) {
                    if DepthFilter.isStableDepth(x: x, y: y, width: w, height: h, depthAt: depthAt) {
                        samples.append((x, y, z, q))
                    }
                }
            }
        }
        guard valid >= FrameGate.minimumDepthPixels else { throw ScanError("Invalid depth data.") }
        if let median = ScanROI.estimateDepth(width: w, height: h, mode: mode,
                                              depthAt: depthAt, confidenceAt: confidenceAt) {
            stats.depthMedianMm = Double(median) * 1000
            if roi == nil {
                // Lock the Foreground Object ROI from the central 20% reticle median depth.
                let locked = ScanROI(center: pose.world(ScanPoint(0, 0, median)), radiusM: scanRadiusM)
                roi = locked
                let viewArea = Double(median * median * Float(w * h) / (2 * k.fx * k.fy))
                areaTarget = max(0.005, min(viewArea, Double(locked.radiusM * locked.radiusM) * 1.5))
            }
        } else if roi == nil {
            let fallbackZ: Float = mode == .area ? 1.0 : 0.5
            let locked = ScanROI(center: pose.world(ScanPoint(0, 0, fallbackZ)), radiusM: scanRadiusM)
            roi = locked
            let viewArea = Double(fallbackZ * fallbackZ * Float(w * h) / (2 * k.fx * k.fy))
            areaTarget = max(0.005, min(viewArea, Double(locked.radiusM * locked.radiusM) * 1.5))
        }
        let activeROI = roi ?? ScanROI(center: pose.translationM, radiusM: scanRadiusM)
        let center = activeROI.center
        // Keep footprint and live point cloud strictly inside the active ROI volume,
        // allowing flat tabletop parts (e.g. a phone) to fill 100% coverage across a 360° orbit.
        let radiusSquared = min(Float(1.15 * areaTarget / .pi), activeROI.radiusM * activeROI.radiusM)
        for (x, y, z, q) in samples {
            let p = pose.world(k.project(x, y, z))
            guard activeROI.contains(p) else { continue }
            if simd_distance_squared(p, center) <= radiusSquared, footprint.count < 300_000 {
                footprint.insert(SIMD3<Int32>((p / 0.01).rounded(.down)))
            }
            if cloud.cells.count < 180_000 {
                let color = image.map { CameraImage.color($0, x: (2*x+1)*rgb.width/(2*w), y: (2*y+1)*rgb.height/(2*h)) }
                    ?? ScanPoint(repeating: 0.7)
                cloud.add(p, color: color, confidence: q, frame: frames.count, roi: activeROI)
            }
        }
        coverage.area(camera: pose.translationM, center: center, squareMeters: Double(footprint.count) * 0.0001, target: areaTarget)
        let descriptor = ScanDepth(path: name + ".d16", timeUs: time, source: .lidar, intrinsics: k,
                                   confidence: ScanConfidence(path: name + ".c8"))
        try axial.withUnsafeBytes { try Data($0).write(to: folder.appendingPathComponent(descriptor.path)) }
        try conf.write(to: folder.appendingPathComponent(name + ".c8"))
        return (descriptor, valid, w*h)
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
        var samples = [(ScanPoint, ScanPoint)]()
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
                samples.append((p, rgb))
            }
        }
        let decision = gate.evaluate(time: Double(tick) / 8, tracking: .normal, pose: pose,
                                     validDepth: samples.count, imuSpeed: nil, exposure: 1.0/480,
                                     focalPixels: Double(k.fx), width: k.width, laplacian: 1, highlightFraction: 0)
        stats.angularSpeedRadS = decision.speed
        stats.stable = !decision.warnSpeed
        stats.lidarActive = true
        coverage.observe(tracking: .normal, validDepth: samples.count, depthPixels: axial.count)
        guard decision.acceptDepth else { return }
        if roi == nil { roi = ScanROI(center: .zero, radiusM: scanRadiusM) }
        let activeROI = roi ?? ScanROI(center: .zero, radiusM: scanRadiusM)
        for (p, rgb) in samples {
            guard activeROI.contains(p) else { continue }
            cloud.add(p, color: rgb, confidence: 2, frame: tick, roi: activeROI)
            footprint.insert(SIMD3<Int32>((p / 0.01).rounded(.down)))
        }
        coverage.area(camera: eye, center: .zero, squareMeters: Double(footprint.count) * 0.0001, target: 0.03)
        let space = CGColorSpaceCreateDeviceRGB()
        let image = CIImage(bitmapData: rgba, bytesPerRow: k.width * 4, size: CGSize(width: k.width, height: k.height),
                            format: .RGBA8, colorSpace: space)
        let name = String(format: "f%06d", tick)
        let t = Int64(tick * 125000)
        var color: ScanRGB?
        if decision.saveRGB, let jpg = CameraImage.context.jpegRepresentation(of: image, colorSpace: space) {
            try jpg.write(to: folder.appendingPathComponent(name + ".jpg"))
            color = ScanRGB(path: name + ".jpg", timeUs: t, intrinsics: k, rgbToWorld: pose)
        }
        try axial.withUnsafeBytes { try Data($0).write(to: folder.appendingPathComponent(name + ".d16")) }
        try confidence.write(to: folder.appendingPathComponent(name + ".c8"))
        let d = ScanDepth(path: name + ".d16", timeUs: t, source: .lidar, intrinsics: k, confidence: ScanConfidence(path: name + ".c8"))
        frames.append(ScanFrame(timeUs: t, tracking: .normal, cameraToWorld: pose, depth: d, rgb: color, gravity: ScanPoint(0,-1,0)))
        stats.acceptedKeyframes = frames.count
    }

    private func simulate() {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        self.timer = timer
        var tick = 0
        timer.schedule(deadline: .now(), repeating: .milliseconds(125))
        timer.setEventHandler { [weak self] in
            guard let self, self.running else { return }
            let a = Float(tick) * .pi / 36 + 0.1
            let e = Float(tick) * 0.005 + 0.12
            let p = ScanPoint(cos(a)*cos(e), sin(e), -sin(a)*cos(e))
            let extent = ScanPoint(0.06, 0.04, 0.03)
            let index = tick
            self.io.async { self.simulateTick(eye: p * 0.38, extent: extent, tick: index) }
            tick += 1
            if tick == 73 { self.timer?.cancel() }
        }
        timer.resume()
    }

    private func simulateTick(eye: ScanPoint, extent: ScanPoint, tick: Int) {
        do { try syntheticFrame(eye: eye, extent: extent, tick: tick) }
        catch {
            queue.async { self.stop(); self.failure(error) }
            return
        }
        if simulatedFaces.isEmpty {
            let vertices = (0..<8).map { (v: Int) -> ScanPoint in
                ScanPoint(v & 1 == 0 ? -1 : 1, v & 2 == 0 ? -1 : 1, v & 4 == 0 ? -1 : 1) * extent
            }
            let faces = [[0,2,3],[0,3,1],[4,5,7],[4,7,6],[0,1,5],[0,5,4],[2,6,7],[2,7,3],[0,4,6],[0,6,2],[1,3,7],[1,7,5]]
            simulatedFaces = faces.map { ScanTriangle(a: vertices[$0[0]], b: vertices[$0[1]], c: vertices[$0[2]]) }
        }
        coverage.support(confirmed: cloud.confirmed, occupied: cloud.cells.count)
        stats.tracking = .normal
        stats.hasMesh = true
        stats.dimensionsMm = extent * 2000
        stats.pointCount = cloud.cells.count
        stats.timeUs = Int64(tick * 125000)
        update(ScanUpdate(telemetry: stats, coverage: coverage,
                          surface: tick == 0 ? ScanSurface(triangles: simulatedFaces) : nil,
                          roi: roi))
    }
    #endif
}

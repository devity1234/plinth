import AVFoundation
import CoreMedia
import Foundation
import simd

// AVFoundation supplies absolute range but no world tracking. Keep one synchronized
// surface in its own fixed camera basis. Never stack frames from different viewpoints.
final class TrueDepthSession: NSObject, AVCaptureDataOutputSynchronizerDelegate {
    let session = AVCaptureSession()
    private let queue = DispatchQueue(label: "studio.plinth.macro", qos: .userInitiated)
    private let video = AVCaptureVideoDataOutput()
    private let depth = AVCaptureDepthDataOutput()
    private var sync: AVCaptureDataOutputSynchronizer?
    private let motion = MotionSampler()
    private var device: AVCaptureDevice?
    private let folder: URL
    private let update: (ScanUpdate) -> Void
    private let failure: (Error) -> Void
    private var startTime: Double?
    private var last = -1.0, lastSnapshot = -12.0
    private var latest: Sample?
    private var active = false
    private var coverage = CoverageEngine()
    private var stats = SensorTelemetry()

    private struct Calibration: Codable {
        let intrinsics: ScanIntrinsics
        let center: [Double]
        let lookup: Data
        let inverse: Data?
    }

    private struct Sample {
        let image: Data
        let axial: Data
        let calibration: Calibration
        let k: ScanIntrinsics
        let points: [ColoredPoint]
        let time, depthTime: Int64
        let speed, pressure: Double?
    }

    init(folder: URL, update: @escaping (ScanUpdate) -> Void, failure: @escaping (Error) -> Void) {
        self.folder = folder
        self.update = update
        self.failure = failure
    }

    func start() {
        queue.async {
            do {
                guard let camera = AVCaptureDevice.default(.builtInTrueDepthCamera, for: .video, position: .front) else {
                    throw ScanError("This device has no front TrueDepth camera.")
                }
                self.device = camera
                let input = try AVCaptureDeviceInput(device: camera)
                self.session.beginConfiguration()
                self.session.sessionPreset = .inputPriority
                guard self.session.canAddInput(input) else { throw ScanError("Cannot open the front camera.") }
                self.session.addInput(input)
                self.video.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange]
                self.video.alwaysDiscardsLateVideoFrames = true
                self.depth.isFilteringEnabled = false
                for output: AVCaptureOutput in [self.video, self.depth] {
                    guard self.session.canAddOutput(output) else { throw ScanError("Depth capture is unavailable.") }
                    self.session.addOutput(output)
                    for connection in output.connections where connection.isVideoMirroringSupported {
                        connection.automaticallyAdjustsVideoMirroring = false
                        connection.isVideoMirrored = false
                    }
                }
                let formats = camera.formats.filter { format in
                    CMVideoFormatDescriptionGetDimensions(format.formatDescription).width <= 1920 &&
                    !format.supportedDepthDataFormats.isEmpty
                }
                guard let format = formats.max(by: { Self.width($0) < Self.width($1) }),
                      let range = format.supportedDepthDataFormats.max(by: { Self.width($0) < Self.width($1) }) else {
                    throw ScanError("No synchronized TrueDepth format.")
                }
                try camera.lockForConfiguration()
                camera.activeFormat = format
                camera.activeDepthDataFormat = range
                camera.unlockForConfiguration()
                self.session.commitConfiguration()
                self.sync = AVCaptureDataOutputSynchronizer(dataOutputs: [self.video, self.depth])
                self.sync?.setDelegate(self, queue: self.queue)
                self.motion.start()
                self.active = true
                self.session.startRunning()
            } catch { self.failure(error) }
        }
    }

    private static func width(_ format: AVCaptureDevice.Format) -> Int32 {
        CMVideoFormatDescriptionGetDimensions(format.formatDescription).width
    }

    private func stop() {
        active = false
        motion.stop()
        if session.isRunning { session.stopRunning() }
    }

    func cancel() { queue.async { self.stop() } }

    func dataOutputSynchronizer(_ synchronizer: AVCaptureDataOutputSynchronizer,
                                didOutputSynchronizedDataCollection collection: AVCaptureSynchronizedDataCollection) {
        guard active, let device,
              let color = collection.synchronizedData(for: video) as? AVCaptureSynchronizedSampleBufferData,
              let range = collection.synchronizedData(for: depth) as? AVCaptureSynchronizedDepthData,
              !color.sampleBufferWasDropped, !range.depthDataWasDropped,
              let image = CMSampleBufferGetImageBuffer(color.sampleBuffer) else { return }
        let time = CMSampleBufferGetPresentationTimeStamp(color.sampleBuffer).seconds
        let depthTime = range.timestamp.seconds
        guard time.isFinite, depthTime.isFinite, time - last >= 0.15 else { return }
        last = time
        if startTime == nil { startTime = min(time, depthTime) }
        let map = range.depthData.converting(toDepthDataType: kCVPixelFormatType_DepthFloat32)
        guard map.depthDataAccuracy == .absolute, let calibration = map.cameraCalibrationData,
              let lookup = calibration.lensDistortionLookupTable, lookup.count >= 8 else {
            stop()
            failure(ScanError("Absolute depth and lens calibration are required."))
            return
        }
        let ref = calibration.intrinsicMatrixReferenceDimensions, matrix = calibration.intrinsicMatrix
        let original = ScanIntrinsics(width: Int(ref.width), height: Int(ref.height), fx: matrix.columns.0.x,
                                      fy: matrix.columns.1.y, cx: matrix.columns.2.x, cy: matrix.columns.2.y)
        let center = calibration.lensDistortionCenter
        let metadata = Calibration(intrinsics: original, center: [Double(center.x), Double(center.y)],
                                   lookup: lookup, inverse: calibration.inverseLensDistortionLookupTable)
        let buffer = map.depthDataMap
        let w = CVPixelBufferGetWidth(buffer), h = CVPixelBufferGetHeight(buffer)
        let k = original.resized(w, h)
        let iw = CVPixelBufferGetWidth(image), ih = CVPixelBufferGetHeight(image)
        let sx = Float(w) / Float(ref.width), sy = Float(h) / Float(ref.height)
        let cx = Float(center.x), cy = Float(center.y)
        let radius = hypot(max(cx, Float(ref.width)-cx), max(cy, Float(ref.height)-cy))
        let table = lookup.withUnsafeBytes { Array($0.bindMemory(to: Float.self)) }
        let quality = motion.quality(at: time, focalPixels: original.resized(iw, ih).fx, exposure: device.exposureDuration.seconds)
        let detail = CameraImage.quality(image)
        var axial = [UInt16](repeating: 0, count: w*h)
        var points: [ColoredPoint] = []
        var ranges: [Float] = []
        CVPixelBufferLockBaseAddress(buffer, .readOnly)
        CVPixelBufferLockBaseAddress(image, .readOnly)
        defer {
            CVPixelBufferUnlockBaseAddress(buffer, .readOnly)
            CVPixelBufferUnlockBaseAddress(image, .readOnly)
        }
        guard let base = CVPixelBufferGetBaseAddress(buffer) else { return }
        // Rectified output -> native distorted source. Preserve holes and discontinuities.
        for y in 0..<h {
            let dy = (Float(y) + 0.5) / sy - cy
            for x in 0..<w {
                let dx = (Float(x) + 0.5) / sx - cx
                let index = min(1, hypot(dx, dy) / radius) * Float(table.count - 1)
                let lo = min(table.count - 2, Int(index))
                let magnification = 1 + table[lo] + (index - Float(lo)) * (table[lo+1] - table[lo])
                let u = Int(floor((cx + dx*magnification) * sx))
                let v = Int(floor((cy + dy*magnification) * sy))
                guard u >= 0, u < w, v >= 0, v < h else { continue }
                let row = base + v * CVPixelBufferGetBytesPerRow(buffer)
                let z = row.assumingMemoryBound(to: Float.self)[u]
                guard z >= 0.175, z <= 0.300 else { continue }
                axial[y*w+x] = UInt16((z * 10000).rounded()).littleEndian
                if x % 2 == 0 && y % 2 == 0 {
                    ranges.append(z)
                    let rgb = CameraImage.color(image, x: (2*u+1)*iw/(2*w), y: (2*v+1)*ih/(2*h))
                    let p = k.project(x, y, z)
                    points.append(ColoredPoint(position: ScanPoint(p.x, p.z, -p.y), color: rgb, confidence: 0.5))
                }
            }
        }
        let surface = ScanSurface(points: points)
        stats.timeUs = Int64((time - (startTime ?? time)) * 1e6)
        stats.tracking = .unposed
        stats.stable = quality?.stable == true && !device.isAdjustingFocus && detail.sharp
        stats.glare = detail.glare
        stats.angularSpeedRadS = quality?.speed
        stats.accelerationRMS = quality?.accelerationRMS
        stats.pressurePa = motion.pressurePa
        stats.thermalState = ProcessInfo.processInfo.thermalState
        stats.pointCount = points.count
        stats.depthMedianMm = ranges.isEmpty ? nil : Double(ranges.sorted()[ranges.count/2]) * 1000
        if let box = ScaleCalibration.bounds(surface) { stats.dimensionsMm = ScaleCalibration.dimensions(box) }
        coverage.observe(tracking: .unposed, validDepth: axial.reduce(0) { $0 + ($1 > 0 ? 1 : 0) }, depthPixels: w*h)
        if !stats.stable { stats.rejectedBlurryFrames += 1 }
        if stats.stable, !detail.glare, points.count >= 100, let jpg = try? CameraImage.jpeg(image) {
            latest = Sample(image: jpg, axial: axial.withUnsafeBytes { Data($0) }, calibration: metadata,
                            k: k, points: points, time: stats.timeUs,
                            depthTime: Int64((depthTime - (startTime ?? depthTime)) * 1e6),
                            speed: quality?.speed, pressure: stats.pressurePa)
            stats.acceptedKeyframes = 1
        }
        let snapshot = time - lastSnapshot >= 12 ? try? CameraImage.jpeg(image, maxEdge: 768) : nil
        if snapshot != nil { lastSnapshot = time }
        update(ScanUpdate(telemetry: stats, coverage: coverage, surface: surface, snapshot: snapshot))
    }

    func finish() async throws -> CapturedScan {
        try await withCheckedThrowingContinuation { continuation in
            queue.async {
                guard let sample = self.latest else {
                    continuation.resume(throwing: ScanError("Hold still 175–300 mm from the part until a sharp frame is accepted."))
                    return
                }
                self.stop()
                do { continuation.resume(returning: try self.export(sample)) }
                catch { continuation.resume(throwing: error) }
            }
        }
    }

    private func export(_ sample: Sample) throws -> CapturedScan {
        let k = sample.k, w = k.width, h = k.height
        var faces: [ScanTriangle] = []
        sample.axial.withUnsafeBytes { bytes in
            let z = bytes.bindMemory(to: UInt16.self)
            func point(_ i: Int) -> ScanPoint? {
                guard z[i] != 0 else { return nil }
                let p = k.project(i % w, i / w, Float(UInt16(littleEndian: z[i])) / 10000)
                return ScanPoint(p.x, p.z, -p.y)
            }
            func add(_ i: Int, _ j: Int, _ l: Int) {
                guard let a = point(i), let b = point(j), let c = point(l),
                      max(abs(a.z-b.z), abs(b.z-c.z), abs(c.z-a.z)) < 0.002 else { return }
                faces.append(ScanTriangle(a: a, b: b, c: c))
            }
            for y in 0..<(h-1) {
                for x in 0..<(w-1) {
                    let i = y*w+x
                    add(i, i+w, i+1)
                    add(i+1, i+w, i+w+1)
                }
            }
        }
        guard !faces.isEmpty else { throw ScanError("No connected macro surface.") }
        try JSONEncoder().encode(sample.calibration).write(to: folder.appendingPathComponent("lens.json"))
        try sample.image.write(to: folder.appendingPathComponent("f000000.jpg"))
        try sample.axial.write(to: folder.appendingPathComponent("f000000.d16"))
        // In this local Z-up basis optical right/down/forward are +X/-Z/+Y.
        let rotation = simd_quatf(angle: -.pi / 2, axis: ScanPoint(1,0,0))
        let pose = ScanPose(quaternionXyzw: rotation.vector)
        let depth = ScanDepth(path: "f000000.d16", timeUs: sample.depthTime, source: .trueDepth, intrinsics: k)
        let rgb = ScanRGB(path: "f000000.jpg", timeUs: sample.time)
        let frame = ScanFrame(timeUs: sample.time, tracking: .limited, cameraToWorld: pose, depth: depth,
                              rgb: rgb, angularSpeedRadS: sample.speed, pressurePa: sample.pressure)
        return CapturedScan(frames: [frame], surface: ScanSurface(points: sample.points, triangles: faces), coverage: coverage)
    }
}

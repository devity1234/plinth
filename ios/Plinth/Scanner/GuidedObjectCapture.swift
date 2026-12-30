#if os(iOS) && !targetEnvironment(simulator)
import CoreImage
import Foundation
import ImageIO
import ModelIO
import RealityKit
import SwiftUI
import simd

@available(iOS 17.0, *)
@MainActor
final class GuidedObjectCapture {
    let session = ObjectCaptureSession()
    private var reconstruction: PhotogrammetrySession?
    private var observer: Task<Void, Never>?
    private let folder: URL
    private let images: URL
    private var flipped = false
    private var cancelled = false
    private var lastShot = 0
    private var lastSnapshot = -Double.infinity
    private var coverage = CoverageEngine()
    private let startTime = ProcessInfo.processInfo.systemUptime
    var onUpdate: ((ScanUpdate) -> Void)?
    var onStatus: ((String, Int, Bool, Bool, Bool, [String]) -> Void)?
    var onFailure: ((Error) -> Void)?
    var preview: AnyView { AnyView(ObjectCaptureView(session: session)) }

    init(folder: URL) {
        self.folder = folder
        images = folder.appendingPathComponent("Originals", isDirectory: true)
    }

    func start() throws {
        try FileManager.default.createDirectory(at: images, withIntermediateDirectories: true)
        session.start(imagesDirectory: images, configuration: .init())
        observer = Task { [weak self] in
            while !Task.isCancelled {
                guard let self, !self.cancelled else { return }
                if case .failed(let error) = self.session.state { self.onFailure?(error); return }
                let warnings = self.session.feedback.map { String(describing: $0) }
                let state = self.session.state
                self.onStatus?(String(describing: state), self.session.numberOfShotsTaken,
                               state == .capturing && !self.session.feedback.contains(.objectNotFlippable),
                               self.session.userCompletedScanPass, self.flipped, warnings)
                if state == .completed { return }
                if state == .capturing, self.session.numberOfShotsTaken > self.lastShot {
                    await self.readLatestShot()
                }
                try? await Task.sleep(nanoseconds: 200_000_000)
            }
        }
    }

    private func readLatestShot() async {
        let now = ProcessInfo.processInfo.systemUptime
        let requested = session.numberOfShotsTaken
        guard let reading = await Self.readImage(in: images, snapshot: now - lastSnapshot >= 12),
              !cancelled, session.state == .capturing else { return }
        lastShot = requested
        if reading.jpeg != nil { lastSnapshot = now }
        var stats = SensorTelemetry()
        stats.timeUs = Int64((now - startTime) * 1e6)
        stats.acceptedKeyframes = requested
        switch session.cameraTracking {
        case .normal: stats.tracking = .normal
        case .limited: stats.tracking = .limited
        default: stats.tracking = .lost
        }
        stats.stable = !session.feedback.contains(.movingTooFast)
        coverage.observe(tracking: stats.tracking)
        if let relative = reading.relative, stats.tracking == .normal {
            // Flipped captures have a different tracking origin. Only use them
            // for provisional dial guidance until reconstruction registers them.
            let p = ScanPoint(relative.x, flipped ? -abs(relative.y) : relative.y, relative.z)
            coverage.record(camera: p, center: .zero)
        }
        onUpdate?(ScanUpdate(telemetry: stats, coverage: coverage, snapshot: reading.jpeg))
    }

    private nonisolated static func readImage(in folder: URL, snapshot: Bool) async -> (relative: ScanPoint?, jpeg: Data?)? {
        guard let files = try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: [.contentModificationDateKey]),
              let url = files.filter({ ["heic", "heif", "jpg"].contains($0.pathExtension.lowercased()) })
                .max(by: { $0.lastPathComponent < $1.lastPathComponent }) else { return nil }
        var relative: ScanPoint?
        if #available(iOS 18.0, *), let sample = try? await PhotogrammetrySample(contentsOf: url),
           let box = sample.boundingBox, let camera = sample.camera {
            let delta = camera.transform.columns.3 - box.columns.3
            relative = ScanPoint(delta.x, delta.y, delta.z)
        }
        guard snapshot, let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return (relative, nil) }
        let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
                                        kCGImageSourceCreateThumbnailWithTransform: true,
                                        kCGImageSourceThumbnailMaxPixelSize: 768]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return (relative, nil) }
        let jpg = CameraImage.context.jpegRepresentation(of: CIImage(cgImage: image), colorSpace: CGColorSpaceCreateDeviceRGB())
        return (relative, jpg)
    }

    func detect() -> Bool { session.state == .ready && session.startDetecting() }
    func capture() { if session.state == .detecting { session.startCapturing() } }

    func nextPass(flip: Bool) {
        guard session.state == .capturing, session.userCompletedScanPass else { return }
        if flip {
            guard !session.feedback.contains(.objectNotFlippable) else { return }
            flipped = true
            coverage.beginFlippedPass()
            session.beginNewScanPassAfterFlip()
        } else {
            session.beginNewScanPass()
        }
    }

    func cancel() {
        cancelled = true
        observer?.cancel()
        reconstruction?.cancel()
        if session.state != .completed { session.cancel() }
    }

    func finish(progress: @escaping (Double) -> Void) async throws -> CapturedScan {
        guard session.state == .capturing || session.state == .completed else {
            throw ScanError("Detect the bounding box and take a pass first.")
        }
        if session.state == .capturing { session.finish() }
        while session.state != .completed {
            if case .failed(let error) = session.state { throw error }
            try Task.checkCancellation()
            if cancelled { throw CancellationError() }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
        let usdz = folder.appendingPathComponent("f000001.usdz")
        let worker = try PhotogrammetrySession(input: images)
        reconstruction = worker
        defer { reconstruction = nil }
        try worker.process(requests: [.modelFile(url: usdz, detail: .reduced), .poses, .pointCloud])
        var cameras: [Int: ScanPose] = [:]
        var points: [ColoredPoint] = []
        var modelFraction = 0.0
        progress(0)
        for try await output in worker.outputs {
            try Task.checkCancellation()
            switch output {
            case .requestProgress(let request, let fraction):
                if case .modelFile = request {
                    modelFraction = max(modelFraction, fraction)
                    progress(100 * modelFraction)
                }
            case .requestComplete(_, .poses(let poses)):
                for (id, pose) in poses.posesBySample {
                    cameras[id] = ScanPose(translationM: pose.translation, quaternionXyzw: pose.rotation.vector)
                }
                try JSONEncoder().encode(cameras).write(to: folder.appendingPathComponent("poses.json"))
            case .requestComplete(_, .pointCloud(let cloud)):
                points = cloud.points.prefix(180_000).map { sample in
                    let c = sample.color
                    let color = ScanPoint(Float(c.x), Float(c.y), Float(c.z)) / 255
                    return ColoredPoint(position: sample.position, color: color, confidence: 0.5)
                }
            case .requestError(.pointCloud, _): break
            case .requestError(_, let error): throw error
            case .processingCancelled: throw CancellationError()
            case .processingComplete:
                progress(100)
                if #available(iOS 18.0, *) { try await Self.preserveMetadata(in: images) }
                let sparse = points
                let (surface, supported, occupied) = try await Task.detached(priority: .userInitiated) {
                    let asset = MDLAsset(url: usdz)
                    let faces = try BinarySTLWriter.triangles(asset)
                    // Count mesh voxels independently supported by reconstructed feature tracks.
                    func cell(_ point: ScanPoint) -> SIMD3<Int32> {
                        SIMD3<Int32>((point / 0.003).rounded(.down))
                    }
                    let tracks = Set(sparse.map { cell($0.position) })
                    var vertices = Set<SIMD3<Int32>>()
                    for face in faces {
                        vertices.insert(cell(face.a))
                        vertices.insert(cell(face.b))
                        vertices.insert(cell(face.c))
                    }
                    return (ScanSurface(points: sparse, triangles: faces), tracks.intersection(vertices).count, vertices.count)
                }.value
                guard let box = ScaleCalibration.bounds(surface) else { throw ScanError("Empty reconstruction.") }
                var coverage = CoverageEngine()
                if flipped { coverage.beginFlippedPass() }
                coverage.record(cameras: cameras.keys.sorted().compactMap { cameras[$0]?.translationM }, center: box.center)
                coverage.support(confirmed: supported, occupied: occupied)
                return CapturedScan(surface: surface, coverage: coverage, gravity: ScanPoint(0, -1, 0), usdz: usdz)
            default: break
            }
        }
        throw ScanError("Reconstruction ended without a model.")
    }

    @available(iOS 18.0, *)
    private nonisolated static func preserveMetadata(in directory: URL) async throws {
        // HEIC originals retain their auxiliary depth, masks and full camera metadata.
        // These private sidecars never enter the strict v1 payload.
        let contents = try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)
        for url in contents where ["heic", "heif", "jpg"].contains(url.pathExtension.lowercased()) {
            try Task.checkCancellation()
            let sample = try await PhotogrammetrySample(contentsOf: url)
            var record: [String: Any] = ["id": sample.id]
            record["scanPass"] = sample.scanPassID
            if let camera = sample.camera {
                let k = camera.intrinsics, t = camera.transform
                record["intrinsics"] = [k.columns.0, k.columns.1, k.columns.2].map { [$0.x, $0.y, $0.z] }
                record["cameraTransform"] = [t.columns.0, t.columns.1, t.columns.2, t.columns.3].map { [$0.x, $0.y, $0.z, $0.w] }
            }
            if let g = sample.gravity { record["gravity"] = [g.x, g.y, g.z] }
            if PropertyListSerialization.propertyList(sample.metadata, isValidFor: .binary) { record["metadata"] = sample.metadata }
            let bytes = try PropertyListSerialization.data(fromPropertyList: record, format: .binary, options: 0)
            try bytes.write(to: url.appendingPathExtension("plist"), options: .atomic)
        }
    }
}
#endif

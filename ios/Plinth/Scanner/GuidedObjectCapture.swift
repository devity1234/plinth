#if os(iOS) && !targetEnvironment(simulator)
import Foundation
import ModelIO
import RealityKit
import SceneKit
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
    private let checkpoints: URL
    private var passStart = 0
    private var lastShot = 0
    private var passID = UUID()
    private var reading: Task<Void, Never>?
    private var attempt = 0
    private var modelURL: URL?
    private var lastComplete = false
    private var awaitingNewPass = false
    private var coverage = CoverageEngine()
    private let startTime = ProcessInfo.processInfo.systemUptime
    var onUpdate: ((ScanUpdate) -> Void)?
    var onStatus: ((GuidedPhase, Int, Bool, Bool, Bool, [String]) -> Void)?
    var onFailure: ((Error) -> Void)?
    var preview: AnyView { AnyView(ObjectCaptureView(session: session)) }

    var pointCloudPreview: AnyView { AnyView(ObjectCapturePointCloudView(session: session)) }
    var canRetryReconstruction: Bool { !cancelled && session.state == .completed && reconstruction == nil }

    init(folder: URL) {
        self.folder = folder
        checkpoints = folder.appendingPathComponent("Checkpoints", isDirectory: true)
        images = folder.appendingPathComponent("Originals", isDirectory: true)
    }

    func start() throws {
        for directory in [images, checkpoints] {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            guard FileManager.default.isWritableFile(atPath: directory.path) else {
                throw ScanError("Camera storage is unavailable.")
            }
        }
        var configuration = ObjectCaptureSession.Configuration()
        configuration.checkpointDirectory = checkpoints
        configuration.isOverCaptureEnabled = false
        session.start(imagesDirectory: images, configuration: configuration)
        observer = Task { [weak self] in
            while !Task.isCancelled {
                guard let self, !self.cancelled else { return }
                let state = self.session.state
                let phase = Self.mapPhase(state)
                if case .failed(let error) = state {
                    self.onStatus?(.failed, self.session.numberOfShotsTaken, false, false, self.flipped, [])
                    self.onFailure?(error)
                    return
                }
                let warnings = Self.mapWarnings(self.session.feedback)
                if !self.session.userCompletedScanPass { self.awaitingNewPass = false }
                let complete = self.session.userCompletedScanPass && !self.awaitingNewPass
                self.onStatus?(phase, self.session.numberOfShotsTaken,
                               phase == .capturing && !self.session.feedback.contains(.objectNotFlippable),
                               complete, self.flipped, warnings)
                if phase == .completed { return }
                if phase == .capturing {
                    let count = self.session.numberOfShotsTaken
                    if count != self.lastShot || complete != self.lastComplete {
                        self.lastComplete = complete
                        self.report()
                    }
                    if count > self.lastShot && self.reading == nil {
                        self.lastShot = count
                        let id = self.passID, folder = self.images
                        self.reading = Task { [weak self] in
                            let relative = await Self.readImage(in: folder)
                            guard let self, self.passID == id, !Task.isCancelled else { return }
                            self.reading = nil
                            if let relative, Self.mapPhase(self.session.state) == .capturing { self.report(relative) }
                        }
                    }
                }
                try? await Task.sleep(nanoseconds: 150_000_000)
            }
        }
    }

    private static func mapPhase(_ state: ObjectCaptureSession.CaptureState) -> GuidedPhase {
        switch state {
        case .initializing: return .initializing
        case .ready: return .ready
        case .detecting: return .detecting
        case .capturing: return .capturing
        case .finishing: return .finishing
        case .completed: return .completed
        case .failed: return .failed
        @unknown default: return .initializing
        }
    }

    private static func mapWarnings(_ feedback: Set<ObjectCaptureSession.Feedback>) -> [String] {
        let ordered: [(ObjectCaptureSession.Feedback, String)] = [
            (.movingTooFast, "Move more slowly"),
            (.environmentTooDark, "Add more light"),
            (.environmentLowLight, "Add more light"),
            (.objectTooClose, "Move farther away"),
            (.objectTooFar, "Move closer"),
            (.outOfFieldOfView, "Keep the part in view"),
        ]
        var seen = Set<String>()
        var result: [String] = []
        for (item, message) in ordered where feedback.contains(item) {
            if seen.insert(message).inserted { result.append(message) }
        }
        return result
    }

    private func report(_ relative: ScanPoint? = nil) {
        var stats = SensorTelemetry()
        stats.timeUs = Int64((ProcessInfo.processInfo.systemUptime - startTime) * 1e6)
        stats.acceptedKeyframes = session.numberOfShotsTaken
        switch session.cameraTracking {
        case .normal: stats.tracking = .normal
        case .limited: stats.tracking = .limited
        default: stats.tracking = .lost
        }
        stats.stable = !session.feedback.contains(.movingTooFast)
        if relative == nil { coverage.observe(tracking: stats.tracking) }
        let camera = relative.map { ScanPoint($0.x, flipped ? -abs($0.y) : $0.y, $0.z) }
        coverage.guided(shots: max(0, stats.acceptedKeyframes - passStart),
                        complete: session.userCompletedScanPass && !awaitingNewPass,
                        camera: stats.tracking == .normal ? camera : nil)
        onUpdate?(ScanUpdate(telemetry: stats, coverage: coverage))
    }

    private nonisolated static func readImage(in folder: URL) async -> ScanPoint? {
        guard #available(iOS 18.0, *),
              let files = try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil),
              let url = files.filter({ ["heic", "heif", "jpg"].contains($0.pathExtension.lowercased()) })
                .max(by: { $0.lastPathComponent < $1.lastPathComponent }),
              let sample = try? await PhotogrammetrySample(contentsOf: url),
              let box = sample.boundingBox, let camera = sample.camera else { return nil }
        let delta = camera.transform.columns.3 - box.columns.3
        return ScanPoint(delta.x, delta.y, delta.z)
    }

    func resetDetection() { if Self.mapPhase(session.state) == .detecting { session.resetDetection() } }
    func detect() -> Bool { Self.mapPhase(session.state) == .ready && session.startDetecting() }
    func capture() { if Self.mapPhase(session.state) == .detecting { session.startCapturing() } }

    func beginNewScanPass() { nextPass(flip: false) }
    func beginNewScanPassAfterFlip() { nextPass(flip: true) }

    private func nextPass(flip: Bool) {
        guard session.state == .capturing, session.userCompletedScanPass, !awaitingNewPass else { return }
        if flip && session.feedback.contains(.objectNotFlippable) { return }
        awaitingNewPass = true
        passStart = session.numberOfShotsTaken
        lastShot = passStart
        passID = UUID()
        lastComplete = false
        reading?.cancel()
        reading = nil
        coverage.beginGuidedPass(flipped: flip)
        if flip {
            flipped = true
            session.beginNewScanPassAfterFlip()
        } else {
            session.beginNewScanPass()
        }
        report()
    }

    func cancel() {
        cancelled = true
        observer?.cancel()
        reading?.cancel()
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
        return try await retryReconstruction(progress: progress)
    }

    func retryReconstruction(progress: @escaping (Double) -> Void = { _ in }) async throws -> CapturedScan {
        guard canRetryReconstruction else { throw ScanError("Wait for capture to finish.") }
        try Task.checkCancellation()
        progress(0)
        // Never overwrite a previous attempt. A failed extraction can be retried
        // against the original USDZ without requiring another capture pass.
        attempt += 1
        let usdz = modelURL ?? folder.appendingPathComponent(String(format: "f%06d.usdz", attempt))
        if modelURL == nil {
            var configuration = PhotogrammetrySession.Configuration()
            configuration.checkpointDirectory = checkpoints
            let worker = try PhotogrammetrySession(input: images, configuration: configuration)
            reconstruction = worker
            defer { reconstruction = nil }
            try worker.process(requests: [.modelFile(url: usdz, detail: .reduced)])
            var highWater = 0.0
            outputs: for try await output in worker.outputs {
                try Task.checkCancellation()
                if cancelled { throw CancellationError() }
                switch output {
                case .requestProgress(_, let fraction):
                    highWater = max(highWater, min(95, 95 * fraction))
                    progress(highWater)
                case .requestComplete(_, .modelFile(let url)):
                    modelURL = url
                case .requestError(_, let error): throw error
                case .processingCancelled: throw CancellationError()
                case .processingComplete: break outputs
                default: break
                }
            }
        }
        try Task.checkCancellation()
        guard !cancelled else { throw CancellationError() }
        progress(95)
        let url = modelURL ?? usdz
        guard let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize, size > 0 else {
            modelURL = nil
            throw ScanError("Reconstruction ended without a model. Retry with the saved photos.")
        }
        progress(96)
        let surface = try await Task.detached(priority: .userInitiated) {
            let asset = MDLAsset(url: url)
            let faces = try BinarySTLWriter.triangles(asset)
            var surface = ScanSurface(triangles: faces, usdzURL: url)
            surface.modelBounds = ScaleCalibration.bounds(surface)
            if surface.modelBounds == nil, let scene = try? SCNScene(url: url, options: nil) {
                let fallbackFaces = BinarySTLWriter.triangles(scene.rootNode)
                if !fallbackFaces.isEmpty {
                    surface = ScanSurface(triangles: fallbackFaces, usdzURL: url)
                    surface.modelBounds = ScaleCalibration.bounds(surface)
                }
                if surface.modelBounds == nil, let bounds = BinarySTLWriter.sceneBounds(scene.rootNode), bounds.valid {
                    surface.modelBounds = bounds
                }
            }
            return surface
        }.value
        try Task.checkCancellation()
        guard !cancelled else { throw CancellationError() }
        guard surface.modelBounds != nil else {
            modelURL = nil
            throw ScanError("The model could not be read. Retry with the saved photos.")
        }
        modelURL = url
        progress(99)
        if #available(iOS 18.0, *) {
            let directory = images
            Task.detached(priority: .utility) { try? await Self.preserveMetadata(in: directory) }
        }
        progress(100)
        return CapturedScan(surface: surface, coverage: coverage, gravity: ScanPoint(0, -1, 0), usdz: url)
    }

    @available(iOS 18.0, *)
    private nonisolated static func preserveMetadata(in directory: URL) async throws {
        // HEIC originals retain their auxiliary depth, masks and full camera metadata.
        // These private sidecars never enter the strict v1 payload.
        let contents = try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)
        for url in contents where ["heic", "heif", "jpg"].contains(url.pathExtension.lowercased()) {
            try Task.checkCancellation()
            guard let sample = try? await PhotogrammetrySample(contentsOf: url) else { continue }
            var record: [String: Any] = ["id": sample.id]
            record["scanPass"] = sample.scanPassID
            if let camera = sample.camera {
                let k = camera.intrinsics, t = camera.transform
                record["intrinsics"] = [k.columns.0, k.columns.1, k.columns.2].map { [$0.x, $0.y, $0.z] }
                record["cameraTransform"] = [t.columns.0, t.columns.1, t.columns.2, t.columns.3].map { [$0.x, $0.y, $0.z, $0.w] }
            }
            if let g = sample.gravity { record["gravity"] = [g.x, g.y, g.z] }
            if PropertyListSerialization.propertyList(sample.metadata, isValidFor: .binary) { record["metadata"] = sample.metadata }
            if let bytes = try? PropertyListSerialization.data(fromPropertyList: record, format: .binary, options: 0) {
                try? bytes.write(to: url.appendingPathExtension("plist"), options: .atomic)
            }
        }
    }
}
#endif

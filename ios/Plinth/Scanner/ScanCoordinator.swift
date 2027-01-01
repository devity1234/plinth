import ARKit
import AVFoundation
import SwiftUI
import UIKit
import simd

@MainActor
final class ScanCoordinator: ObservableObject {
    enum Phase: String {
        case setup, capturing, reconstructing, inspecting, saving, saved, uploading, processing, done
    }

    let capabilities = ScanCapabilities()
    @Published var isPresented = false
    @Published private(set) var phase: Phase = .setup
    @Published var mode: ScanMode = .object
    @Published var goal: BuildGoal = .cloneMesh
    @Published var title = ""
    @Published var prompt = ""
    @Published var allowCoach = false
    @Published var preferGuided = true
    @Published var fit: ScanFit?
    @Published var display: ScanDisplay = .rgb
    @Published var pins: [ScanPoint] = [] {
        didSet { if pins != oldValue { calibration = nil } }
    }
    @Published private(set) var calibration: CaliperCalibration?
    @Published private(set) var telemetry = SensorTelemetry()
    @Published private(set) var coverage = CoverageEngine()
    @Published private(set) var coach = CoachFeedback()
    @Published private(set) var surface = ScanSurface()
    @Published private(set) var guidedPreview: AnyView?
    @Published private(set) var canRetryReconstruction = false
    @Published private(set) var guidedPhase: GuidedPhase = .initializing
    @Published private(set) var guidedDetectTip: String?
    @Published private(set) var canFlip = false
    @Published private(set) var passComplete = false
    @Published private(set) var flipped = false
    @Published var scanRadiusM: Float = ScanROI.defaultRadius(for: .object) {
        didSet {
            let clamped = max(0.10, min(3.0, scanRadiusM))
            if abs(clamped - scanRadiusM) > 1e-4 {
                scanRadiusM = clamped
                return
            }
            world?.setScanRadius(clamped)
            if var roi = activeROI, abs(roi.radiusM - clamped) > 1e-4 {
                roi.radiusM = clamped
                activeROI = roi
            }
        }
    }
    @Published private(set) var activeROI: ScanROI?
    @Published private(set) var reconstructionPct = 0.0
    @Published private(set) var uploadPct = 0.0
    @Published private(set) var serverProgress: ScanProgress?
    @Published private(set) var savedScans: [SavedScan] = []
    @Published private(set) var currentScan: SavedScan?
    @Published private(set) var targetURL: URL?
    @Published var problem: String?
    @Published var landedDesignId: String?

    var arSession: ARSession? {
        #if targetEnvironment(simulator)
        return nil
        #else
        return world?.session
        #endif
    }
    var macroSession: AVCaptureSession? { macro?.session }
    var previewUsdzURL: URL? { captured?.usdz }
    var pointCloudPreview: AnyView? {
        #if os(iOS) && !targetEnvironment(simulator)
        if #available(iOS 17.0, *) { return (guided as? GuidedObjectCapture)?.pointCloudPreview }
        #endif
        return nil
    }
    var canFinish: Bool {
        guard phase == .capturing else { return false }
        if guided != nil { return guidedMachine.canFinish }
        return telemetry.acceptedKeyframes > 0 || telemetry.hasMesh || !surface.triangles.isEmpty
    }
    var scannedAreaSqM: Double { coverage.scannedAreaSqM }
    var coveragePct: Double { coverage.captureCoveragePct }
    var dimensionsMm: ScanPoint { telemetry.dimensionsMm * Float(calibration?.scaleFactor ?? 1) }
    var measuredMm: Double? { pins.count == 2 ? Double(simd_distance(pins[0], pins[1])) * 1000 : nil }
    var bounds: ScanBounds? { manifest?.bounds }
    var calibrationWarnings: [String] { calibration.map(ScaleCalibration.warnings) ?? [] }

    private var world: WorldScanSession?
    private var macro: TrueDepthSession?
    private var guided: AnyObject?
    private var guidedMachine = GuidedStateMachine()
    private var manifest: ScanManifest?
    private var captured: CapturedScan?
    private var folder: URL?
    private var home: Home?
    private var target: ScanTarget?
    private var transport: ScanTransport?
    private var transportID: String?
    private var useWeb = false
    private var captureCoachConsent = false
    private var generation = UUID()
    private var operation: Task<Void, Never>?
    private var historyRoot: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Scans", isDirectory: true)
    }

    init() {
        let folders = (try? FileManager.default.contentsOfDirectory(at: historyRoot, includingPropertiesForKeys: nil)) ?? []
        for dir in folders {
            guard let data = try? Data(contentsOf: dir.appendingPathComponent("history.json")),
                  var saved = try? JSONDecoder().decode(SavedScan.self, from: data), dir.lastPathComponent == saved.id else { continue }
            // The iOS container prefix may change after an update or restore.
            saved.bundleURL = dir.appendingPathComponent("scan.zip")
            if let mesh = saved.previewMeshURL { saved.previewMeshURL = dir.appendingPathComponent(mesh.lastPathComponent) }
            if FileManager.default.fileExists(atPath: saved.bundleURL.path) { savedScans.append(saved) }
        }
        savedScans.sort { $0.date > $1.date }
    }

    func setHome(_ home: Home?) {
        self.home = home
        guard !useWeb, phase != .uploading, phase != .processing else { return }
        // A different paired computer must never inherit a scan in progress.
        if let home, target == nil || target?.token == home.token || phase == .setup {
            setTarget(ScanTarget(home: home))
        } else if home == nil, phase == .setup { setTarget(nil) }
    }

    func usePairedComputer() {
        useWeb = false
        setTarget(home.map(ScanTarget.init(home:)))
    }

    func useWebLink(_ link: String, bearer: String? = nil) {
        do {
            let choice = try ScanTarget(web: link, bearer: bearer)
            useWeb = true
            setTarget(choice)
            problem = nil
        } catch { problem = error.localizedDescription }
    }

    private func setTarget(_ next: ScanTarget?) {
        guard target != next else { return }
        transport = nil
        transportID = nil
        target = next
        targetURL = next?.base
    }

    func canLand(in home: Home) -> Bool { !useWeb && target?.token == home.token }

    private func connection(for id: String) throws -> ScanTransport {
        guard let target else { throw ScanError("Choose a paired computer or HTTPS scan link.") }
        if let transport, transportID == id { return transport }
        let connection = ScanTransport(target: target)
        transport = connection
        transportID = id
        return connection
    }

    func startQuick(mode: ScanMode) {
        guard phase == .setup, operation == nil else { return }
        self.mode = mode
        preferGuided = true
        start()
    }

    func start() {
        guard phase == .setup, operation == nil else { return }
        problem = nil
        let run = generation
        operation = Task {
            defer { if run == generation { operation = nil } }
            #if !targetEnvironment(simulator)
            guard await AVCaptureDevice.requestAccess(for: .video) else {
                problem = "Allow camera access in Settings to scan."
                return
            }
            #endif
            guard run == generation else { return }
            do { try beginCapture(run) } catch { problem = error.localizedDescription }
        }
    }

    private func beginCapture(_ run: UUID) throws {
        captureCoachConsent = allowCoach
        let sensors: [Sensor]
        #if !targetEnvironment(simulator)
        let useGuided = mode == .object && preferGuided && capabilities.guidedObject && capabilities.reconstruction
        if useGuided { sensors = [.objectCapture, .rgb] }
        else {
            var available: [Sensor]
            if mode == .macro {
                guard capabilities.trueDepth else { throw ScanError("A front TrueDepth camera is required.") }
                available = [.trueDepth, .rgb]
            } else {
                guard capabilities.lidar || capabilities.meshReconstruction else { throw ScanError("This mode requires LiDAR or guided capture.") }
                available = [.lidar, .rgb]
            }
            if capabilities.motion { available.append(.imu) }
            if capabilities.barometer { available.append(.barometer) }
            sensors = available
        }
        #else
        sensors = [.lidar, .rgb]
        #endif
        let draft = ScanManifest(device: capabilities.device, sensors: sensors, mode: mode, buildGoal: goal, prompt: prompt,
                                 bounds: ScanBounds(min: .zero, max: .zero))
        let directory = historyRoot.appendingPathComponent(draft.captureId, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true,
                                                attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication])
        manifest = draft
        folder = directory
        guidedMachine = GuidedStateMachine()
        syncGuidedState()
        activeROI = nil
        scanRadiusM = ScanROI.defaultRadius(for: mode)
        let update: (ScanUpdate) -> Void = { [weak self] value in
            Task { @MainActor in
                guard let self, self.generation == run, self.phase == .capturing else { return }
                self.receive(value)
            }
        }
        let fail: (Error) -> Void = { [weak self] error in
            Task { @MainActor in
                guard let self, self.generation == run else { return }
                self.problem = error.localizedDescription
            }
        }
        #if os(iOS) && !targetEnvironment(simulator)
        if #available(iOS 17.0, *), useGuided {
            let object = GuidedObjectCapture(folder: directory)
            object.onFailure = fail
            object.onUpdate = update
            object.onStatus = { [weak self] state, count, flip, complete, flipped, warnings in
                guard let self, self.generation == run else { return }
                self.guidedMachine.sync(phase: state, shots: count, flippable: flip,
                                        userCompletedPass: complete, flipped: flipped, warnings: warnings)
                self.syncGuidedState()
                self.telemetry.acceptedKeyframes = count
                self.coach.readyToFinish = self.canFinish
                self.coach.warnings = warnings
                self.coach.coachingTip = self.passComplete ? "Pass complete. Change height or finish." : "Follow the capture dial."
            }
            try object.start()
            guided = object
            guidedPreview = object.preview
        } else if mode == .macro {
            let front = TrueDepthSession(folder: directory, update: update, failure: fail)
            macro = front
            front.start()
        } else {
            world = WorldScanSession(folder: directory, mode: mode, scanRadiusM: scanRadiusM, update: update, failure: fail)
            world?.start()
        }
        #else
        world = WorldScanSession(folder: directory, mode: mode, scanRadiusM: scanRadiusM, update: update, failure: fail)
        world?.start()
        #endif
        phase = .capturing
    }

    private func syncGuidedState() {
        guidedPhase = guidedMachine.phase
        canFlip = guidedMachine.canFlip
        passComplete = guidedMachine.passComplete
        flipped = guidedMachine.flipped
        guidedDetectTip = guidedMachine.detectTip
    }

    func startDetecting() {
        #if os(iOS) && !targetEnvironment(simulator)
        if #available(iOS 17.0, *), let object = guided as? GuidedObjectCapture {
            let started = object.detect()
            guidedMachine.noteDetectResult(started)
            syncGuidedState()
            if !started {
                UINotificationFeedbackGenerator().notificationOccurred(.warning)
            }
        }
        #endif
    }

    func resetDetection() {
        #if os(iOS) && !targetEnvironment(simulator)
        if #available(iOS 17.0, *), let object = guided as? GuidedObjectCapture {
            object.resetDetection()
            guidedMachine.noteResetDetection()
            syncGuidedState()
        }
        #endif
    }

    func startCapturing() {
        #if os(iOS) && !targetEnvironment(simulator)
        if #available(iOS 17.0, *), let object = guided as? GuidedObjectCapture {
            object.capture()
            guidedMachine.noteStartCapturing()
            syncGuidedState()
        }
        #endif
    }

    func beginNewScanPass(afterFlip: Bool = false) {
        #if os(iOS) && !targetEnvironment(simulator)
        if #available(iOS 17.0, *), let object = guided as? GuidedObjectCapture {
            if guidedMachine.noteBeginNextPass(flip: afterFlip) {
                syncGuidedState()
            }
            if afterFlip { object.beginNewScanPassAfterFlip() } else { object.beginNewScanPass() }
        }
        #endif
    }

    func beginNewScanPassAfterFlip() { beginNewScanPass(afterFlip: true) }

    private func receive(_ value: ScanUpdate) {
        telemetry = value.telemetry
        coverage = value.coverage
        if let surface = value.surface { self.surface = surface }
        if let roi = value.roi, roi != activeROI { activeROI = roi }
        if guided != nil {
            coach.completeness = Int(coveragePct)
            coach.readyToFinish = canFinish
            return
        }
        let t = telemetry, grid = coverage.grid
        let blur = Double(t.rejectedBlurryFrames) / Double(max(1, t.acceptedKeyframes + t.rejectedBlurryFrames))
        var local = CoachFeedback()
        local.completeness = Int(coveragePct)
        var score = 2 * (1 - blur), weight = 2.0
        if let tracking = grid.trackingFraction { score += 4 * tracking; weight += 4 }
        if let depth = grid.validDepthFraction { score += 3 * depth; weight += 3 }
        local.quality = Int(100 * score / weight)
        if let guidance = coverage.guidance {
            local.missingAngles = [guidance.direction]
            local.coachingTip = guidance.direction
        }
        if !t.stable { local.coachingTip = "Hold still and let the camera focus." }
        if let speed = t.angularSpeedRadS, speed > 0.8 {
            local.warnings.append("Move more slowly.")
            local.coachingTip = "Slow your turn and keep the part in view."
        }
        if t.glare { local.warnings.append("Reduce glare with diffuse light.") }
        if t.tracking != .normal && mode != .macro { local.warnings.append("Wait for tracking to recover.") }
        if mode == .macro { local.coachingTip = "Hold 175–300 mm away. Only the latest sharp surface is saved." }
        local.readyToFinish = canFinish
        coach = local
    }

    func finish() {
        guard canFinish else {
            if phase == .capturing {
                problem = guided == nil ? "Capture a surface first." : "Take at least 10 photos or complete the pass."
            }
            return
        }
        reconstruct()
    }

    func retryReconstruction() {
        guard canRetryReconstruction, phase == .reconstructing, operation == nil else { return }
        reconstruct()
    }

    private func reconstruct() {
        canRetryReconstruction = false
        problem = nil
        reconstructionPct = 0
        if guided != nil {
            guidedMachine.noteBeginFinish()
            guidedMachine.noteReconstructionStarted()
            syncGuidedState()
        }
        phase = .reconstructing
        let run = generation
        operation = Task {
            defer { if run == generation { operation = nil } }
            do {
                let result = try await finishEngine()
                guard run == generation else { return }
                guard var box = result.surface.modelBounds ?? ScaleCalibration.bounds(result.surface) else {
                    throw ScanError("No measurable 3D surface. Start a new scan and capture more angles.")
                }
                // v1 bounds must have positive extent, including a single planar depth view.
                for i in 0..<3 where box.min[i] == box.max[i] {
                    box.min[i] -= 0.00005
                    box.max[i] += 0.00005
                }
                guard box.valid else { throw ScanError("Invalid reconstruction bounds.") }
                reconstructionPct = 100
                captured = result
                surface = result.surface
                coverage = result.coverage
                if !result.frames.isEmpty { telemetry.acceptedKeyframes = result.frames.count }
                telemetry.pointCount = result.surface.points.count
                telemetry.dimensionsMm = ScaleCalibration.dimensions(box)
                manifest?.bounds = box
                guidedMachine.noteReconstructionSucceeded()
                syncGuidedState()
                activeROI = nil
                guidedPreview = nil
                world = nil
                macro = nil
                guided = nil
                phase = .inspecting
            } catch {
                guard run == generation else { return }
                #if os(iOS) && !targetEnvironment(simulator)
                if #available(iOS 17.0, *), let object = guided as? GuidedObjectCapture,
                   object.canRetryReconstruction {
                    guidedMachine.noteCaptureCompleted()
                    guidedMachine.noteReconstructionFailed()
                    syncGuidedState()
                    canRetryReconstruction = true
                    problem = error.localizedDescription
                    return
                }
                #endif
                reset()
                problem = error.localizedDescription
            }
        }
    }

    private func finishEngine() async throws -> CapturedScan {
        if let world { return await world.finish() }
        if let macro { return try await macro.finish() }
        #if os(iOS) && !targetEnvironment(simulator)
        if #available(iOS 17.0, *), let object = guided as? GuidedObjectCapture {
            return try await object.finish { [weak self] value in self?.reconstructionPct = value }
        }
        #endif
        throw ScanError("No active capture.")
    }

    func calibrate(knownMm: Double) {
        guard pins.count == 2 else { problem = "Place two pins."; return }
        calibrate([.init(pointA: pins[0], pointB: pins[1], knownMm: knownMm)])
    }

    func calibrate(_ references: [ScaleCalibration.Reference]) {
        do {
            let result = try ScaleCalibration.lock(references)
            guard (0.25...4).contains(result.scaleFactor), result.measuredMm >= 0.1 else { throw ScanError("Check the scale and units.") }
            calibration = result
        } catch { problem = error.localizedDescription }
    }

    func save() {
        guard phase == .inspecting, var draft = manifest, let captured, let folder else { return }
        draft.buildGoal = goal
        draft.prompt = prompt
        draft.fit = goal == .buildAround ? fit : nil
        if draft.buildGoal == .buildAround {
            guard draft.fit != nil else { problem = "Choose a fit region, clearance and tolerance."; return }
        }
        draft.caliper = nil
        if let c = calibration {
            // v1 carries one anchor. Encode the fitted length on the first baseline.
            draft.caliper = ScanCaliper(pointA: c.pointA, pointB: c.pointB, knownMm: c.measuredMm * c.scaleFactor)
        }
        draft.keyframes = captured.frames
        draft.coverage = captured.coverage.grid
        draft.gravity = captured.gravity
        manifest = draft
        phase = .saving
        let run = generation
        let frozen = draft
        operation = Task {
            defer { if run == generation { operation = nil } }
            do {
                let (url, preview) = try await Task.detached(priority: .userInitiated) {
                    var manifest = frozen
                    var meshURL: URL?
                    if !captured.surface.triangles.isEmpty {
                        let file = folder.appendingPathComponent("f000000.stl")
                        do {
                            try BinarySTLWriter.write(captured.surface.triangles, to: file)
                            meshURL = file
                            manifest.meshes.append(ScanMesh(path: file.lastPathComponent))
                        } catch {
                            if captured.usdz == nil && captured.frames.isEmpty { throw error }
                        }
                    }
                    if let usdz = captured.usdz {
                        // The server evaluates USDZ in Z-up metres. Map that basis back to Y-up.
                        let q = simd_quatf(angle: -.pi / 2, axis: ScanPoint(1,0,0))
                        manifest.meshes.append(ScanMesh(path: usdz.lastPathComponent,
                                                       meshToWorld: ScanPose(quaternionXyzw: q.vector), metersPerUnit: nil))
                    }
                    return (try ScanBundleWriter.write(manifest, in: folder), captured.usdz ?? meshURL)
                }.value
                guard run == generation else { return }
                let saved = SavedScan(id: frozen.captureId, title: title.isEmpty ? frozen.mode.title : title, date: Date(),
                                      mode: frozen.mode, goal: frozen.buildGoal, dimensionsMm: dimensionsMm,
                                      keyframeCount: telemetry.acceptedKeyframes, coveragePct: coveragePct,
                                      bundleURL: url, previewMeshURL: preview, status: "Saved", allowCoach: captureCoachConsent)
                try persist(saved)
                phase = .saved
            } catch {
                guard run == generation else { return }
                problem = error.localizedDescription
                phase = .inspecting
            }
        }
    }

    private func persist(_ saved: SavedScan) throws {
        let file = saved.bundleURL.deletingLastPathComponent().appendingPathComponent("history.json")
        try JSONEncoder().encode(saved).write(to: file, options: .atomic)
        currentScan = saved
        savedScans.removeAll { $0.id == saved.id }
        savedScans.insert(saved, at: 0)
    }

    func upload(_ previous: SavedScan? = nil) {
        guard let saved = previous ?? currentScan, [.setup, .saved, .done].contains(phase) else { return }
        let run = generation
        phase = .uploading
        uploadPct = 0
        currentScan = saved
        serverProgress = nil
        problem = nil
        operation = Task {
            defer { if run == generation { operation = nil } }
            do {
                let client = try connection(for: saved.id)
                let file = saved.bundleURL.deletingLastPathComponent().appendingPathComponent("scan.json")
                let source = try JSONDecoder().decode(ScanManifest.self, from: Data(contentsOf: file))
                try await client.createSession(source, allowCoach: saved.allowCoach ?? false)
                try Task.checkCancellation()
                let receipt = try await client.uploadBundle(saved.bundleURL) { [weak self] pct in
                    Task { @MainActor in
                        guard let self, self.generation == run else { return }
                        self.uploadPct = pct
                    }
                }
                guard run == generation else { return }
                var committed = saved
                committed.uploadedDesignId = receipt.designId
                committed.status = receipt.state
                try persist(committed)
                phase = .processing
                if !useWeb { landedDesignId = receipt.designId }
                try await client.streamProgress { [weak self] event in
                    Task { @MainActor in
                        guard let self, self.generation == run else { return }
                        self.serverProgress = event
                        if var item = self.currentScan, ["review", "done", "failed", "cancelled"].contains(event.event) {
                            item.status = event.event
                            do { try self.persist(item) } catch { self.problem = error.localizedDescription }
                        }
                    }
                }
                if run == generation { phase = .done }
            } catch {
                guard run == generation else { return }
                problem = error.localizedDescription
                phase = .saved
            }
        }
    }

    func reset() {
        guard phase != .saving else { return }
        generation = UUID()
        operation?.cancel()
        operation = nil
        world?.cancel()
        macro?.cancel()
        #if os(iOS) && !targetEnvironment(simulator)
        if #available(iOS 17.0, *) { (guided as? GuidedObjectCapture)?.cancel() }
        #endif
        world = nil
        macro = nil
        guided = nil
        guidedPreview = nil
        guidedMachine = GuidedStateMachine()
        canRetryReconstruction = false
        syncGuidedState()
        activeROI = nil
        scanRadiusM = ScanROI.defaultRadius(for: mode)
        transport = nil
        transportID = nil
        currentScan = nil
        landedDesignId = nil
        captured = nil
        manifest = nil
        folder = nil
        pins = []
        fit = nil
        calibration = nil
        problem = nil
        title = ""
        prompt = ""
        allowCoach = false
        captureCoachConsent = false
        telemetry = SensorTelemetry()
        surface = ScanSurface()
        coverage = CoverageEngine()
        coach = CoachFeedback()
        uploadPct = 0
        reconstructionPct = 0
        serverProgress = nil
        phase = .setup
        if target?.invitation == true || !useWeb { usePairedComputer() }
    }
}

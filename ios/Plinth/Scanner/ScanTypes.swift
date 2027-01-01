import Foundation
import simd

typealias ScanPoint = SIMD3<Float>

enum ScanMode: String, CaseIterable, Codable, Identifiable {
    case object, area, macro
    var id: String { rawValue }
    var title: String {
        switch self {
        case .object: return "A part I can walk around"
        case .area: return "An area, like an engine bay"
        case .macro: return "Small part · TrueDepth macro"
        }
    }
}

enum BuildGoal: String, CaseIterable, Codable, Identifiable {
    case cloneMesh = "clone_mesh", cloneCad = "clone_cad", buildAround = "build_around"
    var id: String { rawValue }
}

struct SensorTelemetry {
    var tracking: Tracking = .lost
    var lidarActive = false
    var angularSpeedRadS: Double?
    var accelerationRMS: Double?
    var stable = false
    var lightIntensity: Double?
    var glare = false
    var thermalState = ProcessInfo.processInfo.thermalState
    var acceptedKeyframes = 0
    var rejectedBlurryFrames = 0
    var pointCount = 0
    var hasMesh = false
    var dimensionsMm = ScanPoint.zero
    var depthMedianMm: Double?
    var pressurePa: Double?
    var timeUs: Int64 = 0
}

struct CoachFeedback: Codable {
    var completeness = 0
    var quality = 0
    var missingAngles: [String] = []
    var warnings: [String] = []
    var coachingTip = "Move slowly and keep the part in view."
    var readyToFinish = false
    var source = "local"
    enum CodingKeys: String, CodingKey {
        case completeness, quality, missingAngles, warnings, coachingTip, readyToFinish
    }
}

struct CaliperCalibration: Codable {
    var pointA: ScanPoint
    var pointB: ScanPoint
    var knownMm: Double
    var measuredMm: Double
    var scaleFactor: Double
}

struct SavedScan: Codable, Identifiable {
    let id: String
    var title: String
    let date: Date
    let mode: ScanMode
    let goal: BuildGoal
    let dimensionsMm: ScanPoint
    let keyframeCount: Int
    let coveragePct: Double
    var bundleURL: URL
    var previewMeshURL: URL?
    var uploadedDesignId: String?
    var status: String
    var allowCoach: Bool?
}

struct ScanError: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

// Required nullable keys must survive encode/decode. Ordinary optional fields are omitted.
@propertyWrapper
struct ExplicitNull<Value: Codable>: Codable {
    var wrappedValue: Value?
    init(wrappedValue: Value?) { self.wrappedValue = wrappedValue }
    init(from decoder: Decoder) throws {
        wrappedValue = try decoder.singleValueContainer().decode(Value?.self)
    }
    func encode(to encoder: Encoder) throws {
        var value = encoder.singleValueContainer()
        try value.encode(wrappedValue)
    }
}

enum Sensor: String, Codable {
    case lidar, imu, barometer, rgb
    case objectCapture = "object_capture", trueDepth = "true_depth", arcoreRawDepth = "arcore_raw_depth"
}
enum Tracking: String, Codable { case normal, limited, lost, unposed }

struct ScanDevice: Codable {
    var platform = "ios"
    let model: String
    let osVersion: String
}

struct ScanBounds: Codable, Equatable {
    var min: ScanPoint
    var max: ScanPoint
    var center: ScanPoint { (min + max) / 2 }
    var valid: Bool { (0..<3).allSatisfy { min[$0] < max[$0] && min[$0] >= -1e6 && max[$0] <= 1e6 } }

    mutating func include(_ p: ScanPoint) {
        min = simd_min(min, p)
        max = simd_max(max, p)
    }
}

struct ScanPose: Codable {
    var translationM: ScanPoint = .zero
    var quaternionXyzw = SIMD4<Float>(0, 0, 0, 1)

    static func optical(_ camera: simd_float4x4) -> Self {
        let optical = camera * simd_float4x4(diagonal: SIMD4<Float>(1, -1, -1, 1))
        return Self(translationM: ScanPoint(optical.columns.3.x, optical.columns.3.y, optical.columns.3.z),
                    quaternionXyzw: simd_normalize(simd_quatf(optical).vector))
    }

    func world(_ point: ScanPoint) -> ScanPoint {
        simd_quatf(vector: quaternionXyzw).act(point) + translationM
    }
}

struct ScanIntrinsics: Codable {
    let width, height: Int
    let fx, fy, cx, cy: Float

    func resized(_ w: Int, _ h: Int) -> Self {
        let sx = Float(w) / Float(width), sy = Float(h) / Float(height)
        return Self(width: w, height: h, fx: fx * sx, fy: fy * sy,
                    cx: (cx + 0.5) * sx - 0.5, cy: (cy + 0.5) * sy - 0.5)
    }

    func project(_ x: Int, _ y: Int, _ z: Float) -> ScanPoint {
        ScanPoint((Float(x) - cx) * z / fx, (Float(y) - cy) * z / fy, z)
    }
}

struct ScanCoverage: Codable {
    var azimuthBins = 24
    var elevationBins = 8
    var hits = [Int](repeating: 0, count: 24 * 8)
    @ExplicitNull var validDepthFraction: Double? = nil
    @ExplicitNull var trackingFraction: Double? = nil
}

struct ScanCaliper: Codable {
    let pointA, pointB: ScanPoint
    let knownMm: Double
    var uncertaintyMm: Double?
}

struct ScanFit: Codable {
    var regions: [ScanBounds]
    var clearanceMm, toleranceMm: Double
    @ExplicitNull var insertionDirection: ScanPoint? = nil
}

struct ScanConfidence: Codable {
    let path: String
    var encoding = "arkit_012"
}
struct ScanDepth: Codable {
    let path: String
    let timeUs: Int64
    let source: Sensor
    let intrinsics: ScanIntrinsics
    var encoding = "u16le_z"
    var unitMm = 0.1
    var confidence: ScanConfidence?
}
struct ScanRGB: Codable {
    let path: String
    let timeUs: Int64
    var intrinsics: ScanIntrinsics?
    var rgbToWorld: ScanPose?
}
struct ScanFrame: Codable {
    let timeUs: Int64
    let tracking: Tracking
    var cameraToWorld: ScanPose?
    var depth: ScanDepth?
    var rgb: ScanRGB?
    var gravity: ScanPoint?
    var angularSpeedRadS: Double?
    var pressurePa: Double?
}
struct ScanMesh: Codable {
    let path: String
    var meshToWorld = ScanPose()
    @ExplicitNull var metersPerUnit: Double? = 1
}
struct ScanFile: Codable {
    let path: String
    let bytes: Int
    let sha256: String
}

struct ScanManifest: Codable {
    var schemaVersion = 1
    var captureId = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
    var capturedAt = ISO8601DateFormatter().string(from: Date())
    let device: ScanDevice
    let sensors: [Sensor]
    let mode: ScanMode
    var buildGoal: BuildGoal
    var prompt: String
    var world = "right_handed_m"
    @ExplicitNull var gravity: ScanPoint? = nil
    var bounds: ScanBounds
    @ExplicitNull var caliper: ScanCaliper? = nil
    var coverage = ScanCoverage()
    var keyframes: [ScanFrame] = []
    var meshes: [ScanMesh] = []
    var files: [ScanFile] = []
    var fit: ScanFit?

    var paths: [String] {
        meshes.map(\.path) + keyframes.flatMap { frame in
            [frame.rgb?.path, frame.depth?.path, frame.depth?.confidence?.path].compactMap { $0 }
        }
    }
}

struct ScanTriangle {
    let a, b, c: ScanPoint
    var normal: ScanPoint { simd_normalize(simd_cross(b - a, c - a)) }
}

struct ColoredPoint {
    var position: ScanPoint
    var color: ScanPoint
    var confidence: Float
}

struct ScanSurface {
    var points: [ColoredPoint] = []
    var triangles: [ScanTriangle] = []
    var revision = UUID()
    var usdzURL: URL?
    var modelBounds: ScanBounds?
}

struct ScanUpdate {
    var telemetry = SensorTelemetry()
    var coverage = CoverageEngine()
    var surface: ScanSurface?
    var snapshot: Data?
    var roi: ScanROI?
}

enum ScanVolumePreset: String, CaseIterable, Identifiable, Sendable {
    case small, medium, large
    var id: String { rawValue }
    var title: String {
        switch self {
        case .small: return "Small"
        case .medium: return "Medium"
        case .large: return "Large"
        }
    }
    var sizeLabel: String {
        switch self {
        case .small: return "25cm"
        case .medium: return "50cm"
        case .large: return "1.2m"
        }
    }
    var radiusM: Float {
        switch self {
        case .small: return 0.25
        case .medium: return 0.50
        case .large: return 1.20
        }
    }
}

/// Active foreground region-of-interest locked around the target object or area.
/// Clips live LiDAR points and exported ARMeshAnchor triangles so background room
/// walls and distant furniture never pollute manifest bounds or TSDF voxel budgets.
struct ScanROI: Equatable, Sendable {
    var center: ScanPoint
    var radiusM: Float
    var marginM: Float

    init(center: ScanPoint, radiusM: Float, marginM: Float = 0.02) {
        self.center = center
        self.radiusM = max(0.10, min(3.0, radiusM))
        self.marginM = max(0, marginM)
    }

    static func defaultRadius(for mode: ScanMode) -> Float {
        switch mode {
        case .object: return 0.35
        case .area: return 0.85
        case .macro: return 0.25
        }
    }

    static func depthRange(for mode: ScanMode) -> ClosedRange<Float> {
        switch mode {
        case .object: return 0.20...1.50
        case .area: return 0.20...3.00
        case .macro: return 0.175...0.30
        }
    }

    var clipHalfExtent: Float { radiusM + marginM }

    var clipBounds: ScanBounds {
        let half = ScanPoint(repeating: clipHalfExtent)
        return ScanBounds(min: center - half, max: center + half)
    }

    var visualBounds: ScanBounds {
        let half = ScanPoint(repeating: radiusM)
        return ScanBounds(min: center - half, max: center + half)
    }

    func contains(_ p: ScanPoint) -> Bool {
        guard p.x.isFinite, p.y.isFinite, p.z.isFinite else { return false }
        let d = simd_abs(p - center)
        let h = clipHalfExtent
        return d.x <= h && d.y <= h && d.z <= h
    }

    /// Sutherland-Hodgman 3D box clip of one triangle against `clipBounds`.
    /// Preserves winding order and guarantees every emitted vertex lies inside `clipBounds`.
    func clip(_ triangle: ScanTriangle) -> [ScanTriangle] {
        let b = clipBounds
        let tMin = simd_min(triangle.a, simd_min(triangle.b, triangle.c))
        let tMax = simd_max(triangle.a, simd_max(triangle.b, triangle.c))
        if tMax.x < b.min.x || tMin.x > b.max.x ||
           tMax.y < b.min.y || tMin.y > b.max.y ||
           tMax.z < b.min.z || tMin.z > b.max.z {
            return []
        }
        if tMin.x >= b.min.x && tMax.x <= b.max.x &&
           tMin.y >= b.min.y && tMax.y <= b.max.y &&
           tMin.z >= b.min.z && tMax.z <= b.max.z {
            return [triangle]
        }
        var poly: [ScanPoint] = [triangle.a, triangle.b, triangle.c]
        var next: [ScanPoint] = []
        next.reserveCapacity(8)
        for axis in 0..<3 {
            for (edge, sign) in [(b.min[axis], Float(1)), (b.max[axis], Float(-1))] {
                next.removeAll(keepingCapacity: true)
                let count = poly.count
                guard count >= 3 else { return [] }
                for i in 0..<count {
                    let p0 = poly[i]
                    let p1 = poly[(i + 1) % count]
                    let in0 = (p0[axis] - edge) * sign >= -1e-6
                    let in1 = (p1[axis] - edge) * sign >= -1e-6
                    if in0 { next.append(p0) }
                    if in0 != in1 {
                        let denom = p1[axis] - p0[axis]
                        if abs(denom) > 1e-9 {
                            let t = max(0, min(1, (edge - p0[axis]) / denom))
                            var v = p0 + (p1 - p0) * t
                            v[axis] = edge
                            next.append(v)
                        }
                    }
                }
                swap(&poly, &next)
            }
        }
        guard poly.count >= 3 else { return [] }
        var out: [ScanTriangle] = []
        out.reserveCapacity(poly.count - 2)
        for i in 2..<poly.count {
            let tri = ScanTriangle(a: poly[0], b: poly[i - 1], c: poly[i])
            let area2 = simd_length_squared(simd_cross(tri.b - tri.a, tri.c - tri.a))
            if area2 > 1e-14 {
                let n = tri.normal
                if n.x.isFinite && n.y.isFinite && n.z.isFinite {
                    out.append(tri)
                }
            }
        }
        return out
    }

    func clip(_ triangles: [ScanTriangle]) -> [ScanTriangle] {
        var result: [ScanTriangle] = []
        result.reserveCapacity(min(triangles.count, 32_768))
        for t in triangles {
            let pieces = clip(t)
            if !pieces.isEmpty { result.append(contentsOf: pieces) }
        }
        return result
    }

    /// Estimate target depth from the median of valid, stable depth pixels inside
    /// the central 20% reticle, clamped to the mode's valid foreground depth range.
    static func estimateDepth(width: Int, height: Int, mode: ScanMode,
                              depthAt: (Int, Int) -> Float,
                              confidenceAt: (Int, Int) -> UInt8) -> Float? {
        guard width > 0, height > 0 else { return nil }
        let range = depthRange(for: mode)
        let x0 = max(0, (width * 4) / 10)
        let x1 = min(width, max(x0 + 1, (width * 6 + 9) / 10))
        let y0 = max(0, (height * 4) / 10)
        let y1 = min(height, max(y0 + 1, (height * 6 + 9) / 10))

        var reticle: [Float] = []
        reticle.reserveCapacity((x1 - x0) * (y1 - y0))
        for y in y0..<y1 {
            for x in x0..<x1 {
                guard confidenceAt(x, y) > 0,
                      DepthFilter.isStableDepth(x: x, y: y, width: width, height: height, depthAt: depthAt) else { continue }
                let z = depthAt(x, y)
                if z >= range.lowerBound && z <= range.upperBound {
                    reticle.append(z)
                }
            }
        }
        if reticle.isEmpty {
            for y in y0..<y1 {
                for x in x0..<x1 {
                    guard confidenceAt(x, y) > 0 else { continue }
                    let z = depthAt(x, y)
                    if z.isFinite, z >= 0.05, z <= 6.5535 { reticle.append(z) }
                }
            }
        }
        if reticle.isEmpty {
            let step = max(1, min(width, height) / 32)
            for y in Swift.stride(from: 0, to: height, by: step) {
                for x in Swift.stride(from: 0, to: width, by: step) {
                    guard confidenceAt(x, y) > 0 else { continue }
                    let z = depthAt(x, y)
                    if z.isFinite, z >= 0.05, z <= 6.5535 { reticle.append(z) }
                }
            }
        }
        guard !reticle.isEmpty else { return nil }
        reticle.sort()
        let median = reticle[reticle.count / 2]
        return min(range.upperBound, max(range.lowerBound, median))
    }

    static func lock(pose: ScanPose, width: Int, height: Int, mode: ScanMode, radiusM: Float,
                     depthAt: (Int, Int) -> Float, confidenceAt: (Int, Int) -> UInt8) -> ScanROI? {
        guard let z = estimateDepth(width: width, height: height, mode: mode,
                                    depthAt: depthAt, confidenceAt: confidenceAt) else { return nil }
        return ScanROI(center: pose.world(ScanPoint(0, 0, z)), radiusM: radiusM)
    }
}

/// Fast on-device depth-discontinuity flying-pixel filter.
/// Rejects silhouette edge webs jumping between foreground objects and far walls.
enum DepthFilter {
    @inline(__always)
    static func isStableDepth(x: Int, y: Int, width: Int, height: Int,
                              depthAt: (Int, Int) -> Float) -> Bool {
        let z = depthAt(x, y)
        guard z.isFinite, z >= 0.05, z <= 6.5535 else { return false }
        let threshold = max(Float(0.025), 0.04 * z)
        var validNeighbors = 0
        if x > 0 {
            let n = depthAt(x - 1, y)
            if n.isFinite, n > 0 {
                if abs(n - z) > threshold { return false }
                validNeighbors += 1
            }
        }
        if x + 1 < width {
            let n = depthAt(x + 1, y)
            if n.isFinite, n > 0 {
                if abs(n - z) > threshold { return false }
                validNeighbors += 1
            }
        }
        if y > 0 {
            let n = depthAt(x, y - 1)
            if n.isFinite, n > 0 {
                if abs(n - z) > threshold { return false }
                validNeighbors += 1
            }
        }
        if y + 1 < height {
            let n = depthAt(x, y + 1)
            if n.isFinite, n > 0 {
                if abs(n - z) > threshold { return false }
                validNeighbors += 1
            }
        }
        return validNeighbors > 0
    }
}

/// Sparse 3 mm voxel cloud for live preview and ROI-bounded bounds tracking.
struct VoxelCloud {
    struct Cell {
        var point: ColoredPoint
        var weight: Float
        var frame: Int
        var confirmed = false
    }
    var cells: [SIMD3<Int32>: Cell] = [:]
    var confirmed = 0
    var box: ScanBounds?

    @discardableResult
    mutating func add(_ p: ScanPoint, color: ScanPoint, confidence: UInt8, frame: Int, roi: ScanROI? = nil) -> Bool {
        guard p.x.isFinite, p.y.isFinite, p.z.isFinite else { return false }
        if let roi, !roi.contains(p) { return false }
        let key = SIMD3<Int32>((p / 0.003).rounded(.down))
        let w = Float(confidence)
        if var cell = cells[key] {
            guard cell.frame != frame else { return true }
            if !cell.confirmed { cell.confirmed = true; confirmed += 1 }
            let f = w / (cell.weight + w)
            cell.point.position += (p - cell.point.position) * f
            cell.point.color += (color - cell.point.color) * f
            cell.point.confidence = max(cell.point.confidence, w / 2)
            cell.weight += w
            cell.frame = frame
            cells[key] = cell
            box?.include(cell.point.position)
            return true
        } else if cells.count < 180_000 {
            let point = ColoredPoint(position: p, color: color, confidence: w / 2)
            cells[key] = Cell(point: point, weight: w, frame: frame)
            if box == nil { box = ScanBounds(min: p, max: p) }
            box?.include(p)
            return true
        }
        return false
    }

    mutating func prune(to roi: ScanROI) {
        var next: [SIMD3<Int32>: Cell] = [:]
        next.reserveCapacity(cells.count)
        var nextConfirmed = 0
        var nextBox: ScanBounds?
        for (key, cell) in cells where roi.contains(cell.point.position) {
            next[key] = cell
            if cell.confirmed { nextConfirmed += 1 }
            if nextBox == nil { nextBox = ScanBounds(min: cell.point.position, max: cell.point.position) }
            nextBox?.include(cell.point.position)
        }
        cells = next
        confirmed = nextConfirmed
        box = nextBox
    }
}

/// Typed Guided Object Capture lifecycle state so Swift 6 / iOS 26 string formatting
/// can never break capture controls or hints.
enum GuidedPhase: String, Equatable, Codable, Sendable {
    case initializing
    case ready
    case detecting
    case capturing
    case finishing
    case completed
    case failed
}

/// Pure state machine coordinating Guided Object Capture controls, flip passes,
/// detection feedback and reconstruction retries.
struct GuidedStateMachine: Equatable, Sendable {
    static let detectFailedMessage = "Aim center dot at your object on a table, 30–60cm away, then tap Detect"

    private(set) var phase: GuidedPhase = .initializing
    private(set) var shotsTaken = 0
    private(set) var passStartShots = 0
    private(set) var canFlip = false
    private(set) var passComplete = false
    private(set) var flipped = false
    private(set) var awaitingNewPass = false
    private(set) var reconstructionFailed = false
    private(set) var reconstructionAttempts = 0
    private(set) var warnings: [String] = []
    private(set) var detectTip: String? = nil

    var canDetect: Bool { phase == .ready }
    var canStartCapture: Bool { phase == .detecting }
    var canShowCloud: Bool { phase == .capturing }
    var canBeginNextPass: Bool { phase == .capturing && passComplete && !awaitingNewPass }
    var canFlipNow: Bool { canBeginNextPass && canFlip }
    var canFinish: Bool { phase == .capturing && (shotsTaken >= 10 || passComplete) }
    var canRetryReconstruction: Bool { phase == .completed && reconstructionFailed }

    mutating func sync(phase: GuidedPhase, shots: Int, flippable: Bool,
                       userCompletedPass: Bool, flipped: Bool, warnings: [String]) {
        self.phase = phase
        self.shotsTaken = max(0, shots)
        if !userCompletedPass { self.awaitingNewPass = false }
        let complete = userCompletedPass && !awaitingNewPass
        self.passComplete = complete
        self.canFlip = phase == .capturing && flippable
        self.flipped = flipped
        self.warnings = warnings
        if phase != .ready { self.detectTip = nil }
    }

    mutating func noteDetectResult(_ started: Bool) {
        if started {
            detectTip = nil
            phase = .detecting
        } else {
            detectTip = Self.detectFailedMessage
        }
    }

    mutating func noteResetDetection() {
        guard phase == .detecting else { return }
        detectTip = nil
        phase = .ready
    }

    mutating func noteStartCapturing() {
        guard phase == .detecting else { return }
        detectTip = nil
        phase = .capturing
    }

    @discardableResult
    mutating func noteBeginNextPass(flip: Bool) -> Bool {
        guard canBeginNextPass else { return false }
        if flip && !canFlip { return false }
        awaitingNewPass = true
        passStartShots = shotsTaken
        passComplete = false
        if flip { flipped = true }
        return true
    }

    @discardableResult
    mutating func noteBeginFinish() -> Bool {
        guard phase == .capturing || phase == .completed else { return false }
        if phase == .capturing { phase = .finishing }
        return true
    }

    mutating func noteCaptureCompleted() {
        phase = .completed
    }

    mutating func noteReconstructionStarted() {
        reconstructionFailed = false
        reconstructionAttempts += 1
    }

    mutating func noteReconstructionFailed() {
        if phase == .completed {
            reconstructionFailed = true
        }
    }

    mutating func noteReconstructionSucceeded() {
        reconstructionFailed = false
    }

    mutating func noteFailed() {
        detectTip = nil
        reconstructionFailed = false
        phase = .failed
    }
}

struct CapturedScan {
    var frames: [ScanFrame] = []
    var surface: ScanSurface
    var coverage: CoverageEngine
    var gravity: ScanPoint?
    var usdz: URL?
}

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

struct ScanBounds: Codable {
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
}

struct CapturedScan {
    var frames: [ScanFrame] = []
    var surface: ScanSurface
    var coverage: CoverageEngine
    var gravity: ScanPoint?
    var usdz: URL?
}

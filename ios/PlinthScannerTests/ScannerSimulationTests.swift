// From the repository root on macOS:
// xcrun swiftc -swift-version 5 -D SCANNER_STANDALONE ios/Plinth/Scanner/{ScanTypes,FrameGate,CoverageEngine,ScaleCalibration,ScanBundleWriter}.swift ios/PlinthScannerTests/ScannerSimulationTests.swift -lz -o /tmp/plinth-simulation
// /tmp/plinth-simulation
// Or add this file to a Plinth XCTest target without SCANNER_STANDALONE.
import Foundation
import simd
import ModelIO
#if !SCANNER_STANDALONE
import XCTest
@testable import Plinth

final class ScannerSimulationTests: XCTestCase {
    func testHandheldScan() throws { try Simulation.run() }
}
#else
@main
struct ScannerSimulationTests {
    static func main() throws { try Simulation.run() }
}
#endif

private enum Simulation {
    private static func check(_ condition: Bool, _ message: String) throws {
        if !condition { throw ScanError(message) }
    }

    static func run() throws {
        try boundaries()
        try topology()
        var ticks = 0
        for (index, scene) in ["textured", "matte black", "bright"].enumerated() {
            var gate = FrameGate()
            var area = CoverageEngine()
            var accepted = 0, photos = 0, warnings = 0, candidates = 0
            var previous = 0.0, angle = 0.0
            var firstPose: ScanPose?
            var lastCandidate: ScanPoint?
            let count = index == 0 ? 3334 : 3333
            for tick in 0..<count {
                ticks += 1
                let time = Double(tick) * 0.1
                let speed = 0.46 + 0.14 * sin(time)
                angle += speed * 0.1
                let eye = ScanPoint(Float(cos(angle) * 0.7), Float(0.08 * sin(time)), Float(-sin(angle) * 0.7))
                let q = SIMD4<Float>(0, Float(sin(angle / 2)), 0, Float(cos(angle / 2)))
                let pose = ScanPose(translationM: eye, quaternionXyzw: q)
                // Count distinct positions independently of the production gate.
                if lastCandidate.map({ simd_distance($0, eye) >= 0.02 }) ?? true {
                    candidates += 1
                    lastCandidate = eye
                }
                let lost = tick % 53 == 52, sparse = tick % 47 == 46
                let speedSample: Double? = tick % 4 == 0 ? nil : (tick % 31 == 30 ? 1.3 : speed)
                let exposure = tick % 7 == 0 ? 0.0 : (tick % 5 == 0 ? 1.0/45 : 1.0/300)
                let result = gate.evaluate(time: time, tracking: lost ? .limited : .normal, pose: pose,
                                           validDepth: sparse ? 19 : 512, imuSpeed: speedSample, exposure: exposure,
                                           focalPixels: 2800, width: 3840, laplacian: index == 1 ? 0.25 : 100,
                                           highlightFraction: index == 2 ? 0.22 : 0)
                if result.glare { warnings += 1 }
                area.observe(tracking: lost ? .limited : .normal, validDepth: sparse ? 19 : 512, depthPixels: 640)
                if result.acceptDepth {
                    accepted += 1
                    if firstPose == nil { firstPose = pose }
                    if result.saveRGB { photos += 1 }
                    let measure = min(0.28, Double(accepted) * 0.002)
                    area.area(camera: eye, center: .zero, squareMeters: measure, target: 0.28)
                }
                try check(area.captureCoveragePct >= previous && area.captureCoveragePct <= 100, "Area regressed")
                previous = area.captureCoveragePct
            }
            try check(candidates == count && Double(accepted) / Double(candidates) > 0.85, "Frame starvation")
            try check(photos > 0 && photos < accepted, "Expected both sharp RGB and depth-only frames")
            try check(warnings == (index == 2 ? count : 0), "Incorrect highlight warnings")
            try check(previous == 100 && area.grid.hits.reduce(0, +) == accepted, "Incomplete orbit")
            guard let firstPose else { throw ScanError("Missing first pose") }
            try bundle(coverage: area.grid, pose: firstPose)
            print("\(scene): \(accepted)/\(candidates) depth, \(photos) RGB, \(warnings) glare warnings, \(previous)%")
        }
        try check(ticks == 10_000, "Wrong simulation length")
    }

    private static func boundaries() throws {
        var gate = FrameGate()
        func sample(_ time: Double, _ x: Float, _ speed: Double?, _ exposure: Double,
                    _ variance: Double = 1, rotation: Double = 0) -> FrameGate.Decision {
            let q = SIMD4<Float>(0, Float(sin(rotation / 2)), 0, Float(cos(rotation / 2)))
            return gate.evaluate(time: time, tracking: .normal,
                                 pose: ScanPose(translationM: ScanPoint(x, 0, 0), quaternionXyzw: q),
                                 validDepth: 20, imuSpeed: speed, exposure: exposure, focalPixels: 1920,
                                 width: 1920, laplacian: variance, highlightFraction: 0.12)
        }
        let first = sample(0, 0, nil, 0)
        try check(first.acceptDepth && first.saveRGB && !first.glare, "First frame")
        try check(!sample(0.1, 0.019, nil, 0).acceptDepth, "Duplicate frame")
        let slow = sample(0.2, 0.02, 0.9, 0.01)
        try check(slow.acceptDepth && slow.warnSpeed && !slow.saveRGB, "Motion blur should affect RGB only")
        try check(!sample(0.3, 0.05, 1.2, 0.01).acceptDepth, "Depth speed limit")
        let soft = sample(0.4, 0.06, 0, 0.01, 0.01)
        try check(soft.acceptDepth && !soft.saveRGB, "Relative focus")
        try check(!sample(0.5, .nan, nil, 0).acceptDepth, "Nonfinite pose")
        try check(sample(0.6, 0.06, 0.3, 0.001, rotation: .pi/30).acceptDepth, "Rotation threshold")
        let fast = sample(0.7, 0.1, 0, 0, rotation: 0.35)
        try check(!fast.acceptDepth && fast.speed > 1.2, "Zero exposure must use the adjacent pose")
        try check(!sample(0.8, 0.15, nil, 0.01, rotation: 0.6).acceptDepth, "Missing IMU pose fallback")
        var guided = CoverageEngine()
        for pass in 0..<2 {
            guided.beginGuidedPass(flipped: pass == 1)
            try check(guided.captureCoveragePct == 0, "Pass did not reset")
            for shot in 1...48 {
                let before = guided.captureCoveragePct
                let a = (Double(shot) - 0.5) * .pi / 24
                let camera = ScanPoint(Float(cos(a)), 0, Float(-sin(a)))
                guided.guided(shots: shot, complete: false, camera: pass == 0 ? camera : nil)
                try check(guided.captureCoveragePct >= before && guided.captureCoveragePct <= 95, "Pass progress")
            }
            try check(guided.captureCoveragePct == 95, "Missing shot progress")
            guided.guided(shots: 48, complete: true)
            try check(guided.captureCoveragePct == 100, "Completed pass")
        }
    }

    private static func topology() throws {
        let points: [ScanPoint] = [.zero, ScanPoint(1,0,0), ScanPoint(1,1,0), ScanPoint(0,1,0)]
        let mirrored = simd_float4x4(diagonal: SIMD4<Float>(-1, 1, 1, 1))
        let cases: [(MDLGeometryType, [UInt32], [UInt8])] = [
            (.triangles, [0,1,2, 0,2,3], []), (.triangleStrips, [0,1,3,2], []),
            (.quads, [0,1,2,3], []), (.variableTopology, [0,1,2,3], [4])
        ]
        for (type, ids, counts) in cases {
            let faces = points.withUnsafeBytes { vertices in
                ids.withUnsafeBufferPointer { indices in
                    BinarySTLWriter.extract(count: ids.count, indices: indices.baseAddress!,
                                            vertices: vertices.baseAddress!, stride: MemoryLayout<ScanPoint>.stride,
                                            vertexCount: points.count, transform: mirrored, type: type, counts: counts)
                }
            }
            try check(faces.count == 2 && faces.allSatisfy { $0.normal.z > 0.99 }, "Topology or mirrored winding")
        }
    }

    private static func bundle(coverage: ScanCoverage, pose: ScanPose) throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let end = ScanPoint(0.12, 0, 0)
        let calibration = try ScaleCalibration.lock([.init(pointA: .zero, pointB: end, knownMm: 126)])
        try check(abs(calibration.scaleFactor - 1.05) < 1e-5, "Caliper scale")
        let triangle = ScanTriangle(a: .zero, b: end, c: ScanPoint(0, 0.08, 0.06))
        let url = folder.appendingPathComponent("f000000.stl")
        try BinarySTLWriter.write([triangle], to: url)
        let stl = try Data(contentsOf: url)
        try check(stl.count == 134 && stl[80] == 1 && stl[81..<84].allSatisfy { $0 == 0 }, "STL header")
        guard let bounds = ScaleCalibration.bounds(ScanSurface(triangles: [triangle])) else { throw ScanError("Bounds") }
        var manifest = ScanManifest(device: ScanDevice(model: "Simulation", osVersion: "18.0"),
                                    sensors: [.lidar], mode: .area, buildGoal: .cloneMesh, prompt: "", bounds: bounds)
        manifest.buildGoal = .buildAround
        manifest.prompt = "Fit a bracket"
        manifest.fit = ScanFit(regions: [bounds], clearanceMm: 1, toleranceMm: 0.2)
        manifest.coverage = coverage
        manifest.meshes = [ScanMesh(path: url.lastPathComponent)]
        let camera = ScanIntrinsics(width: 5, height: 4, fx: 5, fy: 5, cx: 2, cy: 1.5)
        let depth = ScanDepth(path: "f000001.d16", timeUs: 0, source: .lidar, intrinsics: camera,
                              confidence: ScanConfidence(path: "f000001.c8"))
        try Data(repeating: 2, count: 20).write(to: folder.appendingPathComponent("f000001.c8"))
        try [UInt16](repeating: 7000, count: 20).withUnsafeBytes {
            try Data($0).write(to: folder.appendingPathComponent(depth.path))
        }
        manifest.keyframes = [ScanFrame(timeUs: 0, tracking: .normal, cameraToWorld: pose, depth: depth)]
        _ = try ScanBundleWriter.write(manifest, in: folder)
        let json = try Data(contentsOf: folder.appendingPathComponent("scan.json"))
        let decoded = try JSONDecoder().decode(ScanManifest.self, from: json)
        try check(decoded.schemaVersion == 1 && decoded.buildGoal == .buildAround && decoded.fit != nil &&
                  decoded.prompt == manifest.prompt && decoded.coverage.hits.count == 192 &&
                  decoded.keyframes.first?.rgb == nil && decoded.keyframes.first?.depth != nil &&
                  decoded.files.count == 3 && Set(decoded.paths) == Set(decoded.files.map(\.path)), "Invalid v1 manifest")
        for file in decoded.files {
            let hash = try ScanBundleWriter.hash(folder.appendingPathComponent(file.path))
            try check(file.sha256 == hash, "Archive checksum")
        }
    }
}

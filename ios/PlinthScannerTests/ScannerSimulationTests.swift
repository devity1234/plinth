// From the repository root on macOS:
// xcrun swiftc -swift-version 5 -D SCANNER_STANDALONE ios/Plinth/Scanner/{ScanTypes,FrameGate,CoverageEngine,ScaleCalibration,ScanBundleWriter}.swift ios/PlinthScannerTests/ScannerSimulationTests.swift -lz -o /tmp/plinth-simulation
// /tmp/plinth-simulation
// Or add this file to a Plinth XCTest target without SCANNER_STANDALONE.
import CoreGraphics
import CryptoKit
import Foundation
import ImageIO
import ModelIO
import SceneKit
import simd
import zlib

#if !SCANNER_STANDALONE
import XCTest
@testable import Plinth

final class ScannerSimulationTests: XCTestCase {
    func testHandheldScan() throws { try Simulation.runLegacySuites() }
    func testClutteredRoomSimulation() throws { try Simulation.clutteredRoomSuite() }
    func testGuidedPhaseStateMachine() throws { try Simulation.guidedStateMachineSuite() }
    func testUSDZScaleNoDoubleScaling() throws { try Simulation.usdzScaleSuite() }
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
        try runLegacySuites()
        try guidedStateMachineSuite()
        try usdzScaleSuite()
        try clutteredRoomSuite()
        print("ALL PLINTH SCANNER SIMULATION TESTS PASSED")
    }

    static func runLegacySuites() throws {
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

        // Verify ROI presets, defaults, clamping and triangle clipping invariants.
        try check(abs(ScanROI.defaultRadius(for: .object) - 0.35) < 1e-5, "Object default ROI radius")
        try check(abs(ScanROI.defaultRadius(for: .area) - 0.85) < 1e-5, "Area default ROI radius")
        try check(abs(ScanVolumePreset.small.radiusM - 0.25) < 1e-5 &&
                  abs(ScanVolumePreset.medium.radiusM - 0.50) < 1e-5 &&
                  abs(ScanVolumePreset.large.radiusM - 1.20) < 1e-5, "ScanVolumePreset radii")

        let farDepth: (Int, Int) -> Float = { _, _ in 4.2 }
        let fullConf: (Int, Int) -> UInt8 = { _, _ in 2 }
        let clampedObj = ScanROI.estimateDepth(width: 20, height: 20, mode: .object,
                                               depthAt: farDepth, confidenceAt: fullConf)
        let clampedArea = ScanROI.estimateDepth(width: 20, height: 20, mode: .area,
                                                depthAt: farDepth, confidenceAt: fullConf)
        try check(clampedObj == 1.50, "Object depth clamp must cap at 1.50 m")
        try check(clampedArea == 3.00, "Area depth clamp must cap at 3.00 m")

        // Giant 5m floor triangle straddling a 0.35m ROI must clip strictly inside ROI bounds.
        let roi = ScanROI(center: .zero, radiusM: 0.35, marginM: 0.02)
        let giantFloor = ScanTriangle(a: ScanPoint(-2.5, 0, -2.5),
                                      b: ScanPoint(2.5, 0, -2.5),
                                      c: ScanPoint(0, 0, 2.5))
        let clipped = roi.clip(giantFloor)
        try check(!clipped.isEmpty, "Straddling floor triangle should yield clipped interior")
        for tri in clipped {
            for v in [tri.a, tri.b, tri.c] {
                try check(abs(v.x) <= roi.clipHalfExtent + 1e-5 &&
                          abs(v.y) <= roi.clipHalfExtent + 1e-5 &&
                          abs(v.z) <= roi.clipHalfExtent + 1e-5, "Clipped vertex escaped ROI")
            }
            try check(tri.normal.y < -0.99, "Clipped triangle must preserve winding normal")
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

    // MARK: - Typed GuidedPhase State Machine Verification

    static func guidedStateMachineSuite() throws {
        var machine = GuidedStateMachine()
        var coverage = CoverageEngine()

        try check(machine.phase == .initializing && !machine.canDetect && !machine.canFinish, "Initial guided state")

        // Transition to ready
        machine.sync(phase: .ready, shots: 0, flippable: false, userCompletedPass: false, flipped: false, warnings: [])
        try check(machine.phase == .ready && machine.canDetect && machine.detectTip == nil, "Ready state")

        // Failed startDetecting() must give crystal-clear user feedback and remain .ready
        machine.noteDetectResult(false)
        try check(machine.phase == .ready, "Failed detect must stay in ready")
        try check(machine.detectTip == "Aim center dot at your object on a table, 30–60cm away, then tap Detect",
                  "Unexpected detect failure guidance")

        // Successful startDetecting() transitions to .detecting and clears detectTip
        machine.noteDetectResult(true)
        try check(machine.phase == .detecting && machine.canStartCapture && machine.detectTip == nil, "Detecting state")

        // Reset box goes back to .ready
        machine.noteResetDetection()
        try check(machine.phase == .ready && machine.canDetect, "Reset detection returns to ready")

        // Re-detect and start capturing
        machine.noteDetectResult(true)
        machine.noteStartCapturing()
        try check(machine.phase == .capturing && machine.canShowCloud && !machine.canFinish, "Capturing start")

        // Below 10 shots cannot finish unless pass is complete
        machine.sync(phase: .capturing, shots: 9, flippable: true, userCompletedPass: false, flipped: false,
                     warnings: ["Move more slowly"])
        try check(!machine.canFinish && machine.warnings == ["Move more slowly"], "Should require >=10 shots or pass complete")

        // At 10 shots finish unlocks
        machine.sync(phase: .capturing, shots: 10, flippable: true, userCompletedPass: false, flipped: false, warnings: [])
        try check(machine.canFinish && !machine.canBeginNextPass, "Should allow finish at 10 shots")

        // Pass 1 completes while non-flippable -> flip rejected, next pass allowed
        machine.sync(phase: .capturing, shots: 48, flippable: false, userCompletedPass: true, flipped: false, warnings: [])
        try check(machine.passComplete && !machine.canFlipNow && machine.canBeginNextPass, "Non-flippable pass complete")
        try check(!machine.noteBeginNextPass(flip: true), "Flip must be rejected when not flippable")

        // Flippable pass 1 completes -> flip transitions cleanly and resets coverage pass
        machine.sync(phase: .capturing, shots: 48, flippable: true, userCompletedPass: true, flipped: false, warnings: [])
        try check(machine.canFlipNow, "Should allow flip when flippable")
        try check(machine.noteBeginNextPass(flip: true), "Flip transition should succeed")
        try check(machine.flipped && machine.awaitingNewPass && !machine.passComplete, "Post-flip flags")
        coverage.beginGuidedPass(flipped: true)
        try check(coverage.captureCoveragePct == 0 && coverage.flipped, "Flipped pass should reset coverage")

        // Session clears userCompletedScanPass on next poll, then completes underside pass
        machine.sync(phase: .capturing, shots: 48, flippable: false, userCompletedPass: false, flipped: true, warnings: [])
        try check(!machine.awaitingNewPass && !machine.passComplete, "awaitingNewPass clears after session acknowledges")
        for shot in 1...48 {
            let a = (Double(shot) - 0.5) * .pi / 24
            coverage.guided(shots: shot, complete: false, camera: ScanPoint(Float(cos(a)), -0.3, Float(-sin(a))))
        }
        coverage.guided(shots: 48, complete: true)
        try check(coverage.captureCoveragePct == 100, "Underside pass should reach 100%")
        machine.sync(phase: .capturing, shots: 96, flippable: false, userCompletedPass: true, flipped: true, warnings: [])
        try check(machine.passComplete && machine.canFinish, "Second pass complete")

        // Finish -> finishing -> completed
        try check(machine.noteBeginFinish() && machine.phase == .finishing, "Begin finish transitions to finishing")
        machine.noteCaptureCompleted()
        try check(machine.phase == .completed, "Capture completed")

        // Reconstruction failure -> retry -> success
        machine.noteReconstructionStarted()
        try check(machine.reconstructionAttempts == 1 && !machine.canRetryReconstruction, "Attempt 1 running")
        machine.noteReconstructionFailed()
        try check(machine.canRetryReconstruction, "Failed reconstruction must enable retry")
        machine.noteReconstructionStarted()
        try check(machine.reconstructionAttempts == 2 && !machine.canRetryReconstruction, "Attempt 2 retry running")
        machine.noteReconstructionSucceeded()
        try check(!machine.canRetryReconstruction && machine.phase == .completed, "Retry succeeded cleanly")

        // Hard capture failure state
        var broken = GuidedStateMachine()
        broken.sync(phase: .ready, shots: 0, flippable: false, userCompletedPass: false, flipped: false, warnings: [])
        broken.noteFailed()
        try check(broken.phase == .failed && !broken.canDetect && !broken.canFinish && !broken.canRetryReconstruction,
                  "Failed phase disables capture and retry controls")

        print("guided-state-machine: ready -> detect-fail -> detecting -> capturing -> flip -> finishing -> completed -> retry OK")
    }

    // MARK: - USDZ / ModelIO + SceneKit Scale Transform Verification (No Double-Scaling)

    static func usdzScaleSuite() throws {
        // Construct a 140 x 75 x 90 mm part authored in centimetres (14.0 x 7.5 x 9.0)
        // under a parent transform with scale = 0.01 (cm -> m) and translation (0.10, 0.20, 0.30).
        var parentMatrix = simd_float4x4(diagonal: SIMD4<Float>(0.01, 0.01, 0.01, 1))
        parentMatrix.columns.3 = SIMD4<Float>(0.10, 0.20, 0.30, 1)

        // 1. Model I/O hierarchy (primary path for Photogrammetry USDZ)
        let mdlParent = MDLObject()
        mdlParent.transform = MDLTransform(matrix: parentMatrix)
        let mdlBox = MDLMesh(boxWithExtent: SIMD3<Float>(14.0, 7.5, 9.0),
                             segments: SIMD3<UInt32>(1, 1, 1),
                             inwardNormals: false,
                             geometryType: .triangles,
                             allocator: nil)
        mdlParent.addChild(mdlBox)
        let asset = MDLAsset()
        asset.add(mdlParent)
        let mdlFaces = try BinarySTLWriter.triangles(asset)
        guard let mdlBounds = ScaleCalibration.bounds(ScanSurface(triangles: mdlFaces)) else {
            throw ScanError("MDLAsset extraction returned no bounds")
        }
        let mdlSizeMm = ScaleCalibration.dimensions(mdlBounds)
        try check(abs(mdlSizeMm.x - 140.0) < 0.2 && abs(mdlSizeMm.y - 75.0) < 0.2 && abs(mdlSizeMm.z - 90.0) < 0.2,
                  "MDLAsset scale error (possible double-scaling): \(mdlSizeMm)")
        try check(simd_distance(mdlBounds.center, ScanPoint(0.10, 0.20, 0.30)) < 1e-4,
                  "MDLAsset translation mismatch: \(mdlBounds.center)")

        // 2. Offscreen SceneKit hierarchy (SCNScene fallback path — never attached to SCNView)
        let scene = SCNScene()
        let scnParent = SCNNode()
        scnParent.simdTransform = parentMatrix
        let halfCm = SIMD3<Float>(7.0, 3.75, 4.5)
        let boxVerts: [SIMD3<Float>] = (0..<8).map { i in
            SIMD3<Float>(i & 1 == 0 ? -halfCm.x : halfCm.x,
                         i & 2 == 0 ? -halfCm.y : halfCm.y,
                         i & 4 == 0 ? -halfCm.z : halfCm.z)
        }
        let boxIndices: [UInt32] = [
            0, 2, 3, 0, 3, 1,
            4, 5, 7, 4, 7, 6,
            0, 1, 5, 0, 5, 4,
            2, 6, 7, 2, 7, 3,
            0, 4, 6, 0, 6, 2,
            1, 3, 7, 1, 7, 5,
        ]
        let vertData = boxVerts.withUnsafeBytes { Data($0) }
        let source = SCNGeometrySource(data: vertData, semantic: .vertex, vectorCount: boxVerts.count,
                                       usesFloatComponents: true, componentsPerVector: 3, bytesPerComponent: 4,
                                       dataOffset: 0, dataStride: MemoryLayout<SIMD3<Float>>.stride)
        let element = SCNGeometryElement(indices: boxIndices, primitiveType: .triangles)
        let scnChild = SCNNode(geometry: SCNGeometry(sources: [source], elements: [element]))
        scnParent.addChildNode(scnChild)
        scene.rootNode.addChildNode(scnParent)

        let scnFaces = BinarySTLWriter.triangles(scene.rootNode)
        guard let scnBounds = ScaleCalibration.bounds(ScanSurface(triangles: scnFaces)) else {
            throw ScanError("SCNScene fallback extraction returned no bounds")
        }
        let scnSizeMm = ScaleCalibration.dimensions(scnBounds)
        try check(abs(scnSizeMm.x - 140.0) < 0.2 && abs(scnSizeMm.y - 75.0) < 0.2 && abs(scnSizeMm.z - 90.0) < 0.2,
                  "SCNScene fallback scale error (possible double-scaling or dropped root transform): \(scnSizeMm)")
        try check(simd_distance(scnBounds.center, ScanPoint(0.10, 0.20, 0.30)) < 1e-4,
                  "SCNScene fallback translation mismatch: \(scnBounds.center)")

        guard let directBounds = BinarySTLWriter.sceneBounds(scene.rootNode) else {
            throw ScanError("SCNScene sceneBounds returned nil")
        }
        let directSizeMm = ScaleCalibration.dimensions(directBounds)
        try check(abs(directSizeMm.x - 140.0) < 0.2 && abs(directSizeMm.y - 75.0) < 0.2 && abs(directSizeMm.z - 90.0) < 0.2,
                  "SCNScene sceneBounds scale error: \(directSizeMm)")

        print(String(format: "usdz-scale: MDL=%.1f×%.1f×%.1fmm, SCN=%.1f×%.1f×%.1fmm (1:1 verified, zero double-scaling)",
                     Double(mdlSizeMm.x), Double(mdlSizeMm.y), Double(mdlSizeMm.z),
                     Double(scnSizeMm.x), Double(scnSizeMm.y), Double(scnSizeMm.z)))
    }

    // MARK: - Full 3D Ray-Traced Cluttered-Room Physics Simulation Suite

    private struct SeededRNG {
        private var state: UInt64
        init(seed: UInt64) { self.state = seed }
        mutating func nextU64() -> UInt64 {
            state &+= 0x9e3779b97f4a7c15
            var z = state
            z = (z ^ (z >> 30)) &* 0xbf58476d1ce4e5b9
            z = (z ^ (z >> 27)) &* 0x94d049bb133111eb
            return z ^ (z >> 31)
        }
        mutating func uniform01() -> Double {
            Double(nextU64() >> 11) * (1.0 / Double(1 << 53))
        }
        mutating func uniform(_ lo: Float, _ hi: Float) -> Float {
            lo + Float(uniform01()) * (hi - lo)
        }
        mutating func gaussian(sigma: Float, clamp: Float) -> Float {
            let u1 = max(1e-7, uniform01())
            let u2 = uniform01()
            let g = Float(sqrt(-2.0 * log(u1)) * cos(2.0 * .pi * u2)) * sigma
            return max(-clamp, min(clamp, g))
        }
    }

    private enum SurfaceKind { case target, desk, clutter, wall }

    private struct RoomBox {
        let min: ScanPoint
        let max: ScanPoint
        let kind: SurfaceKind
        let color: ScanPoint

        func intersect(origin: ScanPoint, dir: ScanPoint) -> Float? {
            var tMin: Float = 0.001
            var tMax: Float = 100.0
            for axis in 0..<3 {
                let d = dir[axis]
                if abs(d) < 1e-8 {
                    if origin[axis] < min[axis] || origin[axis] > max[axis] { return nil }
                } else {
                    let inv = 1.0 / d
                    var t0 = (min[axis] - origin[axis]) * inv
                    var t1 = (max[axis] - origin[axis]) * inv
                    if t0 > t1 { swap(&t0, &t1) }
                    tMin = Swift.max(tMin, t0)
                    tMax = Swift.min(tMax, t1)
                    if tMin > tMax { return nil }
                }
            }
            return tMin
        }

        func triangles() -> [ScanTriangle] {
            let v: [ScanPoint] = (0..<8).map { i in
                ScanPoint(i & 1 == 0 ? min.x : max.x,
                          i & 2 == 0 ? min.y : max.y,
                          i & 4 == 0 ? min.z : max.z)
            }
            let faces = [
                [0, 2, 3], [0, 3, 1],
                [4, 5, 7], [4, 7, 6],
                [0, 1, 5], [0, 5, 4],
                [2, 6, 7], [2, 7, 3],
                [0, 4, 6], [0, 6, 2],
                [1, 3, 7], [1, 7, 5],
            ]
            return faces.map { ScanTriangle(a: v[$0[0]], b: v[$0[1]], c: v[$0[2]]) }
        }
    }

    private struct ClutteredRoomScene {
        let name: String
        let boxes: [RoomBox]
        let targetBounds: ScanBounds
        let orbitRadiusM: Float
        let baseElevationRad: Float
        let seed: UInt64

        static func roomShellAndClutter() -> [RoomBox] {
            let wallColor = ScanPoint(0.82, 0.80, 0.77)
            let deskColor = ScanPoint(0.48, 0.34, 0.22)
            let clutterColor = ScanPoint(0.25, 0.35, 0.55)
            return [
                // 5 m × 5 m normal room enclosure (walls at ±2.5 m, floor -0.75 m, ceiling +2.0 m)
                RoomBox(min: ScanPoint(-2.55, -0.75, -2.55), max: ScanPoint(-2.50, 2.00, 2.55), kind: .wall, color: wallColor),
                RoomBox(min: ScanPoint(2.50, -0.75, -2.55), max: ScanPoint(2.55, 2.00, 2.55), kind: .wall, color: wallColor),
                RoomBox(min: ScanPoint(-2.55, -0.75, -2.55), max: ScanPoint(2.55, 2.00, -2.50), kind: .wall, color: wallColor),
                RoomBox(min: ScanPoint(-2.55, -0.75, 2.50), max: ScanPoint(2.55, 2.00, 2.55), kind: .wall, color: wallColor),
                RoomBox(min: ScanPoint(-2.55, -0.80, -2.55), max: ScanPoint(2.55, -0.75, 2.55), kind: .wall, color: wallColor),
                RoomBox(min: ScanPoint(-2.55, 2.00, -2.55), max: ScanPoint(2.55, 2.05, 2.55), kind: .wall, color: wallColor),
                // Desk / workbench top at y = 0
                RoomBox(min: ScanPoint(-1.20, -0.04, -0.80), max: ScanPoint(1.20, 0.0, 0.80), kind: .desk, color: deskColor),
                // Distant desk clutter ~0.7 m away
                RoomBox(min: ScanPoint(0.61, 0.0, -0.02), max: ScanPoint(0.79, 0.18, 0.12), kind: .clutter, color: clutterColor),
                RoomBox(min: ScanPoint(-0.78, 0.0, -0.275), max: ScanPoint(-0.58, 0.12, -0.125), kind: .clutter, color: clutterColor),
                RoomBox(min: ScanPoint(-0.22, 0.0, -0.76), max: ScanPoint(0.22, 0.44, -0.68), kind: .clutter, color: clutterColor),
            ]
        }

        static func iphone16ProMax() -> ClutteredRoomScene {
            // Exact iPhone 16 Pro Max dimensions: 77.58 × 163.03 × 8.25 mm sitting flat on desk y = 0
            let minP = ScanPoint(-0.03879, 0.0, -0.081515)
            let maxP = ScanPoint(0.03879, 0.00825, 0.081515)
            let phone = RoomBox(min: minP, max: maxP, kind: .target, color: ScanPoint(0.18, 0.20, 0.24))
            return ClutteredRoomScene(
                name: "iPhone 16 Pro Max (77.58×163.03×8.25mm)",
                boxes: [phone] + roomShellAndClutter(),
                targetBounds: ScanBounds(min: minP, max: maxP),
                orbitRadiusM: 0.45,
                baseElevationRad: 0.34,
                seed: 0x16_960_AA1
            )
        }

        static func flangedAirIntakeDuct() -> ClutteredRoomScene {
            // Exact Flanged Air Intake Duct: 140 × 90 × 75 mm composite part on workbench y = 0
            let flange = RoomBox(min: ScanPoint(-0.070, 0.0, -0.045), max: ScanPoint(0.070, 0.012, 0.045),
                                 kind: .target, color: ScanPoint(0.32, 0.35, 0.38))
            let duct = RoomBox(min: ScanPoint(-0.042, 0.012, -0.035), max: ScanPoint(0.042, 0.075, 0.035),
                               kind: .target, color: ScanPoint(0.28, 0.30, 0.34))
            let collar = RoomBox(min: ScanPoint(0.042, 0.025, -0.022), max: ScanPoint(0.068, 0.062, 0.022),
                                 kind: .target, color: ScanPoint(0.36, 0.38, 0.41))
            let targetBounds = ScanBounds(min: ScanPoint(-0.070, 0.0, -0.045), max: ScanPoint(0.070, 0.075, 0.045))
            return ClutteredRoomScene(
                name: "Flanged Air Intake Duct (140×90×75mm)",
                boxes: [flange, duct, collar] + roomShellAndClutter(),
                targetBounds: targetBounds,
                orbitRadiusM: 0.46,
                baseElevationRad: 0.30,
                seed: 0xD0C7_1409
            )
        }

        func raycast(origin: ScanPoint, dir: ScanPoint) -> (distance: Float, kind: SurfaceKind, color: ScanPoint)? {
            var bestT = Float.infinity
            var bestKind: SurfaceKind = .wall
            var bestColor = ScanPoint.zero
            for box in boxes {
                if let t = box.intersect(origin: origin, dir: dir), t < bestT {
                    bestT = t
                    bestKind = box.kind
                    bestColor = box.color
                }
            }
            return bestT.isFinite ? (bestT, bestKind, bestColor) : nil
        }

        func wholeRoomTriangles() -> [ScanTriangle] {
            boxes.flatMap { $0.triangles() }
        }
    }

    static func clutteredRoomSuite() throws {
        for scene in [ClutteredRoomScene.iphone16ProMax(), ClutteredRoomScene.flangedAirIntakeDuct()] {
            try runClutteredRoomScenario(scene)
        }
        try verifyMidScanROIShrinkPrunesClutter()
    }

    private static func runClutteredRoomScenario(_ scene: ClutteredRoomScene) throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("plinth-sim-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        var rng = SeededRNG(seed: scene.seed)
        let k = ScanIntrinsics(width: 80, height: 60, fx: 72, fy: 72, cx: 39.5, cy: 29.5)
        let pixelCount = k.width * k.height

        var gate = FrameGate()
        var coverage = CoverageEngine()
        var cloud = VoxelCloud()
        var footprint = Set<SIMD3<Int32>>()
        var roi: ScanROI?
        var areaTarget = 0.0
        var keyframes: [ScanFrame] = []

        var candidates = 0
        var accepted = 0
        var lastCandidate: ScanPoint?
        var previousCoverage = 0.0

        var totalFlyingSpikes = 0
        var rejectedFlyingSpikes = 0
        var wallPointsInCloud = 0
        var clutterPointsInCloud = 0
        var targetPointsInCloud = 0

        let dt = 0.15
        let ticks = 100
        var angle = 0.0
        let targetCenter = scene.targetBounds.center

        for tick in 0..<ticks {
            let time = Double(tick) * dt
            // Walking orbit angular velocity smoothly oscillating across 0.35–0.65 rad/s
            let walkSpeed = 0.50 + 0.15 * sin(time * 0.85)
            angle += walkSpeed * dt
            let elev = Double(scene.baseElevationRad) + 0.12 * sin(time * 0.6)

            // Handheld pose jitter: ±1 mm position, ±0.2° orientation
            let jitterPos = ScanPoint(rng.uniform(-0.001, 0.001),
                                      rng.uniform(-0.001, 0.001),
                                      rng.uniform(-0.001, 0.001))
            let eye = targetCenter + ScanPoint(
                Float(cos(angle) * cos(elev)) * scene.orbitRadiusM,
                Float(sin(elev)) * scene.orbitRadiusM,
                Float(-sin(angle) * cos(elev)) * scene.orbitRadiusM
            ) + jitterPos

            let forward = simd_normalize(targetCenter - eye)
            let right = simd_normalize(simd_cross(forward, ScanPoint(0, 1, 0)))
            let down = simd_cross(forward, right)
            let baseRot = simd_quatf(simd_float3x3(columns: (right, down, forward)))
            let maxRad: Float = 0.2 * .pi / 180.0
            let jitterRot = simd_quatf(angle: rng.uniform(-maxRad, maxRad), axis: ScanPoint(1, 0, 0))
                * simd_quatf(angle: rng.uniform(-maxRad, maxRad), axis: ScanPoint(0, 1, 0))
                * simd_quatf(angle: rng.uniform(-maxRad, maxRad), axis: ScanPoint(0, 0, 1))
            let q = simd_normalize((baseRot * jitterRot).vector)
            let pose = ScanPose(translationM: eye, quaternionXyzw: q)
            let rotMatrix = simd_float3x3(simd_quatf(vector: q))

            if lastCandidate.map({ simd_distance($0, eye) >= 0.02 }) ?? true {
                candidates += 1
                lastCandidate = eye
            }

            // Ray-cast full cluttered room from this handheld camera pose
            var trueDepth = [Float](repeating: 0, count: pixelCount)
            var measuredDepth = [Float](repeating: 0, count: pixelCount)
            var confidence = [UInt8](repeating: 0, count: pixelCount)
            var surfaceKinds = [SurfaceKind](repeating: .wall, count: pixelCount)
            var colors = [ScanPoint](repeating: .zero, count: pixelCount)
            var flyingMask = [Bool](repeating: false, count: pixelCount)

            for y in 0..<k.height {
                for x in 0..<k.width {
                    let idx = y * k.width + x
                    let rayLocal = k.project(x, y, 1)
                    let rayDir = simd_normalize(rotMatrix * rayLocal)
                    guard let hit = scene.raycast(origin: eye, dir: rayDir) else { continue }
                    // Axial depth z = distance along optical +Z axis
                    let axialZ = hit.distance / simd_length(rayLocal)
                    guard axialZ >= 0.05, axialZ <= 6.50 else { continue }
                    trueDepth[idx] = axialZ
                    surfaceKinds[idx] = hit.kind
                    colors[idx] = hit.color
                    // 4% LiDAR dropouts
                    if rng.uniform01() < 0.04 {
                        measuredDepth[idx] = 0
                        confidence[idx] = 0
                    } else {
                        // Realistic LiDAR depth noise ±2.5 mm
                        let noisy = axialZ + rng.gaussian(sigma: 0.001, clamp: 0.0025)
                        measuredDepth[idx] = max(0.05, min(6.55, noisy))
                        confidence[idx] = hit.kind == .wall ? 1 : 2
                    }
                }
            }

            // Inject realistic flying silhouette pixels jumping between ~0.45m foreground and 2.5m room wall
            for y in 1..<(k.height - 1) {
                for x in 1..<(k.width - 1) {
                    let idx = y * k.width + x
                    let z0 = trueDepth[idx]
                    guard z0 > 0, confidence[idx] > 0 else { continue }
                    let neighbors = [
                        trueDepth[idx - 1], trueDepth[idx + 1],
                        trueDepth[idx - k.width], trueDepth[idx + k.width],
                    ]
                    let maxJump = neighbors.reduce(Float(0)) { acc, n in
                        n > 0 ? max(acc, abs(n - z0)) : acc
                    }
                    if maxJump > max(0.30, 0.25 * z0) {
                        // Mixed-return flying pixel spanning the silhouette jump (0.45m -> 2.5m)
                        let farZ = neighbors.max() ?? 2.5
                        let nearZ = min(z0, neighbors.filter { $0 > 0 }.min() ?? z0)
                        let frac = rng.uniform(0.20, 0.80)
                        measuredDepth[idx] = min(6.50, nearZ + frac * (farZ - nearZ))
                        confidence[idx] = 1
                        flyingMask[idx] = true
                    }
                }
            }
            // Also inject explicit isolated edge spikes jumping from ~0.45m directly to 0.70–2.50m
            for _ in 0..<18 {
                let x = Int(rng.nextU64() % UInt64(k.width - 2)) + 1
                let y = Int(rng.nextU64() % UInt64(k.height - 2)) + 1
                let idx = y * k.width + x
                if measuredDepth[idx] > 0 && measuredDepth[idx] < 0.70 && !flyingMask[idx] {
                    measuredDepth[idx] = rng.uniform(0.85, 2.50)
                    confidence[idx] = 1
                    flyingMask[idx] = true
                }
            }

            let validCount = confidence.reduce(0) { $0 + ($1 > 0 ? 1 : 0) }
            // Occasional brief tracking blip (~3%) and motion spike (~2%)
            let limitedTracking = tick > 0 && tick % 37 == 36
            let imuSpike = tick > 0 && tick % 49 == 48
            let decision = gate.evaluate(
                time: time,
                tracking: limitedTracking ? .limited : .normal,
                pose: pose,
                validDepth: validCount,
                imuSpeed: imuSpike ? 1.35 : walkSpeed,
                exposure: 1.0 / 320.0,
                focalPixels: Double(k.fx),
                width: k.width,
                laplacian: 85.0,
                highlightFraction: 0.02
            )
            coverage.observe(tracking: limitedTracking ? .limited : .normal,
                             validDepth: validCount, depthPixels: pixelCount)

            if decision.acceptDepth {
                let depthAt: (Int, Int) -> Float = { x, y in measuredDepth[y * k.width + x] }
                let confAt: (Int, Int) -> UInt8 = { x, y in confidence[y * k.width + x] }

                if roi == nil {
                    roi = ScanROI.lock(pose: pose, width: k.width, height: k.height,
                                       mode: .object, radiusM: ScanROI.defaultRadius(for: .object),
                                       depthAt: depthAt, confidenceAt: confAt)
                    if let locked = roi {
                        let viewArea = Double(scene.orbitRadiusM * scene.orbitRadiusM * Float(pixelCount) / (2 * k.fx * k.fy))
                        areaTarget = max(0.005, min(viewArea, Double(locked.radiusM * locked.radiusM) * 1.5))
                    }
                }
                guard let activeROI = roi else { throw ScanError("Failed to lock ROI in \(scene.name)") }

                let radiusSquared = min(Float(1.15 * areaTarget / .pi), activeROI.radiusM * activeROI.radiusM)
                for y in 0..<k.height {
                    for x in 0..<k.width {
                        let idx = y * k.width + x
                        let qVal = confidence[idx]
                        guard qVal > 0 else { continue }
                        let z = measuredDepth[idx]
                        let stable = DepthFilter.isStableDepth(x: x, y: y, width: k.width, height: k.height, depthAt: depthAt)
                        if flyingMask[idx] {
                            totalFlyingSpikes += 1
                            if !stable { rejectedFlyingSpikes += 1 }
                        }
                        guard stable else { continue }
                        let worldP = pose.world(k.project(x, y, z))
                        guard activeROI.contains(worldP) else { continue }
                        if simd_distance_squared(worldP, activeROI.center) <= radiusSquared {
                            footprint.insert(SIMD3<Int32>((worldP / 0.01).rounded(.down)))
                        }
                        if cloud.add(worldP, color: colors[idx], confidence: qVal, frame: accepted, roi: activeROI) {
                            if !flyingMask[idx] {
                                switch surfaceKinds[idx] {
                                case .wall: wallPointsInCloud += 1
                                case .clutter: clutterPointsInCloud += 1
                                case .target: targetPointsInCloud += 1
                                case .desk: break
                                }
                            }
                        }
                    }
                }

                coverage.area(camera: eye, center: activeROI.center,
                              squareMeters: Double(footprint.count) * 0.0001, target: areaTarget)
                coverage.support(confirmed: cloud.confirmed, occupied: cloud.cells.count)

                // Serialize real .d16, .c8, and .jpg payloads for sampled keyframes to test full bundle pipeline
                if keyframes.count < 16 {
                    let frameIndex = keyframes.count
                    let name = String(format: "f%06d", frameIndex)
                    let timeUs = Int64((time * 1e6).rounded())
                    var axial = [UInt16](repeating: 0, count: pixelCount)
                    var confData = Data(count: pixelCount)
                    for i in 0..<pixelCount {
                        let z = measuredDepth[i]
                        let units = (z * 10000).rounded()
                        if z.isFinite, units >= 1, units <= 65535, confidence[i] <= 2 {
                            axial[i] = UInt16(units).littleEndian
                            confData[i] = confidence[i]
                        }
                    }
                    try axial.withUnsafeBytes {
                        try Data($0).write(to: folder.appendingPathComponent(name + ".d16"))
                    }
                    try confData.write(to: folder.appendingPathComponent(name + ".c8"))
                    var rgbEntry: ScanRGB?
                    if decision.saveRGB && frameIndex % 4 == 0 {
                        let jpeg = try makeSyntheticJPEG(width: k.width, height: k.height)
                        try jpeg.write(to: folder.appendingPathComponent(name + ".jpg"))
                        rgbEntry = ScanRGB(path: name + ".jpg", timeUs: timeUs, intrinsics: k, rgbToWorld: pose)
                    }
                    let depthDesc = ScanDepth(path: name + ".d16", timeUs: timeUs, source: .lidar,
                                              intrinsics: k, confidence: ScanConfidence(path: name + ".c8"))
                    keyframes.append(ScanFrame(timeUs: timeUs, tracking: .normal, cameraToWorld: pose,
                                               depth: depthDesc, rgb: rgbEntry,
                                               gravity: ScanPoint(0, -1, 0),
                                               angularSpeedRadS: decision.speed, pressurePa: 101_325))
                }

                accepted += 1
            }

            try check(coverage.captureCoveragePct >= previousCoverage && coverage.captureCoveragePct <= 100,
                      "Coverage regressed in \(scene.name)")
            previousCoverage = coverage.captureCoveragePct
        }

        guard let activeROI = roi else { throw ScanError("ROI was never locked in \(scene.name)") }

        // 1. Verify ROI locked tightly around the foreground object, NOT the 2.5m wall
        let centerErrorM = simd_distance(activeROI.center, targetCenter)
        try check(centerErrorM < 0.08, "ROI center drifted too far (\(centerErrorM) m) in \(scene.name)")

        // 2. Verify flying-pixel filter removes >95% of silhouette edge spikes
        try check(totalFlyingSpikes > 500, "Simulation must inject substantial silhouette flying pixels")
        let flyingRejectRate = Double(rejectedFlyingSpikes) / Double(totalFlyingSpikes)
        try check(flyingRejectRate > 0.95,
                  "Flying-pixel rejection too low: \(String(format: "%.2f%%", flyingRejectRate * 100)) (\(rejectedFlyingSpikes)/\(totalFlyingSpikes)) in \(scene.name)")

        // 3. Verify 0 wall points and 0 distant clutter points enter VoxelCloud, while target is well sampled
        try check(wallPointsInCloud == 0, "Wall points leaked into VoxelCloud (\(wallPointsInCloud)) in \(scene.name)")
        try check(clutterPointsInCloud == 0, "Distant clutter leaked into VoxelCloud (\(clutterPointsInCloud)) in \(scene.name)")
        try check(targetPointsInCloud > 200, "Target object poorly sampled (\(targetPointsInCloud)) in \(scene.name)")

        // 4. Verify frame acceptance >85% and monotonic 100% coverage
        let acceptRate = Double(accepted) / Double(max(1, candidates))
        try check(acceptRate > 0.85,
                  "Frame acceptance rate \(String(format: "%.1f%%", acceptRate * 100)) <= 85% in \(scene.name)")
        try check(coverage.captureCoveragePct == 100.0,
                  "Coverage did not reach 100% (\(coverage.captureCoveragePct)%) in \(scene.name)")

        // 5. Simulate whole-room ARMeshAnchor export -> ROI crop -> companion f000000.stl
        let wholeRoomTriangles = scene.wholeRoomTriangles()
        guard let uncroppedBounds = ScaleCalibration.bounds(ScanSurface(triangles: wholeRoomTriangles)) else {
            throw ScanError("Uncropped room bounds missing")
        }
        let uncroppedExtentMm = ScaleCalibration.dimensions(uncroppedBounds)
        try check(uncroppedExtentMm.x > 4900 && uncroppedExtentMm.z > 4900,
                  "Whole-room mesh fixture must span ~5000 mm walls")

        let croppedTriangles = activeROI.clip(wholeRoomTriangles)
        try check(!croppedTriangles.isEmpty, "ROI-cropped ARMeshAnchor triangles must not be empty")
        var surface = ScanSurface(points: cloud.cells.values.map(\.point), triangles: croppedTriangles)
        guard let exportedBounds = ScaleCalibration.bounds(surface) else {
            throw ScanError("Exported surface bounds missing")
        }
        surface.modelBounds = exportedBounds
        coverage.rebin(around: exportedBounds.center)

        let exportedSizeMm = ScaleCalibration.dimensions(exportedBounds)
        let maxAllowedMm = Float(2.0 * activeROI.clipHalfExtent * 1000.0) + 1.0
        try check(exportedSizeMm.x <= maxAllowedMm && exportedSizeMm.y <= maxAllowedMm && exportedSizeMm.z <= maxAllowedMm,
                  "Exported bounds polluted by room walls: \(exportedSizeMm) mm (limit \(maxAllowedMm) mm)")
        try check(exportedSizeMm.x < 1000 && exportedSizeMm.y < 1000 && exportedSizeMm.z < 1000,
                  "Exported bounds must stay tightly around object, never 2500mm: \(exportedSizeMm)")

        // Target object must be 100% enclosed by exported manifest.bounds
        for axis in 0..<3 {
            try check(exportedBounds.min[axis] <= scene.targetBounds.min[axis] + 1e-4 &&
                      exportedBounds.max[axis] >= scene.targetBounds.max[axis] - 1e-4,
                      "Exported bounds clipped the target object on axis \(axis)")
        }

        // Write companion ROI-cropped STL alongside depth/confidence/RGB frames
        let stlURL = folder.appendingPathComponent("f000000.stl")
        try BinarySTLWriter.write(croppedTriangles, to: stlURL)
        var manifest = ScanManifest(
            device: ScanDevice(model: "iPhone17,2", osVersion: "26.0"),
            sensors: [.lidar, .rgb, .imu, .barometer],
            mode: .object,
            buildGoal: .cloneMesh,
            prompt: "",
            bounds: exportedBounds
        )
        manifest.gravity = ScanPoint(0, -1, 0)
        manifest.coverage = coverage.grid
        manifest.keyframes = keyframes
        manifest.meshes = [ScanMesh(path: stlURL.lastPathComponent)]

        let zipURL = try ScanBundleWriter.write(manifest, in: folder)
        try verifyZipAndStrictSchemaV1(zipURL: zipURL, maxExtentMm: Double(maxAllowedMm))

        let statsLine = String(
            format: "accept=%d/%d (%.1f%%), flyingRejected=%.1f%% (%d/%d), coverage=%.0f%%, bounds=%.0f×%.0f×%.0fmm (was %.0fmm), stl=%d tris, zip=OK",
            accepted, candidates, acceptRate * 100,
            flyingRejectRate * 100, rejectedFlyingSpikes, totalFlyingSpikes,
            coverage.captureCoveragePct,
            Double(exportedSizeMm.x), Double(exportedSizeMm.y), Double(exportedSizeMm.z), Double(uncroppedExtentMm.x),
            croppedTriangles.count
        )
        print("room[\(scene.name)]: \(statsLine)")
    }

    private static func verifyMidScanROIShrinkPrunesClutter() throws {
        let largeROI = ScanROI(center: .zero, radiusM: ScanROI.defaultRadius(for: .area))
        var cloud = VoxelCloud()
        // Add target object points at origin + desk clutter at 0.70 m away
        for i in 0..<20 {
            let x = Float(i) * 0.004 - 0.04
            cloud.add(ScanPoint(x, 0.01, 0), color: ScanPoint(0.5, 0.5, 0.5), confidence: 2, frame: 0, roi: largeROI)
            cloud.add(ScanPoint(0.70 + Float(i) * 0.004, 0.05, 0), color: ScanPoint(0.2, 0.3, 0.5), confidence: 2, frame: 0, roi: largeROI)
        }
        guard let beforeBox = cloud.box else { throw ScanError("Missing pre-prune box") }
        try check((beforeBox.max.x - beforeBox.min.x) > 0.70, "Large ROI should initially contain 0.7m clutter")

        let smallROI = ScanROI(center: .zero, radiusM: ScanVolumePreset.small.radiusM)
        cloud.prune(to: smallROI)
        guard let afterBox = cloud.box else { throw ScanError("Missing post-prune box") }
        let spanMm = ScaleCalibration.dimensions(afterBox)
        try check(spanMm.x < 100 && cloud.cells.values.allSatisfy { smallROI.contains($0.point.position) },
                  "Mid-scan shrink to Small 25cm failed to purge 0.7m clutter: \(spanMm)")
        print(String(format: "roi-shrink: 0.85m (%.0fmm with clutter) -> 0.25m Small (%.0fmm target only) OK",
                     Double(beforeBox.max.x - beforeBox.min.x) * 1000, Double(spanMm.x)))
    }

    // MARK: - Synthetic JPEG + Independent ZIP/CRC/SHA-256 + Strict scan-v1.schema.json Verifier

    private static func makeSyntheticJPEG(width: Int, height: Int) throws -> Data {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                                  bytesPerRow: width * 4, space: colorSpace,
                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else {
            throw ScanError("Failed to create CGContext")
        }
        ctx.setFillColor(red: 0.25, green: 0.45, blue: 0.65, alpha: 1.0)
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
        guard let cgImage = ctx.makeImage() else { throw ScanError("Failed to create CGImage") }
        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out as CFMutableData, "public.jpeg" as CFString, 1, nil) else {
            throw ScanError("Failed to create JPEG destination")
        }
        CGImageDestinationAddImage(dest, cgImage, nil)
        guard CGImageDestinationFinalize(dest) else { throw ScanError("Failed to finalize JPEG") }
        return out as Data
    }

    private static func rawInflate(_ compressed: Data, expectedSize: Int) throws -> Data {
        let stream = UnsafeMutablePointer<z_stream>.allocate(capacity: 1)
        stream.initialize(to: z_stream())
        let initCode = inflateInit2_(stream, -MAX_WBITS, ZLIB_VERSION, Int32(MemoryLayout<z_stream>.size))
        guard initCode == Z_OK else {
            stream.deinitialize(count: 1)
            stream.deallocate()
            throw ScanError("inflateInit2_ failed: \(initCode)")
        }
        defer {
            inflateEnd(stream)
            stream.deinitialize(count: 1)
            stream.deallocate()
        }
        var output = Data()
        output.reserveCapacity(expectedSize)
        try compressed.withUnsafeBytes { raw in
            stream.pointee.next_in = UnsafeMutablePointer(mutating: raw.bindMemory(to: UInt8.self).baseAddress)
            stream.pointee.avail_in = uInt(compressed.count)
            while true {
                var chunk = Data(count: 65536)
                let code = chunk.withUnsafeMutableBytes { buf -> Int32 in
                    stream.pointee.next_out = buf.bindMemory(to: UInt8.self).baseAddress
                    stream.pointee.avail_out = uInt(buf.count)
                    return inflate(stream, Z_NO_FLUSH)
                }
                let produced = 65536 - Int(stream.pointee.avail_out)
                if produced > 0 { output.append(chunk.prefix(produced)) }
                if code == Z_STREAM_END { break }
                guard code == Z_OK else { throw ScanError("zlib inflate error \(code)") }
                if produced == 0 && stream.pointee.avail_in == 0 {
                    throw ScanError("Truncated deflate stream")
                }
            }
        }
        try check(output.count == expectedSize, "Inflated size mismatch: \(output.count) != \(expectedSize)")
        return output
    }

    private static func readU16(_ data: Data, _ offset: Int) -> UInt16 {
        UInt16(littleEndian: data.withUnsafeBytes { $0.loadUnaligned(fromByteOffset: offset, as: UInt16.self) })
    }

    private static func readU32(_ data: Data, _ offset: Int) -> UInt32 {
        UInt32(littleEndian: data.withUnsafeBytes { $0.loadUnaligned(fromByteOffset: offset, as: UInt32.self) })
    }

    /// Independently parses the raw ZIP bytes (EOCD, Central Directory, Local Headers),
    /// verifies zlib CRC-32 and SHA-256 on every entry, and validates `scan.json` strictly
    /// against `docs/scan-v1.schema.json` (including required keys & additionalProperties=false).
    private static func verifyZipAndStrictSchemaV1(zipURL: URL, maxExtentMm: Double) throws {
        let zip = try Data(contentsOf: zipURL)
        try check(zip.count >= 22 && zip.count <= ScanBundleWriter.maxBytes, "ZIP size bounds")

        // 1. Verify EOCD (no comment, no split archive, no ZIP64)
        let eocd = zip.count - 22
        try check(readU32(zip, eocd) == 0x06054b50, "Invalid ZIP EOCD signature")
        try check(readU16(zip, eocd + 4) == 0 && readU16(zip, eocd + 6) == 0, "Split archive forbidden")
        let entryCount = Int(readU16(zip, eocd + 8))
        try check(entryCount == Int(readU16(zip, eocd + 10)) && (1...6149).contains(entryCount), "Invalid EOCD count")
        let cdSize = Int(readU32(zip, eocd + 12))
        let cdOffset = Int(readU32(zip, eocd + 16))
        try check(readU16(zip, eocd + 20) == 0, "ZIP comment forbidden")
        try check(cdOffset + cdSize + 22 == zip.count, "Central directory bounds mismatch")

        // 2. Parse Central Directory & Local File Headers, verify CRC-32 & compression limits
        var entries: [String: Data] = [:]
        var cursor = cdOffset
        for _ in 0..<entryCount {
            try check(cursor + 46 <= cdOffset + cdSize, "Truncated central directory entry")
            try check(readU32(zip, cursor) == 0x02014b50, "Invalid CD header signature")
            let flags = readU16(zip, cursor + 8)
            let method = readU16(zip, cursor + 10)
            let cdCRC = readU32(zip, cursor + 16)
            let compSize = Int(readU32(zip, cursor + 20))
            let uncompSize = Int(readU32(zip, cursor + 24))
            let nameLen = Int(readU16(zip, cursor + 28))
            let extraLen = Int(readU16(zip, cursor + 30))
            let commentLen = Int(readU16(zip, cursor + 32))
            let localOffset = Int(readU32(zip, cursor + 42))
            try check((flags & 0x9) == 0, "Encrypted or data-descriptor ZIP entries forbidden")
            try check(method == 0 || method == 8, "Only Stored/Deflated allowed")
            try check(uncompSize <= max(65536, compSize * 100), "Compression ratio limit exceeded")

            let nameStart = cursor + 46
            let name = String(decoding: zip[nameStart..<(nameStart + nameLen)], as: UTF8.self)
            try check(entries[name] == nil, "Duplicate ZIP entry \(name)")
            cursor = nameStart + nameLen + extraLen + commentLen

            // Verify matching Local File Header
            try check(localOffset + 30 <= cdOffset, "Local header offset out of range")
            try check(readU32(zip, localOffset) == 0x04034b50, "Invalid local header signature")
            try check(readU16(zip, localOffset + 8) == method, "Method mismatch local vs CD")
            try check(readU32(zip, localOffset + 14) == cdCRC, "CRC mismatch local vs CD")
            try check(Int(readU32(zip, localOffset + 18)) == compSize, "Compressed size mismatch")
            try check(Int(readU32(zip, localOffset + 22)) == uncompSize, "Uncompressed size mismatch")
            let localNameLen = Int(readU16(zip, localOffset + 26))
            let localExtraLen = Int(readU16(zip, localOffset + 28))
            let payloadStart = localOffset + 30 + localNameLen + localExtraLen
            try check(payloadStart + compSize <= cdOffset, "Payload overflows central directory")
            let rawPayload = Data(zip[payloadStart..<(payloadStart + compSize)])
            let payload = method == 8 ? try rawInflate(rawPayload, expectedSize: uncompSize) : rawPayload
            try check(payload.count == uncompSize, "Extracted length mismatch for \(name)")

            // Independent CRC-32 check
            let computedCRC = payload.withUnsafeBytes { raw in
                crc32(0, raw.bindMemory(to: UInt8.self).baseAddress, uInt(payload.count))
            }
            try check(UInt32(truncatingIfNeeded: computedCRC) == cdCRC, "CRC-32 mismatch for \(name)")
            entries[name] = payload
        }
        try check(cursor == cdOffset + cdSize, "Central directory length mismatch")

        // 3. Strict scan-v1.schema.json validation on scan.json extracted directly from the ZIP
        guard let manifestBytes = entries["scan.json"] else { throw ScanError("Missing scan.json in ZIP") }
        try check(manifestBytes.count <= 4 * 1024 * 1024, "scan.json exceeds 4 MiB")
        guard let root = try JSONSerialization.jsonObject(with: manifestBytes) as? [String: Any] else {
            throw ScanError("scan.json must be a JSON object")
        }
        let requiredRoot: Set<String> = [
            "schemaVersion", "captureId", "capturedAt", "device", "sensors", "mode",
            "buildGoal", "prompt", "world", "gravity", "bounds", "caliper",
            "coverage", "keyframes", "meshes", "files",
        ]
        let allowedRoot = requiredRoot.union(["fit"])
        let rootKeys = Set(root.keys)
        try check(requiredRoot.isSubset(of: rootKeys), "Missing required scan-v1 keys")
        try check(rootKeys.isSubset(of: allowedRoot), "Unexpected top-level scan-v1 keys: \(rootKeys.subtracting(allowedRoot))")
        try check((root["schemaVersion"] as? Int) == 1, "schemaVersion must be 1")
        try check((root["world"] as? String) == "right_handed_m", "world must be right_handed_m")
        if let captureId = root["captureId"] as? String {
            try check(captureId.range(of: #"^[a-f0-9]{32}\z"#, options: .regularExpression) != nil, "captureId regex")
        } else { throw ScanError("captureId must be string") }
        if let capturedAt = root["capturedAt"] as? String {
            try check(capturedAt.range(of: #"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]{1,9})?Z\z"#,
                                       options: .regularExpression) != nil, "capturedAt UTC regex")
        } else { throw ScanError("capturedAt must be string") }
        let buildGoal = root["buildGoal"] as? String ?? ""
        try check(["clone_mesh", "clone_cad", "build_around"].contains(buildGoal), "Invalid buildGoal")
        try check((buildGoal == "build_around") == (root["fit"] != nil), "fit policy presence mismatch")

        // Device object
        guard let device = root["device"] as? [String: Any],
              Set(device.keys) == ["platform", "model", "osVersion"],
              (device["platform"] as? String) == "ios" else { throw ScanError("Invalid device object") }

        // Bounds object
        guard let boundsObj = root["bounds"] as? [String: Any],
              Set(boundsObj.keys) == ["min", "max"],
              let bMin = boundsObj["min"] as? [Double], let bMax = boundsObj["max"] as? [Double],
              bMin.count == 3, bMax.count == 3 else { throw ScanError("Invalid bounds object") }
        for i in 0..<3 {
            let extMm = (bMax[i] - bMin[i]) * 1000.0
            try check(extMm > 0 && extMm <= maxExtentMm, "Schema bounds axis \(i) out of ROI range: \(extMm) mm")
        }

        // Coverage object
        guard let covObj = root["coverage"] as? [String: Any],
              Set(covObj.keys) == ["azimuthBins", "elevationBins", "hits", "validDepthFraction", "trackingFraction"],
              let az = covObj["azimuthBins"] as? Int, let el = covObj["elevationBins"] as? Int,
              let hits = covObj["hits"] as? [Int], hits.count == az * el else {
            throw ScanError("Invalid coverage object")
        }

        // Decode typed manifest and verify exact SHA-256 + byte counts + payloads against ZIP contents
        let decoded = try JSONDecoder().decode(ScanManifest.self, from: manifestBytes)
        try check(entries.count == 1 + decoded.files.count, "Undeclared ZIP entries")
        try check(Set(decoded.paths) == Set(decoded.files.map(\.path)), "Manifest paths vs files mismatch")
        try check(!decoded.meshes.isEmpty && decoded.meshes[0].path.hasSuffix(".stl"), "Missing companion ROI STL mesh")

        for file in decoded.files {
            guard let payload = entries[file.path] else { throw ScanError("Missing declared file \(file.path)") }
            try check(payload.count == file.bytes, "Byte count mismatch for \(file.path)")
            let digest = ScanBundleWriter.hex(SHA256.hash(data: payload))
            try check(digest == file.sha256, "SHA-256 mismatch for \(file.path)")
            if file.path.hasSuffix(".stl") {
                try check(payload.count >= 84, "STL too small")
                let triCount = Int(readU32(payload, 80))
                try check(triCount > 0 && payload.count == 84 + triCount * 50, "Invalid binary STL layout")
            } else if file.path.hasSuffix(".c8") {
                try check(payload.allSatisfy { $0 <= 2 }, "Invalid ARKit confidence value")
            } else if file.path.hasSuffix(".jpg") {
                try check(payload.count >= 4 && payload[0] == 0xFF && payload[1] == 0xD8, "Invalid JPEG header")
            }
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
        let zipURL = try ScanBundleWriter.write(manifest, in: folder)
        try verifyZipAndStrictSchemaV1(zipURL: zipURL, maxExtentMm: 1000)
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

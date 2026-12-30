import Foundation
import simd

struct CoverageEngine {
    struct Guidance {
        let azimuthDelta, elevationDelta: Double // degrees, signed shortest motion
        let direction: String
    }

    // The dial merges the 24 polar sectors into one overhead view. The wire
    // grid retains the measured azimuth and both hemispheres (24 x 8).
    private(set) var hits = [Int](repeating: 0, count: 73)
    private(set) var lowerHits = [Int](repeating: 0, count: 73)
    private(set) var grid = ScanCoverage()
    private(set) var voxelDensityPct = 0.0
    private(set) var guidance: Guidance?
    private(set) var flipped = false
    private var tracked = 0, total = 0, valid = 0, pixels = 0
    private var poses: [ScanPoint] = []

    private func pass(_ counts: [Int]) -> Double {
        100 * Double(counts.filter { $0 > 0 }.count) / 73
    }
    var upperPassPct: Double { pass(hits) }
    var lowerPassPct: Double { pass(lowerHits) }
    var captureCoveragePct: Double {
        let views = flipped ? (upperPassPct + lowerPassPct) / 2 : upperPassPct
        // Viewpoints contribute 80% of progress. Repeated support unlocks the rest.
        let combined = views * (0.8 + voxelDensityPct * 0.002)
        return min(combined, views < 100 || voxelDensityPct < 100 ? 99 : 100)
    }

    mutating func observe(tracking: Tracking, validDepth: Int = 0, depthPixels: Int = 0) {
        total += 1
        if tracking == .normal { tracked += 1 }
        if tracking != .unposed { grid.trackingFraction = Double(tracked) / Double(total) }
        pixels += depthPixels
        valid += validDepth
        if pixels > 0 { grid.validDepthFraction = Double(valid) / Double(pixels) }
    }

    mutating func support(confirmed: Int, occupied: Int) {
        // A confirmed cell has observations from at least two distinct keyframes.
        voxelDensityPct = min(100, 100 * Double(confirmed) / max(500, Double(occupied) * 0.65))
    }

    mutating func record(camera: ScanPoint, center: ScanPoint) {
        poses.append(camera)
        rebin(around: center)
    }

    mutating func record(cameras: [ScanPoint], center: ScanPoint) {
        poses.append(contentsOf: cameras)
        rebin(around: center)
    }

    // Recompute after refinement of the bounds. Y up -> Z up via (x,-z,y).
    mutating func rebin(around center: ScanPoint) {
        grid.hits = Array(repeating: 0, count: 192)
        hits = Array(repeating: 0, count: 73)
        lowerHits = hits
        var last: (Double, Double)?
        for camera in poses {
            let p = camera - center
            guard simd_length_squared(p) > 1e-10 else { continue }
            let a = (atan2(-Double(p.z), Double(p.x)) * 180 / .pi + 360).truncatingRemainder(dividingBy: 360)
            let e = atan2(Double(p.y), hypot(Double(p.x), Double(p.z))) * 180 / .pi
            let az = min(23, Int(a / 15))
            let bin = min(7, max(0, Int((e + 90) / 22.5))) * 24 + az
            grid.hits[bin] = min(65535, grid.hits[bin] + 1)
            let dial = abs(e) >= 67.5 ? 72 : Int(abs(e) / 22.5) * 24 + az
            if e < 0 { lowerHits[dial] += 1 } else { hits[dial] += 1 }
            last = (a, e)
        }
        if let (a, e) = last {
            guidance = nearest(a, e, lower: flipped && lowerPassPct < 100)
        }
    }

    mutating func beginFlippedPass() { flipped = true }

    private func nearest(_ a: Double, _ e: Double, lower: Bool) -> Guidance? {
        let counts = lower ? lowerHits : hits
        var best = -Double.infinity
        var result: Guidance?
        for i in counts.indices where counts[i] == 0 {
            let az = i == 72 ? a : (Double(i % 24) + 0.5) * 15
            let el = (i == 72 ? 90 : (Double(i / 24) + 0.5) * 22.5) * (lower ? -1 : 1)
            let delta = (az - a + 540).truncatingRemainder(dividingBy: 360) - 180
            let r = Double.pi / 180
            let dot = sin(e*r) * sin(el*r) + cos(e*r) * cos(el*r) * cos(delta*r)
            guard dot > best else { continue }
            best = dot
            let side = ["right", "back-right", "back", "back-left", "left", "front-left", "front", "front-right"][Int((az + 22.5) / 45) % 8]
            let movement = abs(el - e) < 10 ? "Move around" : el > e ? "Move higher" : "Move lower"
            let phrase = i == 72 ? (lower ? "Capture the underside" : "Move directly overhead") : "\(movement) on the \(side)"
            result = Guidance(azimuthDelta: delta, elevationDelta: el - e, direction: phrase)
        }
        return result
    }
}

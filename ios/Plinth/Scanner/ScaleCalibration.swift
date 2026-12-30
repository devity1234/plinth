import Foundation
import simd

enum ScaleCalibration {
    struct Reference {
        let pointA, pointB: ScanPoint
        let knownMm: Double
        var weight: Double = 1
        var measuredMm: Double { Double(simd_distance(pointA, pointB)) * 1000 }
    }

    static func lock(_ references: [Reference]) throws -> CaliperCalibration {
        guard let first = references.first else { throw ScanError("Select two points first.") }
        var numerator = 0.0, denominator = 0.0
        for r in references {
            let d = r.measuredMm
            guard d > 0.001, d.isFinite, r.knownMm > 0, r.knownMm <= 1e6,
                  r.weight.isFinite, r.weight > 0 else { throw ScanError("Check the pin separation and reference length.") }
            numerator += r.weight * d * r.knownMm
            denominator += r.weight * d * d
        }
        let s = numerator / denominator
        guard s.isFinite, s > 0 else { throw ScanError("Invalid caliper scale.") }
        return CaliperCalibration(pointA: first.pointA, pointB: first.pointB, knownMm: first.knownMm,
                                  measuredMm: first.measuredMm, scaleFactor: s)
    }

    static func warnings(_ c: CaliperCalibration) -> [String] {
        var result: [String] = []
        if abs(c.scaleFactor - 1) > 0.1 { result.append("Scale changes by over 10%. Verify units and pin positions.") }
        if c.measuredMm < 20 { result.append("Use a longer reference to reduce pin placement error.") }
        return result
    }

    static func bounds(_ surface: ScanSurface) -> ScanBounds? {
        guard let p = surface.triangles.first?.a ?? surface.points.first?.position else { return nil }
        var box = ScanBounds(min: p, max: p)
        if surface.triangles.isEmpty {
            for v in surface.points { box.include(v.position) }
        } else {
            for face in surface.triangles { box.include(face.a); box.include(face.b); box.include(face.c) }
        }
        return box
    }

    static func dimensions(_ box: ScanBounds, scale: Double = 1, inches: Bool = false) -> ScanPoint {
        (box.max - box.min) * Float(scale * 1000 / (inches ? 25.4 : 1))
    }
}

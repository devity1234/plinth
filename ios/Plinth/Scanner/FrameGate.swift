import Foundation

/// One gate per stream. No ARKit, wall clock or sensor dependencies.
struct FrameGate {
    static let minimumDepthPixels = 20

    struct Decision {
        let acceptDepth: Bool
        let saveRGB: Bool
        let speed: Double
        let glare: Bool
        var warnSpeed: Bool { speed > 0.8 }
    }

    private var previous: (time: Double, pose: ScanPose)?
    private var accepted: ScanPose?
    private var reference: Double?

    // Sign-invariant quaternion chord is accurate even at 60 Hz and tiny angles.
    private func angle(_ a: ScanPose, _ b: ScanPose) -> Double {
        let q = a.quaternionXyzw, r = b.quaternionXyzw
        let delta = (q * r).sum() < 0 ? q + r : q - r
        return 4 * asin(min(1, Double((delta * delta).sum()).squareRoot() / 2))
    }

    func isNovel(_ pose: ScanPose) -> Bool {
        guard let accepted else { return true }
        let d = accepted.translationM - pose.translationM
        return (d*d).sum() >= 0.02 * 0.02 || angle(accepted, pose) >= Double.pi / 30 - 1e-7
    }

    mutating func evaluate(time: Double, tracking: Tracking, pose: ScanPose, validDepth: Int,
                           imuSpeed: Double?, exposure: Double, focalPixels: Double, width: Int,
                           laplacian: Double?, highlightFraction: Double) -> Decision {
        let q = pose.quaternionXyzw
        let valid = tracking == .normal && time.isFinite &&
            (0..<3).allSatisfy { pose.translationM[$0].isFinite } && abs((q*q).sum() - 1) < 0.00019
        var speed = 0.0
        if valid {
            if exposure.isFinite, exposure > 0, let imuSpeed, imuSpeed.isFinite, imuSpeed >= 0 {
                speed = imuSpeed
            } else if let last = previous, time > last.time {
                speed = angle(last.pose, pose) / (time - last.time)
            }
            previous = (time, pose)
        } else {
            previous = nil
        }

        let depth = valid && validDepth >= Self.minimumDepthPixels && speed < 1.2 && isNovel(pose)
        if depth { accepted = pose }
        var sharp = false
        if let laplacian, laplacian.isFinite, laplacian >= 0 {
            // Adapt down as the field of view moves onto a less textured surface.
            let baseline = reference ?? laplacian
            sharp = laplacian >= baseline * 0.30
            reference = baseline * 0.75 + laplacian * 0.25
        }
        let duration = exposure > 0 && exposure.isFinite ? exposure : 0
        let blur = speed * duration * focalPixels * 1920 / Double(max(1, width))
        return Decision(acceptDepth: depth, saveRGB: depth && sharp && blur < 6,
                        speed: speed, glare: highlightFraction > 0.12)
    }

    static func guidedProgress(shots: Int, sectors: Int, complete: Bool) -> Double {
        if complete { return 100 }
        let count = min(1, Double(max(0, shots)) / 48)
        let orbit = sectors == 0 ? count : min(1, Double(sectors) / 24)
        return 95 * (0.65 * count + 0.35 * orbit)
    }

    static func areaProgress(squareMeters: Double, target: Double, sectors: Int) -> Double {
        guard target > 0 else { return 0 }
        return 70 * min(1, max(0, squareMeters) / target) + 30 * min(1, Double(max(0, sectors)) / 24)
    }
}

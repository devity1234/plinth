import CoreMotion
import Foundation
import simd

final class MotionSampler {
    struct Reading {
        let time, accelerationSquared: Double
        let rate: SIMD3<Double>
        let gravity: ScanPoint
    }
    struct Quality {
        let speed, accelerationRMS, blurPixels: Double
        let gravityDevice: ScanPoint
        // Single-shot TrueDepth macro only. LiDAR uses FrameGate independently.
        var stable: Bool { speed < 0.25 && blurPixels < 1 }

        // Device axes -> rear landscape sensor (right/up/back) -> AR world.
        func worldGravity(camera: simd_float4x4) -> ScanPoint {
            let g = gravityDevice
            let v = camera * SIMD4<Float>(-g.y, g.x, g.z, 0)
            return simd_normalize(ScanPoint(v.x, v.y, v.z))
        }
    }

    private let manager = CMMotionManager()
    private let altimeter = CMAltimeter()
    private let queue = OperationQueue()
    private let lock = NSLock()
    private var ring = [Reading?](repeating: nil, count: 256)
    private var index = 0
    private var pressure: Double?

    var pressurePa: Double? {
        lock.lock()
        defer { lock.unlock() }
        return pressure
    }

    func start() {
        queue.maxConcurrentOperationCount = 1
        if manager.isDeviceMotionAvailable {
            manager.deviceMotionUpdateInterval = 0.01
            manager.startDeviceMotionUpdates(using: .xArbitraryZVertical, to: queue) { [weak self] sample, _ in
                guard let self, let sample else { return }
                let w = sample.rotationRate, a = sample.userAcceleration, g = sample.gravity
                let reading = Reading(time: sample.timestamp,
                                      accelerationSquared: (a.x*a.x + a.y*a.y + a.z*a.z) * 9.80665 * 9.80665,
                                      rate: SIMD3(w.x, w.y, w.z), gravity: ScanPoint(Float(g.x), Float(g.y), Float(g.z)))
                self.lock.lock()
                self.ring[self.index] = reading
                self.index = (self.index + 1) % self.ring.count
                self.lock.unlock()
            }
        }
        if CMAltimeter.isRelativeAltitudeAvailable() {
            altimeter.startRelativeAltitudeUpdates(to: queue) { [weak self] sample, _ in
                guard let self, let sample else { return }
                let pa = sample.pressure.doubleValue * 1000
                self.lock.lock()
                self.pressure = pa > 0 && pa <= 200000 ? pa : nil
                self.lock.unlock()
            }
        }
    }

    func quality(at time: Double, focalPixels: Float, exposure: Double) -> Quality? {
        guard exposure > 0, exposure.isFinite else { return nil }
        var before: Reading?, after: Reading?
        var total = 0.0, count = 0
        lock.lock()
        // The ring is written in timestamp order. Walk only the recent window.
        for offset in 1...ring.count {
            guard let sample = ring[(index + ring.count - offset) % ring.count],
                  sample.time >= time - 0.080 else { break }
            guard sample.time <= time + 0.080 else { continue }
            if sample.time > time { after = sample }
            else if before == nil { before = sample }
            total += sample.accelerationSquared
            count += 1
        }
        lock.unlock()
        guard let a = before ?? after else { return nil }
        let b = after ?? a
        let f = b.time > a.time ? (time - a.time) / (b.time - a.time) : 0
        let speed = simd_length(a.rate + (b.rate - a.rate) * f)
        let gravity = a.gravity + (b.gravity - a.gravity) * Float(f)
        guard speed.isFinite, simd_length_squared(gravity) > 1e-8 else { return nil }
        let rms = sqrt(total / Double(count))
        return Quality(speed: speed, accelerationRMS: rms,
                       blurPixels: Double(focalPixels) * speed * exposure, gravityDevice: gravity)
    }

    func stop() {
        manager.stopDeviceMotionUpdates()
        altimeter.stopRelativeAltitudeUpdates()
    }

    deinit { stop() }
}

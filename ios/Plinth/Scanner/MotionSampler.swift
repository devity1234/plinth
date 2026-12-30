import CoreMotion
import Foundation
import simd

final class MotionSampler {
    struct Reading {
        let time, speed, accelerationSquared: Double
        let gravity: ScanPoint
    }
    struct Quality {
        let speed, accelerationRMS, blurPixels: Double
        let gravityDevice: ScanPoint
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
                let reading = Reading(time: sample.timestamp, speed: sqrt(w.x*w.x + w.y*w.y + w.z*w.z),
                                      accelerationSquared: (a.x*a.x + a.y*a.y + a.z*a.z) * 9.80665 * 9.80665,
                                      gravity: ScanPoint(Float(g.x), Float(g.y), Float(g.z)))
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
        lock.lock()
        let samples = ring.compactMap { $0 }.filter { abs($0.time - time) <= 0.05 }
        lock.unlock()
        guard let near = samples.min(by: { abs($0.time - time) < abs($1.time - time) }),
              abs(near.time - time) <= 0.03, exposure > 0 else { return nil }
        let rms = sqrt(samples.reduce(0) { $0 + $1.accelerationSquared } / Double(samples.count))
        return Quality(speed: near.speed, accelerationRMS: rms,
                       blurPixels: Double(focalPixels) * near.speed * exposure, gravityDevice: near.gravity)
    }

    func stop() {
        manager.stopDeviceMotionUpdates()
        altimeter.stopRelativeAltitudeUpdates()
    }

    deinit { stop() }
}

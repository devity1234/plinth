import ARKit
import AVFoundation
import CoreMotion
import UIKit
#if os(iOS) && !targetEnvironment(simulator)
import RealityKit
import SwiftUI
#endif

struct ScanCapabilities {
    let device: ScanDevice
    let guidedObject: Bool
    let reconstruction: Bool
    let lidar: Bool
    let meshReconstruction: Bool
    let trueDepth: Bool
    let highResCapture: Bool
    let barometer: Bool
    let motion: Bool

    #if os(iOS) && !targetEnvironment(simulator)
    @available(iOS 17.0, *)
    @MainActor private static var objectSupport: (Bool, Bool) {
        (ObjectCaptureSession.isSupported, PhotogrammetrySession.isSupported)
    }
    #endif

    @MainActor init() {
        var info = utsname()
        uname(&info)
        let model = withUnsafeBytes(of: &info.machine) {
            String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self)
        }
        #if targetEnvironment(simulator)
        device = ScanDevice(model: "Simulator synthetic block (\(model))", osVersion: UIDevice.current.systemVersion)
        #else
        device = ScanDevice(model: model, osVersion: UIDevice.current.systemVersion)
        #endif
        barometer = CMAltimeter.isRelativeAltitudeAvailable()
        motion = CMMotionManager().isDeviceMotionAvailable
        trueDepth = AVCaptureDevice.default(.builtInTrueDepthCamera, for: .video, position: .front) != nil
        lidar = ARWorldTrackingConfiguration.supportsFrameSemantics(.sceneDepth)
        meshReconstruction = ARWorldTrackingConfiguration.supportsSceneReconstruction(.meshWithClassification)
            || ARWorldTrackingConfiguration.supportsSceneReconstruction(.mesh)
        highResCapture = ARWorldTrackingConfiguration.recommendedVideoFormatForHighResolutionFrameCapturing != nil
        #if os(iOS) && !targetEnvironment(simulator)
        if #available(iOS 17.0, *) {
            (guidedObject, reconstruction) = Self.objectSupport
            return
        }
        #endif
        guidedObject = false
        reconstruction = false
    }
}

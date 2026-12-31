import ARKit
import SceneKit
import SwiftUI

/// The live camera, full screen. Only the top bar and the bottom controls take touches, so
/// Object Capture's box handles and dial work everywhere else.
struct ScanCaptureView: View {
    @ObservedObject var coordinator: ScanCoordinator
    let close: () -> Void
    let reset: () -> Void
    @State private var flipping = false
    /// Guided capture only: look at what has been scanned so far.
    @State private var showCloud = false
    /// Live LiDAR only: points instead of the mesh.
    @State private var showPoints = false

    /// Object Capture brings its own camera view and its own steps.
    private var guided: Bool { coordinator.guidedPreview != nil }
    private var state: String { coordinator.guidedState }
    private var telemetry: SensorTelemetry { coordinator.telemetry }
    private var percent: Int { Int(coordinator.coveragePct) }
    private var canShowCloud: Bool { guided && state == "capturing" && coordinator.pointCloudPreview != nil }
    private var liveMesh: Bool { !guided && coordinator.macroSession == nil && coordinator.arSession != nil }

    var body: some View {
        ZStack {
            viewport.ignoresSafeArea()
            if showCloud && canShowCloud, let cloud = coordinator.pointCloudPreview {
                cloud.background(Color.black).ignoresSafeArea()
            }
            VStack(spacing: 8) {
                topBar
                if liveMesh { surfaceToggle }
                Spacer(minLength: 0)
                hintPill
                controls.frame(maxWidth: 420)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .frame(maxWidth: 640)
        }
        .alert("Flip the part", isPresented: $flipping) {
            Button("It is flipped") {
                showCloud = false
                coordinator.beginNewScanPass(afterFlip: true)
            }
            Button("Not yet", role: .cancel) {}
        } message: {
            Text("Turn it over on the same stable spot so the underside faces up.")
        }
    }

    @ViewBuilder private var viewport: some View {
        if let preview = coordinator.guidedPreview {
            preview
        } else if let macro = coordinator.macroSession {
            ScanCameraPreview(session: macro)
        } else {
            ZStack {
                PointCloudRenderer(surface: coordinator.surface, display: .wireframe, session: coordinator.arSession)
                // Laid over the mesh view, so the mesh is still complete on the way back.
                if showPoints, let session = coordinator.arSession {
                    ScanLivePoints(session: session)
                }
            }
        }
    }

    // MARK: Top bar

    private var topBar: some View {
        HStack(alignment: .top, spacing: 8) {
            HStack(spacing: 8) {
                ScanIconButton(icon: "xmark", label: "Close", action: close)
                ScanIconButton(icon: "arrow.counterclockwise", label: "Start over", action: reset)
            }
            .frame(width: 96, alignment: .leading)
            progressPill
                .frame(maxWidth: .infinity)
                .allowsHitTesting(false)
            // Same width as the left side, so the pill stays in the middle.
            ZStack(alignment: .trailing) {
                Color.clear.frame(height: 44)
                if canShowCloud { cloudButton }
            }
            .frame(width: 96)
        }
    }

    private var cloudButton: some View {
        Button { showCloud.toggle() } label: {
            Text("3D")
                .font(.system(size: 15, weight: .bold))
                .foregroundColor(showCloud ? .white : ScanTheme.text)
                .frame(width: 44, height: 44)
                .background(showCloud ? ScanTheme.accent : Color.clear, in: Circle())
                .background(.ultraThinMaterial, in: Circle())
                .overlay(Circle().strokeBorder(ScanTheme.line))
        }
        .buttonStyle(ScanPressStyle())
        .accessibilityLabel(showCloud ? "Back to the camera" : "Show what you scanned so far")
        .accessibilityAddTraits(showCloud ? .isSelected : [])
    }

    private var progressPill: some View {
        VStack(spacing: 4) {
            // A macro scan is a single view, so it has no percentage.
            if coordinator.mode != .macro {
                HStack(spacing: 8) {
                    Text("\(percent)%")
                        .font(.headline.monospacedDigit())
                        .foregroundColor(ScanTheme.text)
                    ScanProgressBar(value: coordinator.coveragePct,
                                    color: percent >= 90 ? ScanTheme.emerald : ScanTheme.accent, height: 5)
                        .frame(maxWidth: 110)
                }
            }
            Text(subtitle)
                .font(.caption2.monospacedDigit())
                .foregroundColor(ScanTheme.muted)
                .lineLimit(1)
                .minimumScaleFactor(0.7)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 7)
        .frame(minHeight: 44)
        .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(ScanTheme.line))
    }

    private var subtitle: String {
        let shots = ScanTheme.count(telemetry.acceptedKeyframes)
        if guided { return "\(shots) photos" }
        if coordinator.mode == .macro { return telemetry.acceptedKeyframes > 0 ? "Sharp frame saved" : "Macro scan" }
        return String(format: "%.2f m²", coordinator.scannedAreaSqM) + " · \(shots) frames"
    }

    private var surfaceToggle: some View {
        HStack(spacing: 2) {
            surfaceChoice("Mesh", points: false)
            surfaceChoice("Points", points: true)
        }
        .padding(2)
        .background(.ultraThinMaterial, in: Capsule())
        .overlay(Capsule().strokeBorder(ScanTheme.line))
    }

    private func surfaceChoice(_ name: String, points: Bool) -> some View {
        let selected = showPoints == points
        return Button { showPoints = points } label: {
            Text(name)
                .font(.caption2.weight(.semibold))
                .foregroundColor(selected ? ScanTheme.text : ScanTheme.muted)
                .padding(.horizontal, 12)
                .frame(minHeight: 28)
                .background(selected ? ScanTheme.line : Color.clear, in: Capsule())
                .contentShape(Capsule())
        }
        .buttonStyle(ScanPressStyle())
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    // MARK: Hint

    private var hintPill: some View {
        Text(hint)
            .font(.footnote.weight(.semibold))
            .foregroundColor(ScanTheme.text)
            .lineLimit(1)
            .minimumScaleFactor(0.7)
            .padding(.horizontal, 16)
            .frame(minHeight: 36)
            .background(.ultraThinMaterial, in: Capsule())
            .overlay(Capsule().strokeBorder(ScanTheme.line))
            .allowsHitTesting(false)
    }

    private var hot: Bool { telemetry.thermalState == .serious || telemetry.thermalState == .critical }

    private var hint: String {
        if guided { return guidedHint }
        if let warning = coordinator.coach.warnings.first { return short(warning) }
        if hot { return "Phone is hot. Finish soon" }
        if coordinator.mode == .macro {
            return telemetry.acceptedKeyframes > 0 ? "Got it. Tap Finish scan" : "Hold 175–300 mm from the part"
        }
        if let direction = coordinator.coverage.guidance?.direction { return direction }
        return coordinator.mode == .area ? "Sweep slowly across the area" : "Walk slowly around the part"
    }

    private var guidedHint: String {
        switch state {
        case "ready": return warning ?? "Point at the part, then tap Detect"
        case "detecting": return warning ?? "Adjust box, then tap Start"
        case "capturing":
            if coordinator.passComplete {
                return coordinator.canFlip ? "Pass complete. Finish or Flip" : "Pass complete. Finish or scan again"
            }
            if let warning = warning { return warning }
            if hot { return "Phone is hot. Finish soon" }
            return "Walk slowly around the part"
        case "finishing", "completed": return "Finishing capture"
        default: return state.hasPrefix("failed") ? "Camera stopped. Start over" : "Starting the camera"
        }
    }

    /// Object Capture reports its hints as short code names, in no particular order.
    private var warning: String? {
        let known: [(String, String)] = [
            ("movingTooFast", "Move more slowly"),
            ("environmentTooDark", "Add more light"),
            ("environmentLowLight", "Add more light"),
            ("objectTooClose", "Move farther away"),
            ("objectTooFar", "Move closer"),
            ("outOfFieldOfView", "Keep the part in view"),
        ]
        return known.first { coordinator.coach.warnings.contains($0.0) }?.1
    }

    private func short(_ warning: String) -> String {
        warning.hasSuffix(".") ? String(warning.dropLast()) : warning
    }

    // MARK: Controls

    @ViewBuilder private var controls: some View {
        if guided {
            switch state {
            case "ready":
                Button("Detect part") { coordinator.startDetecting() }.buttonStyle(ScanButtonStyle())
            case "detecting":
                HStack(spacing: 8) {
                    Button("Reset box") { coordinator.resetDetection() }.buttonStyle(ScanChipStyle())
                    Button("Start capture") { coordinator.startCapturing() }.buttonStyle(ScanButtonStyle())
                }
            case "capturing":
                VStack(spacing: 8) {
                    if coordinator.passComplete { passButtons }
                    Button("Finish") { coordinator.finish() }
                        .buttonStyle(ScanButtonStyle())
                        .disabled(!coordinator.canFinish)
                }
            case "finishing", "completed":
                Button("Finishing…") {}.buttonStyle(ScanButtonStyle()).disabled(true)
            default:
                if state.hasPrefix("failed") {
                    Button("Start over", action: reset).buttonStyle(ScanButtonStyle())
                } else {
                    Button("Starting the camera…") {}.buttonStyle(ScanButtonStyle()).disabled(true)
                }
            }
        } else {
            Button("Finish scan") { coordinator.finish() }
                .buttonStyle(ScanButtonStyle())
                .disabled(!coordinator.canFinish)
        }
    }

    private var passButtons: some View {
        HStack(spacing: 8) {
            if coordinator.canFlip {
                Button { flipping = true } label: { Label("Flip", systemImage: "arrow.triangle.2.circlepath") }
                    .buttonStyle(ScanChipStyle())
            }
            Button {
                showCloud = false
                coordinator.beginNewScanPass()
            } label: {
                Label("Next pass", systemImage: "arrow.forward")
            }
            .buttonStyle(ScanChipStyle())
        }
    }
}

/// The live LiDAR surface drawn as its measured points over the camera.
/// The shared renderer only draws the live surface as a mesh.
struct ScanLivePoints: UIViewRepresentable {
    let session: ARSession

    func makeCoordinator() -> ScanPointDelegate { ScanPointDelegate() }

    func makeUIView(context: Context) -> ARSCNView {
        let view = ARSCNView(frame: .zero)
        view.delegate = context.coordinator
        view.session = session
        view.automaticallyUpdatesLighting = false
        view.preferredFramesPerSecond = 30
        view.isUserInteractionEnabled = false
        return view
    }

    func updateUIView(_ view: ARSCNView, context: Context) {}
}

/// SceneKit calls this on its own thread. It only touches the node it is given.
final class ScanPointDelegate: NSObject, ARSCNViewDelegate {
    func renderer(_ renderer: SCNSceneRenderer, didAdd node: SCNNode, for anchor: ARAnchor) {
        draw(anchor, on: node)
    }

    func renderer(_ renderer: SCNSceneRenderer, didUpdate node: SCNNode, for anchor: ARAnchor) {
        draw(anchor, on: node)
    }

    private func draw(_ anchor: ARAnchor, on node: SCNNode) {
        guard let mesh = anchor as? ARMeshAnchor else { return }
        let data = mesh.geometry.vertices
        guard data.count > 0 else {
            node.geometry = nil
            return
        }
        let vertices = SCNGeometrySource(buffer: data.buffer, vertexFormat: data.format, semantic: .vertex,
                                         vertexCount: data.count, dataOffset: data.offset, dataStride: data.stride)
        let dots = SCNGeometryElement(indices: Array(UInt32(0)..<UInt32(data.count)), primitiveType: .point)
        dots.pointSize = 0.004
        dots.minimumPointScreenSpaceRadius = 1.5
        dots.maximumPointScreenSpaceRadius = 5
        let geometry = SCNGeometry(sources: [vertices], elements: [dots])
        let material = SCNMaterial()
        material.lightingModel = .constant
        material.diffuse.contents = UIColor(red: 0.36, green: 1, blue: 0.9, alpha: 1)
        geometry.materials = [material]
        node.geometry = geometry
    }
}

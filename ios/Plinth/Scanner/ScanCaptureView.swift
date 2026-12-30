import SwiftUI

/// The live camera with everything that helps to get a complete scan.
struct ScanCaptureView: View {
    @ObservedObject var coordinator: ScanCoordinator
    let close: () -> Void
    let reset: () -> Void
    @State private var flipping = false

    /// Object Capture brings its own camera view and its own steps.
    private var guided: Bool { coordinator.guidedPreview != nil }
    private var telemetry: SensorTelemetry { coordinator.telemetry }
    private var percent: Int { Int(coordinator.coveragePct) }

    var body: some View {
        ZStack {
            viewport.ignoresSafeArea()
            VStack(spacing: 8) {
                top
                Spacer(minLength: 0)
                aids
                sensors
                coach
                controls
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .frame(maxWidth: 640)
        }
        .alert("Flip the part", isPresented: $flipping) {
            Button("It is flipped") { coordinator.beginNewScanPass(afterFlip: true) }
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
            PointCloudRenderer(surface: coordinator.surface, display: coordinator.display, session: coordinator.arSession)
        }
    }

    // MARK: Progress

    private var top: some View {
        VStack(spacing: 8) {
            ScanHeader(title: "\(coordinator.mode.scanShort) · \(coordinator.flipped ? "Flipped, pass 2" : "Pass 1")", close: close) {
                ScanIconButton(icon: "arrow.counterclockwise", label: "Start over", action: reset)
            }
            VStack(spacing: 8) {
                HStack(alignment: .firstTextBaseline) {
                    Text("\(percent)%")
                        .font(.system(size: 30, weight: .bold).monospacedDigit())
                        .foregroundColor(ScanTheme.text)
                    Text("complete").font(.caption).foregroundColor(ScanTheme.muted)
                    Spacer()
                    Text(counter)
                        .font(.caption.monospacedDigit())
                        .foregroundColor(ScanTheme.muted)
                        .lineLimit(1)
                        .minimumScaleFactor(0.7)
                }
                ScanProgressBar(value: coordinator.coveragePct, color: percent >= 90 ? ScanTheme.emerald : ScanTheme.accent)
                if guided {
                    Text("Size is measured when the model is built.")
                        .font(.caption2)
                        .foregroundColor(ScanTheme.muted)
                } else {
                    ScanDimensions(size: coordinator.dimensionsMm, mode: coordinator.mode)
                }
            }
            .padding(12)
            .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(ScanTheme.line))
            if !guided { styles }
        }
    }

    private var counter: String {
        let shots = ScanTheme.count(telemetry.acceptedKeyframes)
        return guided ? "\(shots) photos" : "\(shots) keyframes · \(ScanTheme.count(telemetry.pointCount)) pts"
    }

    private var styles: some View {
        HStack(spacing: 2) {
            style("RGB Points", .rgb)
            style("Confidence", .confidence)
            style("Mesh", .wireframe)
        }
        .padding(3)
        .background(.ultraThinMaterial, in: Capsule())
        .overlay(Capsule().strokeBorder(ScanTheme.line))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("What you scanned so far")
    }

    private func style(_ name: String, _ value: ScanDisplay) -> some View {
        let selected = coordinator.display == value
        return Button { coordinator.display = value } label: {
            Text(name)
                .font(.caption.weight(.semibold))
                .foregroundColor(selected ? .white : ScanTheme.muted)
                .padding(.horizontal, 12)
                .frame(minHeight: 30)
                .background(selected ? ScanTheme.accent : Color.clear, in: Capsule())
        }
        .buttonStyle(ScanPressStyle())
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    // MARK: Aids

    private var aids: some View {
        HStack(alignment: .bottom) {
            // A macro scan is one view, so there is nothing to go round. Guided capture only
            // reports camera positions on newer systems, so its radar waits for the first one.
            if coordinator.mode != .macro && (!guided || coordinator.coverage.guidance != nil) {
                ScanCoverageRadar(coverage: coordinator.coverage)
            }
            Spacer(minLength: 0)
            if coordinator.macroSession != nil {
                VStack(spacing: 4) {
                    ScanCaption("Scanned so far")
                    PointCloudRenderer(surface: coordinator.surface, display: coordinator.display)
                        .frame(width: 136, height: 136)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
                .padding(8)
                .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(ScanTheme.line))
            }
        }
    }

    private var sensors: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                depthPill
                motionPill
                lightPill
                heatPill
                trackingPill
                ScanPill(icon: "arrow.triangle.2.circlepath", text: coordinator.flipped ? "Pass 2" : "Pass 1",
                         color: coordinator.flipped ? ScanTheme.emerald : ScanTheme.muted)
            }
        }
    }

    private var started: Bool { telemetry.timeUs > 0 || telemetry.acceptedKeyframes > 0 }

    private func warns(_ names: String...) -> Bool {
        names.contains { coordinator.coach.warnings.contains($0) }
    }

    private var depthPill: ScanPill {
        let distance = telemetry.depthMedianMm.map { " \(Int($0)) mm" } ?? ""
        if guided {
            return ScanPill(icon: "cube.transparent", text: "Object Capture",
                            color: coordinator.guidedState == "capturing" ? ScanTheme.emerald : ScanTheme.muted)
        }
        if coordinator.mode == .macro && coordinator.macroSession != nil {
            return ScanPill(icon: "faceid", text: "TrueDepth" + distance, color: started ? ScanTheme.emerald : ScanTheme.muted)
        }
        #if targetEnvironment(simulator)
        return ScanPill(icon: "dot.radiowaves.left.and.right", text: "Demo depth", color: ScanTheme.emerald)
        #else
        return ScanPill(icon: "dot.radiowaves.left.and.right", text: telemetry.lidarActive ? "LiDAR" + distance : "No depth",
                        color: telemetry.lidarActive ? ScanTheme.emerald : ScanTheme.amber)
        #endif
    }

    private var motionPill: ScanPill {
        if !started { return ScanPill(icon: "gyroscope", text: "Motion —") }
        let steady = guided ? !warns("movingTooFast") : telemetry.stable
        return ScanPill(icon: "gyroscope", text: steady ? "Steady" : "Slow down", color: steady ? ScanTheme.emerald : ScanTheme.amber)
    }

    private var lightPill: ScanPill {
        if telemetry.glare { return ScanPill(icon: "sun.max", text: "Glare", color: ScanTheme.amber) }
        // ARKit reports about 1000 in a well lit room.
        if warns("environmentLowLight", "environmentTooDark") || (telemetry.lightIntensity ?? 1000) < 300 {
            return ScanPill(icon: "lightbulb", text: "Low light", color: ScanTheme.amber)
        }
        return ScanPill(icon: "sun.max", text: "Light OK", color: started ? ScanTheme.emerald : ScanTheme.muted)
    }

    private var heatPill: ScanPill {
        let icon = "thermometer.medium"
        switch telemetry.thermalState {
        case .nominal: return ScanPill(icon: icon, text: "Cool", color: ScanTheme.emerald)
        case .fair: return ScanPill(icon: icon, text: "Warm")
        case .serious: return ScanPill(icon: icon, text: "Hot", color: ScanTheme.amber)
        case .critical: return ScanPill(icon: icon, text: "Overheating", color: ScanTheme.accent)
        @unknown default: return ScanPill(icon: icon, text: "Heat unknown")
        }
    }

    private var trackingPill: ScanPill {
        if !started { return ScanPill(icon: "scope", text: "Starting") }
        switch telemetry.tracking {
        case .normal: return ScanPill(icon: "scope", text: "Tracking", color: ScanTheme.emerald)
        case .limited: return ScanPill(icon: "scope", text: "Limited", color: ScanTheme.amber)
        case .lost: return ScanPill(icon: "scope", text: "Lost", color: ScanTheme.accent)
        case .unposed: return ScanPill(icon: "scope", text: "Single view")
        }
    }

    // MARK: Coach

    private var tip: String {
        if guided {
            if coordinator.guidedState == "ready" { return "Point at the part, then tap Detect part." }
            if coordinator.guidedState == "detecting" { return "Fit the box around the part, then start the capture." }
        }
        return coordinator.coach.coachingTip
    }

    /// Object Capture reports its hints as short code names.
    private func readable(_ warning: String) -> String {
        switch warning {
        case "objectTooClose": return "Move farther away."
        case "objectTooFar": return "Move closer."
        case "movingTooFast": return "Move more slowly."
        case "environmentLowLight", "environmentTooDark": return "Add more light."
        case "outOfFieldOfView": return "Keep the part in view."
        case "objectNotFlippable": return "This part has too little detail to flip."
        case "objectNotDetected": return "No part found yet."
        case "overCapturing": return "Enough photos here. Move on."
        default: return warning
        }
    }

    private var coach: some View {
        let ai = coordinator.coach.source != "local"
        return HStack(alignment: .top, spacing: 10) {
            Label(ai ? "AI" : "Local", systemImage: ai ? "sparkles" : "scope")
                .font(.caption2.weight(.bold))
                .padding(.horizontal, 8)
                .frame(minHeight: 22)
                .background((ai ? ScanTheme.accent : ScanTheme.line), in: Capsule())
                .foregroundColor(.white)
            VStack(alignment: .leading, spacing: 3) {
                Text(tip).font(.footnote.weight(.medium)).foregroundColor(ScanTheme.text)
                if let warning = coordinator.coach.warnings.first {
                    Text(readable(warning)).font(.caption).foregroundColor(ScanTheme.amber)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .padding(12)
        .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(ScanTheme.line))
    }

    // MARK: Controls

    @ViewBuilder private var controls: some View {
        if guided {
            switch coordinator.guidedState {
            case "ready":
                Button("Detect part") { coordinator.startDetecting() }.buttonStyle(ScanButtonStyle())
            case "detecting":
                Button("Start capture") { coordinator.startCapturing() }.buttonStyle(ScanButtonStyle())
            case "capturing", "finishing", "completed":
                HStack(spacing: 8) {
                    Button("Next pass") { coordinator.beginNewScanPass() }
                        .buttonStyle(ScanButtonStyle(primary: false))
                        .disabled(!coordinator.passComplete)
                    Button { flipping = true } label: { Label("Flip Object", systemImage: "arrow.triangle.2.circlepath") }
                        .buttonStyle(ScanButtonStyle(primary: false))
                        .disabled(!coordinator.passComplete || !coordinator.canFlip)
                }
                finish(ready: true)
            default:
                Button("Starting the camera…") {}.buttonStyle(ScanButtonStyle()).disabled(true)
            }
        } else {
            finish(ready: telemetry.acceptedKeyframes > 0 || !coordinator.surface.triangles.isEmpty)
        }
    }

    private func finish(ready: Bool) -> some View {
        Button("Finish Scan") { coordinator.finish() }
            .buttonStyle(ScanButtonStyle())
            .disabled(!ready)
    }
}

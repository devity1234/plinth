import SwiftUI

/// Look over the finished scan, lock its true size, choose what to build, and send it on.
struct ScanInspectView: View {
    @ObservedObject var coordinator: ScanCoordinator
    @Binding var sheet: ScanSheet?
    let close: () -> Void
    let reset: () -> Void
    /// True also sends the scan once it is saved.
    let save: (Bool) -> Void

    @AppStorage("scanUnitInches") private var inches = false
    @State private var colorPoints = false
    @State private var calibrating = false
    @State private var known = ""
    @State private var clearance = 1.0
    @State private var tolerance = 0.2

    /// The 3D view takes every tap as a pin. Outside calibration that must not move the pins,
    /// because moving one drops the locked scale.
    private var pins: Binding<[ScanPoint]> {
        Binding(get: { coordinator.pins }, set: { if calibrating { coordinator.pins = $0 } })
    }

    /// A textured model stays textured, also while pins are placed. A LiDAR scan without one
    /// can switch to its colour points, but pins need the mesh.
    private var display: ScanDisplay {
        if coordinator.previewUsdzURL != nil { return .rgb }
        return colorPoints && !calibrating ? .rgb : .shaded
    }

    private var hasColorChoice: Bool {
        coordinator.previewUsdzURL == nil && !coordinator.surface.points.isEmpty && !coordinator.surface.triangles.isEmpty
    }

    var body: some View {
        GeometryReader { space in
            VStack(spacing: 10) {
                ScanHeader(title: "Inspect", close: close) {
                    ScanIconButton(icon: "arrow.counterclockwise", label: "Discard and scan again", action: reset)
                }
                viewer.frame(height: max(180, space.size.height * 0.48))
                ScrollView {
                    VStack(spacing: 10) {
                        dimensions
                        caliper
                        goal
                        TextField("Name (optional)", text: $coordinator.title).scanField()
                    }
                }
                .scrollDismissesKeyboard(.interactively)
                actions
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .frame(maxWidth: 640)
        .onAppear {
            guard let fit = coordinator.fit else { return }
            clearance = fit.clearanceMm
            tolerance = fit.toleranceMm
        }
    }

    private var viewer: some View {
        let shape = RoundedRectangle(cornerRadius: 20, style: .continuous)
        return InspectSceneView(surface: coordinator.surface, pins: pins,
                                scale: coordinator.calibration?.scaleFactor ?? 1,
                                display: display, usdzURL: coordinator.previewUsdzURL)
            .background(Color.black)
            .clipShape(shape)
            .overlay(shape.strokeBorder(calibrating ? ScanTheme.accent : ScanTheme.line, lineWidth: calibrating ? 2 : 1))
            .overlay(alignment: .top) {
                if calibrating {
                    Text(coordinator.pins.count < 2 ? "Tap point \(coordinator.pins.count + 1) of 2" : "Enter the caliper reading")
                        .font(.caption.weight(.semibold))
                        .foregroundColor(ScanTheme.text)
                        .padding(.horizontal, 12)
                        .frame(minHeight: 30)
                        .background(.ultraThinMaterial, in: Capsule())
                        .padding(10)
                        .allowsHitTesting(false)
                }
            }
            .overlay(alignment: .bottomTrailing) {
                if hasColorChoice && !calibrating {
                    Button(colorPoints ? "Mesh" : "Color") { colorPoints.toggle() }
                        .buttonStyle(ScanChipStyle())
                        .padding(10)
                }
            }
    }

    private var dimensions: some View {
        VStack(spacing: 10) {
            ScanDimensions(size: coordinator.dimensionsMm, mode: coordinator.mode, inches: inches)
            Picker("Units", selection: $inches) {
                Text("mm").tag(false)
                Text("in").tag(true)
            }
            .pickerStyle(.segmented)
        }
        .scanCard(14)
    }

    // MARK: Caliper

    private var caliper: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                ScanCaption("Calibrate (1:1)")
                Spacer()
                if let calibration = coordinator.calibration {
                    Label("Locked ×\(String(format: "%.4f", calibration.scaleFactor))", systemImage: "checkmark.seal.fill")
                        .font(.caption.weight(.semibold).monospacedDigit())
                        .foregroundColor(ScanTheme.emerald)
                } else {
                    Text("Sensor scale").font(.caption).foregroundColor(ScanTheme.muted)
                }
            }
            ForEach(coordinator.calibrationWarnings, id: \.self) { warning in
                Label(warning, systemImage: "exclamationmark.triangle.fill")
                    .font(.caption)
                    .foregroundColor(ScanTheme.amber)
            }
            if calibrating {
                pinning
            } else if coordinator.surface.triangles.isEmpty {
                Text("This scan has no surface to place pins on.").font(.caption).foregroundColor(ScanTheme.muted)
            } else {
                Button {
                    coordinator.pins = []
                    known = ""
                    calibrating = true
                } label: {
                    Label(coordinator.calibration == nil ? "Measure with calipers" : "Calibrate again", systemImage: "ruler")
                }
                .buttonStyle(ScanButtonStyle(primary: false))
                if coordinator.calibration != nil {
                    Button("Remove lock") { coordinator.pins = [] }.font(.footnote)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .scanCard(14)
    }

    @ViewBuilder private var pinning: some View {
        if let measured = coordinator.measuredMm {
            HStack(alignment: .firstTextBaseline) {
                Text("Between pins").font(.footnote).foregroundColor(ScanTheme.muted)
                Spacer()
                Text(String(format: "%.2f mm", measured))
                    .font(.title3.weight(.semibold).monospacedDigit())
                    .foregroundColor(ScanTheme.text)
            }
            HStack(spacing: 8) {
                TextField("Caliper reading in mm", text: $known).keyboardType(.decimalPad).scanField()
                Button("Lock") { lock() }
                    .buttonStyle(ScanButtonStyle())
                    .frame(width: 96)
                    .disabled(known.isEmpty)
            }
        } else {
            Text("Tap two points on the model that you can also measure on the real part.")
                .font(.footnote)
                .foregroundColor(ScanTheme.text)
        }
        HStack {
            Button("Clear pins") { coordinator.pins = [] }.disabled(coordinator.pins.isEmpty)
            Spacer()
            Button("Cancel") {
                coordinator.pins = []
                calibrating = false
            }
        }
        .font(.footnote)
    }

    private func lock() {
        coordinator.problem = nil
        coordinator.calibrate(knownMm: Double(known.replacingOccurrences(of: ",", with: ".")) ?? 0)
        if coordinator.problem == nil { calibrating = false }
    }

    // MARK: Goal

    private var goal: some View {
        VStack(alignment: .leading, spacing: 10) {
            ScanCaption("Build goal")
            HStack(spacing: 8) {
                ForEach(BuildGoal.allCases) { goalTile($0) }
            }
            Text(coordinator.goal.scanDetail).font(.caption).foregroundColor(ScanTheme.muted)
            if coordinator.goal == .buildAround {
                TextField("What should Plinth make?", text: $coordinator.prompt, axis: .vertical)
                    .lineLimit(1...4)
                    .padding(.vertical, 8)
                    .scanField()
                slider("Clearance per side", $clearance, 0...5, 0.1)
                slider("Tolerance", $tolerance, 0.05...1, 0.05)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .scanCard(14)
    }

    private func goalTile(_ value: BuildGoal) -> some View {
        let selected = coordinator.goal == value
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        return Button { coordinator.goal = value } label: {
            VStack(spacing: 6) {
                Image(systemName: value.scanIcon)
                    .font(.title3)
                    .foregroundColor(selected ? ScanTheme.accent : ScanTheme.muted)
                    .frame(height: 24)
                Text(value.scanTitle)
                    .font(.caption.weight(.semibold))
                    .foregroundColor(ScanTheme.text)
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
            }
            .frame(maxWidth: .infinity, minHeight: 64)
            .background(selected ? ScanTheme.accent.opacity(0.14) : ScanTheme.canvas, in: shape)
            .overlay(shape.strokeBorder(selected ? ScanTheme.accent : ScanTheme.line))
            .contentShape(shape)
        }
        .buttonStyle(ScanPressStyle())
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func slider(_ name: String, _ value: Binding<Double>, _ range: ClosedRange<Double>, _ step: Double) -> some View {
        VStack(spacing: 2) {
            HStack {
                Text(name).foregroundColor(ScanTheme.muted)
                Spacer()
                Text(String(format: "%.2f mm", value.wrappedValue)).monospacedDigit().foregroundColor(ScanTheme.text)
            }
            .font(.footnote)
            Slider(value: value, in: range, step: step).accessibilityLabel(name)
        }
    }

    // MARK: Actions

    private var actions: some View {
        VStack(spacing: 8) {
            if let host = coordinator.targetURL?.host {
                Button { send(true) } label: { Label("Send to Plinth", systemImage: "paperplane.fill") }
                    .buttonStyle(ScanButtonStyle())
                HStack {
                    Button("Save on phone only") { send(false) }
                    Spacer()
                    Button(host) { sheet = .destination }.lineLimit(1).truncationMode(.middle)
                }
                .font(.footnote)
            } else {
                Button("Save on phone") { send(false) }.buttonStyle(ScanButtonStyle())
                Button("Choose where to send") { sheet = .destination }.font(.footnote)
            }
        }
    }

    private func send(_ upload: Bool) {
        if coordinator.goal == .buildAround {
            guard let bounds = coordinator.bounds else { return }
            coordinator.fit = ScanFit(regions: [bounds], clearanceMm: clearance, toleranceMm: tolerance)
        } else {
            // The instructions field is hidden for a clone, so nothing unseen is sent with it.
            coordinator.prompt = ""
        }
        save(upload)
    }
}

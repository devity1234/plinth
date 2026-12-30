import SwiftUI

/// Look over the finished scan, lock its true size, and send it on.
struct ScanInspectView: View {
    @ObservedObject var coordinator: ScanCoordinator
    @Binding var sheet: ScanSheet?
    let close: () -> Void
    let reset: () -> Void
    /// True also sends the scan once it is saved.
    let save: (Bool) -> Void

    @AppStorage("scanUnitInches") private var inches = false
    @State private var display = ScanDisplay.shaded
    @State private var calibrating = false
    @State private var known = ""
    @State private var clearance = 1.0
    @State private var tolerance = 0.2

    /// The 3D view takes every tap as a pin. Outside calibration that must not move the pins,
    /// because moving one drops the locked scale.
    private var pins: Binding<[ScanPoint]> {
        Binding(get: { coordinator.pins }, set: { if calibrating { coordinator.pins = $0 } })
    }

    var body: some View {
        GeometryReader { space in
            VStack(spacing: 10) {
                ScanHeader(title: "Inspect", close: close) {
                    ScanIconButton(icon: "arrow.counterclockwise", label: "Discard and scan again", action: reset)
                }
                viewer.frame(height: max(180, space.size.height * 0.4))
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
        InspectSceneView(surface: coordinator.surface, pins: pins, scale: coordinator.calibration?.scaleFactor ?? 1,
                         display: calibrating ? .shaded : display)
            .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous)
                .strokeBorder(calibrating ? ScanTheme.accent : ScanTheme.line, lineWidth: calibrating ? 2 : 1))
            .overlay(alignment: .topTrailing) {
                if !calibrating {
                    Menu {
                        Picker("Surface", selection: $display) {
                            Text("Shaded").tag(ScanDisplay.shaded)
                            Text("Wireframe").tag(ScanDisplay.wireframe)
                            Text("RGB Points").tag(ScanDisplay.rgb)
                            Text("Confidence").tag(ScanDisplay.confidence)
                        }
                    } label: {
                        ScanPill(icon: "cube.transparent", text: "View")
                    }
                    .padding(10)
                }
            }
    }

    private var dimensions: some View {
        HStack(spacing: 8) {
            ScanDimensions(size: coordinator.dimensionsMm, mode: coordinator.mode, inches: inches)
            Button { inches.toggle() } label: {
                Text(inches ? "in" : "mm")
                    .font(.subheadline.weight(.bold))
                    .foregroundColor(ScanTheme.text)
                    .frame(width: 44, height: 44)
                    .background(ScanTheme.canvas, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(ScanTheme.line))
            }
            .buttonStyle(ScanPressStyle())
            .accessibilityLabel("Units: \(inches ? "inches" : "millimetres")")
        }
        .scanCard(12)
    }

    // MARK: Caliper

    private var caliper: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                ScanCaption("Caliper scale")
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
                    Label(coordinator.calibration == nil ? "Calibrate (1:1)" : "Calibrate again", systemImage: "ruler")
                }
                .buttonStyle(ScanButtonStyle(primary: false))
                if coordinator.calibration != nil {
                    Button("Remove lock") { coordinator.pins = [] }.font(.footnote)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .scanCard()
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
            Text("Tap two points on the model that you can also measure on the real part. \(coordinator.pins.count) of 2 placed.")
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
            HStack(spacing: 12) {
                Image(systemName: coordinator.goal.scanIcon).font(.title3).foregroundColor(ScanTheme.accent)
                VStack(alignment: .leading, spacing: 2) {
                    Text(coordinator.goal.scanTitle).font(.subheadline.weight(.semibold)).foregroundColor(ScanTheme.text)
                    Text(coordinator.goal.scanDetail).font(.caption).foregroundColor(ScanTheme.muted)
                }
            }
            if !coordinator.prompt.isEmpty {
                Text("“\(coordinator.prompt)”").font(.footnote).foregroundColor(ScanTheme.text)
            }
            // The scan was recorded for this goal, so it cannot change now.
            Text("Chosen before the scan.").font(.caption2).foregroundColor(ScanTheme.muted)
            if coordinator.goal == .buildAround {
                slider("Clearance per side", $clearance, 0...5, 0.1)
                slider("Tolerance", $tolerance, 0.05...1, 0.05)
                Text("The new part fits around the whole scan.").font(.caption).foregroundColor(ScanTheme.muted)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .scanCard()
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
                    Button("Save on this phone only") { send(false) }
                    Spacer()
                    Button(host) { sheet = .destination }.lineLimit(1).truncationMode(.middle)
                }
                .font(.footnote)
            } else {
                Button("Save scan") { send(false) }.buttonStyle(ScanButtonStyle())
                Button("Choose where to send") { sheet = .destination }.font(.footnote)
            }
        }
    }

    private func send(_ upload: Bool) {
        if coordinator.goal == .buildAround {
            guard let bounds = coordinator.bounds else { return }
            coordinator.fit = ScanFit(regions: [bounds], clearanceMm: clearance, toleranceMm: tolerance)
        }
        save(upload)
    }
}

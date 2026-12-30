import SwiftUI

/// Everything after Inspect: building, saving, sending, and Plinth's own work on the scan.
struct ScanFinishView: View {
    @ObservedObject var coordinator: ScanCoordinator
    @Binding var sheet: ScanSheet?
    let close: () -> Void
    let reset: () -> Void
    @Environment(\.openURL) private var openURL

    private var phase: ScanCoordinator.Phase { coordinator.phase }
    private var busy: Bool { [.reconstructing, .saving, .uploading, .processing].contains(phase) }
    private var event: String { coordinator.serverProgress?.event ?? "" }
    private var failed: Bool { phase == .done && (event == "failed" || event == "cancelled") }
    private var designId: String? { coordinator.currentScan?.uploadedDesignId ?? coordinator.serverProgress?.designId }

    var body: some View {
        VStack(spacing: 0) {
            ScanHeader(title: "3D Scanner", close: close) {
                if busy && phase != .saving {
                    Button(phase == .processing ? "Done" : "Cancel", action: reset)
                        .font(.subheadline.weight(.medium))
                } else {
                    Color.clear.frame(width: 44, height: 44)
                }
            }
            GeometryReader { space in
                ScrollView {
                    content
                        .frame(maxWidth: .infinity, minHeight: space.size.height)
                }
            }
            actions
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 8)
        .frame(maxWidth: 560)
        .frame(maxWidth: .infinity)
        .background(backdrop.ignoresSafeArea())
    }

    private var backdrop: some View {
        ZStack {
            LinearGradient(colors: [Color(scanHex: 0x1C0A10), ScanTheme.canvas], startPoint: .top, endPoint: .bottom)
            RadialGradient(colors: [ScanTheme.accent.opacity(0.22), .clear], center: .top, startRadius: 0, endRadius: 440)
        }
    }

    private var content: some View {
        VStack(spacing: 18) {
            ScanEmblem(color: phase == .done && !failed ? ScanTheme.emerald : ScanTheme.accent, spinning: busy)
                .frame(width: 132, height: 132)
            VStack(spacing: 6) {
                Text(headline)
                    .font(.title2.weight(.bold))
                    .foregroundColor(ScanTheme.text)
                if let text = detail {
                    Text(text).font(.subheadline).foregroundColor(ScanTheme.muted)
                }
            }
            .multilineTextAlignment(.center)
            if phase != .saved {
                VStack(spacing: 8) {
                    if let value = percent {
                        Text("\(Int(value))%")
                            .font(.system(size: 40, weight: .bold).monospacedDigit())
                            .foregroundColor(ScanTheme.text)
                    }
                    ScanProgressBar(value: percent, color: phase == .done && !failed ? ScanTheme.emerald : ScanTheme.accent)
                }
            }
            if busy {
                Text("Keep Plinth open until this finishes. The phone may get warm.")
                    .font(.footnote)
                    .foregroundColor(ScanTheme.muted)
                    .multilineTextAlignment(.center)
            }
            if let problem = coordinator.problem {
                Label(problem, systemImage: "exclamationmark.triangle.fill")
                    .font(.footnote)
                    .foregroundColor(ScanTheme.amber)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .scanCard(14, edge: ScanTheme.amber.opacity(0.5))
            }
            steps
        }
        .padding(.vertical, 16)
    }

    private var headline: String {
        switch phase {
        case .reconstructing: return "Finishing the model"
        case .saving: return "Saving your scan"
        case .saved: return coordinator.problem == nil ? "Saved on this phone" : "Not sent yet"
        case .uploading: return "Sending to Plinth"
        case .processing: return serverStep
        case .done:
            if failed { return event == "cancelled" ? "Cancelled" : "Plinth could not finish" }
            return event == "review" ? "Ready for your review" : "Your model is ready"
        case .setup, .capturing, .inspecting: return ""
        }
    }

    private var serverStep: String {
        switch coordinator.serverProgress?.phase {
        case "validation": return "Checking the scan"
        case "reconstruction": return "Building the reference"
        case "cleanup": return "Cleaning up the mesh"
        case "features": return "Measuring features"
        case "audit": return "Running 1:1 Audit"
        default: return "Plinth is building"
        }
    }

    private var detail: String? {
        if phase == .processing || phase == .done {
            let text = coordinator.serverProgress?.detail ?? ""
            return text.isEmpty ? coordinator.currentScan?.title : text
        }
        return coordinator.currentScan?.title
    }

    /// Nil when there is nothing to measure.
    private var percent: Double? {
        switch phase {
        case .reconstructing: return coordinator.reconstructionPct > 0 ? coordinator.reconstructionPct : nil
        case .uploading: return coordinator.uploadPct
        case .processing: return coordinator.serverProgress?.percent ?? 0
        case .done: return failed ? (coordinator.serverProgress?.percent ?? 0) : 100
        default: return nil
        }
    }

    private var step: Int {
        switch phase {
        case .reconstructing: return 0
        case .saving: return 1
        case .saved, .uploading: return 2
        case .processing: return 3
        case .done: return failed ? 3 : 4
        case .setup, .capturing, .inspecting: return 0
        }
    }

    private var steps: some View {
        let names = ["Build the model", "Save on this phone", "Send to Plinth", "Build and audit"]
        return VStack(alignment: .leading, spacing: 12) {
            ForEach(names.indices, id: \.self) { i in
                HStack(spacing: 12) {
                    Image(systemName: i < step ? "checkmark.circle.fill" : i == step ? "circle.inset.filled" : "circle")
                        .foregroundColor(i < step ? ScanTheme.emerald : i == step ? ScanTheme.accent : ScanTheme.line)
                    Text(names[i])
                        .foregroundColor(i <= step ? ScanTheme.text : ScanTheme.muted)
                    Spacer()
                }
                .font(.subheadline)
                .accessibilityElement(children: .combine)
                .accessibilityValue(i < step ? "Done" : i == step ? "Current" : "Waiting")
            }
        }
        .scanCard()
    }

    private var actions: some View {
        VStack(spacing: 8) {
            if (phase == .processing || phase == .done) && !failed, let id = designId {
                Button("Open in Plinth") { open(id) }.buttonStyle(ScanButtonStyle())
            }
            if phase == .saved {
                if coordinator.targetURL == nil {
                    Button("Choose where to send") { sheet = .destination }.buttonStyle(ScanButtonStyle())
                } else {
                    Button(coordinator.problem == nil ? "Send to Plinth" : "Try again") { coordinator.upload() }
                        .buttonStyle(ScanButtonStyle())
                    Button("Change where to send") { sheet = .destination }.font(.footnote)
                }
            }
            if phase == .saved || phase == .done {
                HStack(spacing: 8) {
                    if let item = coordinator.currentScan {
                        ShareLink(item: item.bundleURL) { Label("Share ZIP", systemImage: "square.and.arrow.up") }
                            .buttonStyle(ScanButtonStyle(primary: false))
                    }
                    Button("New scan") { coordinator.reset() }.buttonStyle(ScanButtonStyle(primary: false))
                }
            }
        }
    }

    /// Plinth's page takes the design when it can. A scan sent through a web link is opened in the browser.
    private func open(_ id: String) {
        coordinator.landedDesignId = id
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 400_000_000)
            guard coordinator.landedDesignId == id else { return }
            coordinator.landedDesignId = nil
            if let url = coordinator.targetURL { openURL(url) }
        }
    }
}

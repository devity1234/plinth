import ModelIO
import SwiftUI

enum ScanSheet: Identifiable {
    case modes, tips, destination
    case saved(SavedScan)

    var id: String {
        switch self {
        case .modes: return "modes"
        case .tips: return "tips"
        case .destination: return "destination"
        case .saved(let item): return item.id
        }
    }
}

/// The frame every scanner sheet sits in.
struct ScanSheetPage<Content: View>: View {
    let title: String
    @ViewBuilder let content: () -> Content
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            content()
                .navigationTitle(title)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
        }
        .tint(ScanTheme.accent)
        .preferredColorScheme(.dark)
    }
}

private struct ScanScroll<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12, content: content)
                .padding(18)
                .frame(maxWidth: 640)
                .frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(ScanTheme.canvas.ignoresSafeArea())
    }
}

/// What to scan and what to build from it. Both are fixed once the camera starts.
struct ScanModeSheet: View {
    @ObservedObject var coordinator: ScanCoordinator
    let start: () -> Void

    private var has: ScanCapabilities { coordinator.capabilities }
    private var canGuide: Bool { has.guidedObject && has.reconstruction }

    private func supports(_ mode: ScanMode) -> Bool {
        #if targetEnvironment(simulator)
        return true
        #else
        switch mode {
        case .object: return canGuide || has.lidar || has.meshReconstruction
        case .area: return has.lidar || has.meshReconstruction
        case .macro: return has.trueDepth
        }
        #endif
    }

    /// The same test the coordinator makes, so the button never leads to an error.
    private var ready: Bool {
        guard supports(coordinator.mode) else { return false }
        #if targetEnvironment(simulator)
        return true
        #else
        if coordinator.mode != .object { return true }
        return (coordinator.preferGuided && canGuide) || has.lidar || has.meshReconstruction
        #endif
    }

    var body: some View {
        ScanSheetPage(title: "What are you scanning?") {
            ScanScroll {
                ForEach(ScanMode.allCases) { mode in
                    choice(title: mode.title, detail: supports(mode) ? mode.scanDetail : "Not available on this device.",
                           icon: mode.scanIcon, selected: coordinator.mode == mode) { coordinator.mode = mode }
                        .disabled(!supports(mode))
                        .opacity(supports(mode) ? 1 : 0.45)
                }
                if coordinator.mode == .object && canGuide {
                    Toggle("Guided capture", isOn: $coordinator.preferGuided)
                        .foregroundColor(ScanTheme.text)
                        .scanCard(14)
                }
                NavigationLink {
                    ScanTipsView()
                } label: {
                    Label("Tips for a good 1:1 scan", systemImage: "lightbulb")
                        .font(.subheadline.weight(.medium))
                        .padding(.vertical, 6)
                }
                goals
                options
            }
            .safeAreaInset(edge: .bottom) {
                Button("Start scan", action: start)
                    .buttonStyle(ScanButtonStyle())
                    .disabled(!ready)
                    .padding(.horizontal, 18)
                    .padding(.vertical, 10)
                    .background(.ultraThinMaterial)
            }
        }
        .onAppear {
            if !supports(coordinator.mode), let first = ScanMode.allCases.first(where: supports) { coordinator.mode = first }
        }
    }

    @ViewBuilder private var goals: some View {
        ScanCaption("Build goal").padding(.top, 8)
        ForEach(BuildGoal.allCases) { goal in
            choice(title: goal.scanTitle, detail: goal.scanDetail, icon: goal.scanIcon,
                   selected: coordinator.goal == goal) { coordinator.goal = goal }
        }
        TextField(coordinator.goal == .buildAround ? "What should Plinth make? e.g. Air intake duct flange" : "Instructions for Plinth (optional)",
                  text: $coordinator.prompt, axis: .vertical)
            .lineLimit(1...4)
            .padding(.vertical, 8)
            .scanField()
    }

    @ViewBuilder private var options: some View {
        TextField("Name (optional)", text: $coordinator.title).scanField()
        VStack(alignment: .leading, spacing: 8) {
            Toggle("Live AI coach", isOn: $coordinator.allowCoach)
                .foregroundColor(ScanTheme.text)
                .disabled(coordinator.targetURL == nil)
            Text(coordinator.targetURL == nil
                 ? "Connect a computer to get AI advice. On-phone guidance always works."
                 : "Sends a small snapshot to your computer about every 12 seconds, where your AI subscription looks at it.")
                .font(.caption)
                .foregroundColor(ScanTheme.muted)
        }
        .scanCard(14)
    }

    private func choice(title: String, detail: String, icon: String, selected: Bool, pick: @escaping () -> Void) -> some View {
        Button(action: pick) {
            HStack(spacing: 14) {
                Image(systemName: icon)
                    .font(.title3)
                    .foregroundColor(selected ? ScanTheme.accent : ScanTheme.muted)
                    .frame(width: 32)
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(.subheadline.weight(.semibold)).foregroundColor(ScanTheme.text)
                    Text(detail).font(.caption).foregroundColor(ScanTheme.muted)
                }
                .multilineTextAlignment(.leading)
                Spacer(minLength: 0)
                Image(systemName: selected ? "largecircle.fill.circle" : "circle")
                    .foregroundColor(selected ? ScanTheme.accent : ScanTheme.line)
            }
            .scanCard(14, edge: selected ? ScanTheme.accent : ScanTheme.line)
        }
        .buttonStyle(ScanPressStyle())
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

struct ScanTipsView: View {
    private let tips: [(icon: String, title: String, text: String)] = [
        ("drop", "Dull black and shiny parts", "Dust them with matte scanning spray. Depth sensors lose glossy, black and clear surfaces."),
        ("move.3d", "Orbit steadily", "Go round the part slowly, then again from higher up. Keep it in the middle of the screen."),
        ("sun.max", "Even, soft light", "Daylight by a window or two lamps work well. Avoid hard reflections and deep shadows."),
        ("square.stack.3d.up", "Stable, patterned surface", "Put the part on something that stays still. Newspaper helps the phone keep track."),
        ("arrow.triangle.2.circlepath", "Get the underside", "In guided mode, flip the part after a full pass."),
        ("ruler", "Lock the scale", "Measure one long distance with calipers, then use Calibrate after the scan."),
    ]

    var body: some View {
        ScanScroll {
            ForEach(tips, id: \.title) { tip in
                HStack(alignment: .top, spacing: 14) {
                    Image(systemName: tip.icon).font(.title3).foregroundColor(ScanTheme.accent).frame(width: 32)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(tip.title).font(.subheadline.weight(.semibold)).foregroundColor(ScanTheme.text)
                        Text(tip.text).font(.footnote).foregroundColor(ScanTheme.muted)
                    }
                    Spacer(minLength: 0)
                }
                .scanCard(14)
            }
        }
        .navigationTitle("Scanning tips")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// The paired computer, or a one-time upload link for any other network.
struct ScanDestinationView: View {
    @ObservedObject var coordinator: ScanCoordinator
    @Environment(\.dismiss) private var dismiss
    @State private var link = ""
    @State private var bearer = ""
    @State private var error: String?

    private var needsCredential: Bool { !link.isEmpty && !link.contains("#scan=") }

    var body: some View {
        ScanScroll {
            VStack(alignment: .leading, spacing: 4) {
                ScanCaption("Sending to")
                Text(coordinator.targetURL?.host ?? "Nowhere yet")
                    .font(.headline)
                    .foregroundColor(ScanTheme.text)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .scanCard()

            ScanCaption("Web upload link").padding(.top, 8)
            TextField("https://…#scan=…", text: $link)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .keyboardType(.URL)
                .scanField()
            PasteButton(payloadType: String.self) { strings in
                link = strings.first?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            }
            if needsCredential {
                SecureField("Phone credential for this host", text: $bearer)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .scanField()
            }
            if let error = error {
                Label(error, systemImage: "exclamationmark.triangle.fill")
                    .font(.footnote)
                    .foregroundColor(ScanTheme.amber)
            }
            Button("Use this link") {
                coordinator.useWebLink(link, bearer: bearer.isEmpty ? nil : bearer)
                // Shown here: an alert cannot come up over this sheet.
                if let problem = coordinator.problem {
                    error = problem
                    coordinator.problem = nil
                } else {
                    dismiss()
                }
            }
            .buttonStyle(ScanButtonStyle())
            .disabled(link.isEmpty)
            Button("Use my paired computer") {
                coordinator.usePairedComputer()
                if coordinator.targetURL == nil { error = "No computer is paired with this phone yet." } else { dismiss() }
            }
            .buttonStyle(ScanButtonStyle(primary: false))
            Text("Make a link in Plinth on your computer under Settings, 3D Scanner & Web Uploads. It works on your home network, over Tailscale and on the web, and needs https.")
                .font(.caption)
                .foregroundColor(ScanTheme.muted)
        }
        .navigationTitle("Send scans to")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// A scan that is already on the phone: look at it, send it, share it.
struct ScanSavedSheet: View {
    @ObservedObject var coordinator: ScanCoordinator
    let item: SavedScan
    let send: () -> Void
    @AppStorage("scanUnitInches") private var inches = false
    @State private var surface: ScanSurface?
    @State private var unreadable = false

    var body: some View {
        ScanSheetPage(title: item.title) {
            ScanScroll {
                preview
                    .frame(height: 280)
                    .frame(maxWidth: .infinity)
                    .background(Color.black)
                    .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
                VStack(spacing: 10) {
                    ScanDimensions(size: item.dimensionsMm, mode: item.mode, inches: inches)
                    Picker("Units", selection: $inches) {
                        Text("mm").tag(false)
                        Text("in").tag(true)
                    }
                    .pickerStyle(.segmented)
                }
                .scanCard()
                VStack(spacing: 8) {
                    fact("Coverage", "\(Int(item.coveragePct))%")
                    fact("Keyframes", ScanTheme.count(item.keyframeCount))
                    fact("Mode", item.mode.title)
                    fact("Build goal", item.goal.scanTitle)
                    fact("Captured", item.date.formatted(date: .abbreviated, time: .shortened))
                    fact("Status", item.status.capitalized)
                }
                .scanCard()
                if coordinator.targetURL == nil {
                    NavigationLink("Choose where to send") { ScanDestinationView(coordinator: coordinator) }
                        .buttonStyle(ScanButtonStyle())
                } else {
                    Button(action: send) { Label("Send to Plinth", systemImage: "paperplane.fill") }
                        .buttonStyle(ScanButtonStyle())
                }
                ShareLink(item: item.bundleURL) { Label("Share scan ZIP", systemImage: "square.and.arrow.up") }
                    .buttonStyle(ScanButtonStyle(primary: false))
            }
        }
        .task { await load() }
    }

    @ViewBuilder private var preview: some View {
        if let surface = surface {
            InspectSceneView(surface: surface, pins: .constant([]))
        } else if item.previewMeshURL == nil || unreadable {
            Text("No 3D preview for this scan.").font(.footnote).foregroundColor(ScanTheme.muted)
        } else {
            ProgressView()
        }
    }

    private func load() async {
        guard surface == nil, let url = item.previewMeshURL else { return }
        let faces = await Task.detached(priority: .userInitiated) {
            try? BinarySTLWriter.triangles(MDLAsset(url: url))
        }.value
        if let faces { surface = ScanSurface(triangles: faces) } else { unreadable = true }
    }

    private func fact(_ name: String, _ value: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(name).foregroundColor(ScanTheme.muted)
            Spacer()
            Text(value).monospacedDigit().foregroundColor(ScanTheme.text).multilineTextAlignment(.trailing)
        }
        .font(.footnote)
    }
}

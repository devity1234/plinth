import SwiftUI

/// Where a scan starts, where it goes, and what was scanned before.
struct ScanHomeView: View {
    @ObservedObject var coordinator: ScanCoordinator
    @Binding var sheet: ScanSheet?
    let close: () -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                header
                destination
                newScan
                capabilities
                tips
                history
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 10)
            .frame(maxWidth: 640)
            .frame(maxWidth: .infinity)
        }
    }

    private var header: some View {
        HStack(spacing: 12) {
            Text("Plinth Scanner")
                .font(.largeTitle.weight(.bold))
                .foregroundColor(ScanTheme.text)
                .lineLimit(1)
                .minimumScaleFactor(0.7)
            Spacer()
            ScanIconButton(icon: "xmark", label: "Close", action: close)
        }
    }

    private var destination: some View {
        Button { sheet = .destination } label: {
            HStack(spacing: 8) {
                Circle()
                    .fill(coordinator.targetURL == nil ? ScanTheme.amber : ScanTheme.emerald)
                    .frame(width: 8, height: 8)
                Text(coordinator.targetURL?.host ?? "No computer · add an upload link")
                    .lineLimit(1)
                    .truncationMode(.middle)
                Image(systemName: "chevron.right").foregroundColor(ScanTheme.muted)
            }
            .font(.footnote.weight(.medium))
            .foregroundColor(ScanTheme.text)
            .padding(.horizontal, 14)
            .frame(minHeight: 36)
            .background(ScanTheme.card, in: Capsule())
            .overlay(Capsule().strokeBorder(ScanTheme.line))
        }
        .buttonStyle(ScanPressStyle())
        .accessibilityHint("Choose where scans are sent")
    }

    private var newScan: some View {
        Button { sheet = .modes } label: {
            HStack(spacing: 16) {
                VStack(alignment: .leading, spacing: 8) {
                    Text("New scan").font(.title.weight(.bold))
                    Text("Capture a real part and get it back 1:1.")
                        .font(.subheadline)
                        .opacity(0.85)
                        .multilineTextAlignment(.leading)
                }
                Spacer(minLength: 0)
                ScanEmblem(color: .white).frame(width: 104, height: 104)
            }
            .foregroundColor(.white)
            .padding(20)
            .background(LinearGradient(colors: [ScanTheme.accent, Color(scanHex: 0x7A1420)],
                                       startPoint: .topLeading, endPoint: .bottomTrailing),
                        in: RoundedRectangle(cornerRadius: 22, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 22, style: .continuous).strokeBorder(Color.white.opacity(0.14)))
        }
        .buttonStyle(ScanPressStyle())
    }

    private var capabilities: some View {
        let has = coordinator.capabilities
        return LazyVGrid(columns: [GridItem(.adaptive(minimum: 130), spacing: 8)], alignment: .leading, spacing: 8) {
            chip("LiDAR", "dot.radiowaves.left.and.right", has.lidar)
            chip("Object Capture", "cube.transparent", has.guidedObject && has.reconstruction)
            chip("TrueDepth", "faceid", has.trueDepth)
            chip("100Hz IMU", "gyroscope", has.motion)
            chip("Barometer", "gauge", has.barometer)
            #if targetEnvironment(simulator)
            chip("Simulator demo", "desktopcomputer", true)
            #endif
        }
    }

    private func chip(_ name: String, _ icon: String, _ on: Bool) -> some View {
        HStack(spacing: 6) {
            Image(systemName: icon).foregroundColor(on ? ScanTheme.emerald : ScanTheme.muted)
            Text(name).lineLimit(1).minimumScaleFactor(0.8)
            Spacer(minLength: 0)
        }
        .font(.caption.weight(.medium))
        .foregroundColor(on ? ScanTheme.text : ScanTheme.muted)
        .padding(.horizontal, 10)
        .frame(minHeight: 32)
        .background(ScanTheme.card, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(ScanTheme.line))
        .opacity(on ? 1 : 0.55)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(name), \(on ? "available" : "not available")")
    }

    private var tips: some View {
        Button { sheet = .tips } label: {
            HStack(spacing: 12) {
                Image(systemName: "lightbulb").foregroundColor(ScanTheme.amber)
                Text("Tips for a good 1:1 scan").foregroundColor(ScanTheme.text)
                Spacer()
                Image(systemName: "chevron.right").foregroundColor(ScanTheme.muted)
            }
            .font(.subheadline.weight(.medium))
            .scanCard(14)
        }
        .buttonStyle(ScanPressStyle())
    }

    private var history: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text("Scans").font(.headline).foregroundColor(ScanTheme.text)
                Spacer()
                Text(ScanTheme.count(coordinator.savedScans.count))
                    .font(.headline.monospacedDigit())
                    .foregroundColor(ScanTheme.muted)
            }
            if coordinator.savedScans.isEmpty {
                Text("Finished scans stay on this phone and show up here.")
                    .font(.subheadline)
                    .foregroundColor(ScanTheme.muted)
                    .padding(.top, 6)
            }
            LazyVStack(spacing: 0) {
                ForEach(coordinator.savedScans) { item in
                    Divider().overlay(ScanTheme.line)
                    row(item)
                }
            }
            .padding(.top, 6)
        }
        .scanCard()
    }

    private func row(_ item: SavedScan) -> some View {
        Button { sheet = .saved(item) } label: {
            HStack(spacing: 12) {
                Image(systemName: item.mode.scanIcon)
                    .foregroundColor(ScanTheme.accent)
                    .frame(width: 38, height: 38)
                    .background(ScanTheme.canvas, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                VStack(alignment: .leading, spacing: 3) {
                    Text(item.title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundColor(ScanTheme.text)
                        .lineLimit(1)
                    Text(ScanTheme.size(item.dimensionsMm, mode: item.mode))
                        .font(.caption.monospacedDigit())
                        .foregroundColor(ScanTheme.muted)
                        .lineLimit(1)
                    Text("\(Int(item.coveragePct))% · \(item.date.formatted(date: .abbreviated, time: .shortened))")
                        .font(.caption2.monospacedDigit())
                        .foregroundColor(ScanTheme.muted)
                }
                Spacer(minLength: 0)
                Image(systemName: item.uploadedDesignId == nil ? "chevron.right" : "checkmark.circle.fill")
                    .foregroundColor(item.uploadedDesignId == nil ? ScanTheme.muted : ScanTheme.emerald)
            }
            .padding(.vertical, 10)
            .contentShape(Rectangle())
        }
        .buttonStyle(ScanPressStyle())
    }
}

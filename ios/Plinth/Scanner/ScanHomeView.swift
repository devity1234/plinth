import SwiftUI

/// Start a scan, or open one that is already on the phone.
struct ScanHomeView: View {
    @ObservedObject var coordinator: ScanCoordinator
    @Binding var sheet: ScanSheet?
    let close: () -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                header
                newScan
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
            VStack(alignment: .leading, spacing: 0) {
                Text("Plinth Scanner")
                    .font(.title.weight(.bold))
                    .foregroundColor(ScanTheme.text)
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
                connection
            }
            Spacer(minLength: 0)
            ScanIconButton(icon: "xmark", label: "Close", action: close)
        }
    }

    /// Green when there is somewhere to send scans. Tap to change it.
    private var connection: some View {
        Button { sheet = .destination } label: {
            HStack(spacing: 6) {
                Circle()
                    .fill(coordinator.targetURL == nil ? ScanTheme.amber : ScanTheme.emerald)
                    .frame(width: 8, height: 8)
                Text(coordinator.targetURL?.host ?? "Not connected")
                    .font(.footnote)
                    .foregroundColor(ScanTheme.muted)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            .frame(minHeight: 30)
            .contentShape(Rectangle())
        }
        .buttonStyle(ScanPressStyle())
        .accessibilityHint("Choose where scans are sent")
    }

    private var newScan: some View {
        let shape = RoundedRectangle(cornerRadius: 26, style: .continuous)
        return Button { sheet = .modes } label: {
            VStack(spacing: 14) {
                ScanEmblem(color: .white).frame(width: 128, height: 128)
                VStack(spacing: 4) {
                    Text("New scan").font(.title.weight(.bold))
                    Text("Capture a real part, 1:1.")
                        .font(.subheadline)
                        .opacity(0.85)
                }
            }
            .foregroundColor(.white)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 28)
            .padding(.horizontal, 20)
            .background(LinearGradient(colors: [ScanTheme.accent, Color(scanHex: 0x6E111C)],
                                       startPoint: .topLeading, endPoint: .bottomTrailing), in: shape)
            .overlay(shape.strokeBorder(Color.white.opacity(0.14)))
            .contentShape(shape)
        }
        .buttonStyle(ScanPressStyle())
    }

    private var tips: some View {
        Button { sheet = .tips } label: {
            HStack(spacing: 10) {
                Image(systemName: "lightbulb").foregroundColor(ScanTheme.amber)
                Text("Tips for a good scan").foregroundColor(ScanTheme.muted)
                Spacer()
                Image(systemName: "chevron.right").foregroundColor(ScanTheme.muted)
            }
            .font(.subheadline)
            .padding(.horizontal, 4)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(ScanPressStyle())
    }

    private var history: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Scans (\(ScanTheme.count(coordinator.savedScans.count)))")
                .font(.headline.monospacedDigit())
                .foregroundColor(ScanTheme.text)
            if coordinator.savedScans.isEmpty {
                Text("Finished scans show up here.")
                    .font(.subheadline)
                    .foregroundColor(ScanTheme.muted)
            }
            LazyVStack(spacing: 8) {
                ForEach(coordinator.savedScans) { item in row(item) }
            }
        }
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
                    Text(item.date.formatted(date: .abbreviated, time: .shortened))
                        .font(.caption2)
                        .foregroundColor(ScanTheme.muted)
                }
                Spacer(minLength: 0)
                Image(systemName: item.uploadedDesignId == nil ? "chevron.right" : "checkmark.circle.fill")
                    .foregroundColor(item.uploadedDesignId == nil ? ScanTheme.muted : ScanTheme.emerald)
                    .accessibilityLabel(item.uploadedDesignId == nil ? "Not sent" : "Sent")
            }
            .scanCard(12)
            .contentShape(Rectangle())
        }
        .buttonStyle(ScanPressStyle())
    }
}

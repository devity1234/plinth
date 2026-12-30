import SwiftUI

/// Colours, number formats and the small parts every scanner screen shares.
enum ScanTheme {
    static let canvas = Color(scanHex: 0x0B0D11)
    static let card = Color(scanHex: 0x151821)
    static let line = Color(scanHex: 0x262B38)
    static let accent = Color(scanHex: 0xE63946)
    static let emerald = Color(scanHex: 0x10B981)
    static let amber = Color(scanHex: 0xF59E0B)
    static let text = Color(scanHex: 0xF2F4F8)
    static let muted = Color(scanHex: 0x9AA3B5)

    /// Commas up to a million, a suffix after.
    static func count(_ n: Int) -> String {
        n < 1_000_000 ? n.formatted() : String(format: "%.1fM", Double(n) / 1_000_000)
    }

    /// Length, width, height. Length and width are the level extents, longest first.
    /// Only a TrueDepth scan is stored with Z up; the simulator always scans with Y up.
    static func extents(_ d: ScanPoint, mode: ScanMode) -> [Float] {
        #if targetEnvironment(simulator)
        let zUp = false
        #else
        let zUp = mode == .macro
        #endif
        let a = d.x, b = zUp ? d.y : d.z
        return [max(a, b), min(a, b), zUp ? d.z : d.y]
    }

    static func length(_ mm: Float, inches: Bool) -> String {
        guard mm.isFinite, mm > 0 else { return "—" }
        return String(format: inches ? "%.2f" : "%.1f", inches ? mm / 25.4 : mm)
    }

    static func size(_ d: ScanPoint, mode: ScanMode, inches: Bool = false) -> String {
        extents(d, mode: mode).map { length($0, inches: inches) }.joined(separator: " × ") + (inches ? " in" : " mm")
    }
}

extension Color {
    init(scanHex hex: UInt32) {
        self.init(.sRGB, red: Double((hex >> 16) & 0xFF) / 255, green: Double((hex >> 8) & 0xFF) / 255,
                  blue: Double(hex & 0xFF) / 255, opacity: 1)
    }
}

extension ScanMode {
    var scanShort: String {
        switch self {
        case .object: return "Part"
        case .area: return "Area"
        case .macro: return "Macro"
        }
    }
    var scanDetail: String {
        switch self {
        case .object: return "Guided LiDAR and photogrammetry. Can flip the part to get the underside."
        case .area: return "ARKit LiDAR depth with a live mesh."
        case .macro: return "Front TrueDepth structured light. One sharp view from 175–300 mm."
        }
    }
    var scanIcon: String {
        switch self {
        case .object: return "move.3d"
        case .area: return "square.stack.3d.up"
        case .macro: return "faceid"
        }
    }
}

extension BuildGoal {
    var scanTitle: String {
        switch self {
        case .cloneMesh: return "1:1 Exact Clone"
        case .cloneCad: return "1:1 Smooth CAD"
        case .buildAround: return "Design Around Scan"
        }
    }
    var scanDetail: String {
        switch self {
        case .cloneMesh: return "Keeps the scanned surface as it is."
        case .cloneCad: return "Rebuilds it with clean faces and edges."
        case .buildAround: return "Makes a new part that fits this one."
        }
    }
    var scanIcon: String {
        switch self {
        case .cloneMesh: return "cube.transparent"
        case .cloneCad: return "cube"
        case .buildAround: return "square.stack.3d.up"
        }
    }
}

extension View {
    func scanCard(_ padding: CGFloat = 16, fill: Color = ScanTheme.card, edge: Color = ScanTheme.line) -> some View {
        self.padding(padding)
            .background(fill, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(edge, lineWidth: 1))
    }

    func scanField() -> some View {
        self.padding(.horizontal, 14)
            .frame(minHeight: 46)
            .background(ScanTheme.canvas, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(ScanTheme.line))
    }
}

struct ScanPressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .animation(.spring(response: 0.25, dampingFraction: 0.7), value: configuration.isPressed)
    }
}

struct ScanButtonStyle: ButtonStyle {
    var primary = true

    func makeBody(configuration: Configuration) -> some View {
        Face(configuration: configuration, primary: primary)
    }

    /// A view of its own, because only a view hears whether the button is enabled.
    private struct Face: View {
        let configuration: ButtonStyleConfiguration
        let primary: Bool
        @Environment(\.isEnabled) private var enabled

        var body: some View {
            let shape = RoundedRectangle(cornerRadius: 14, style: .continuous)
            configuration.label
                .font(.headline)
                .lineLimit(1)
                .minimumScaleFactor(0.75)
                .padding(.horizontal, 12)
                .frame(maxWidth: .infinity, minHeight: 52)
                .foregroundColor(primary ? .white : ScanTheme.text)
                .background(primary ? ScanTheme.accent : ScanTheme.card, in: shape)
                .overlay(shape.strokeBorder(primary ? Color.clear : ScanTheme.line))
                .contentShape(shape)
                .opacity(enabled ? 1 : 0.4)
                .scaleEffect(configuration.isPressed ? 0.97 : 1)
                .animation(.spring(response: 0.25, dampingFraction: 0.7), value: configuration.isPressed)
        }
    }
}

struct ScanCaption: View {
    let text: String
    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text.uppercased())
            .font(.caption2.weight(.semibold))
            .tracking(1.4)
            .foregroundColor(ScanTheme.muted)
    }
}

struct ScanPill: View {
    let icon: String
    let text: String
    var color = ScanTheme.muted

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: icon).foregroundColor(color)
            Text(text).foregroundColor(ScanTheme.text)
        }
        .font(.caption.weight(.medium).monospacedDigit())
        .lineLimit(1)
        .padding(.horizontal, 10)
        .frame(minHeight: 30)
        .background(.ultraThinMaterial, in: Capsule())
        .overlay(Capsule().strokeBorder(color.opacity(0.35)))
    }
}

struct ScanIconButton: View {
    let icon: String
    let label: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.system(size: 16, weight: .semibold))
                .foregroundColor(ScanTheme.text)
                .frame(width: 44, height: 44)
                .background(.ultraThinMaterial, in: Circle())
                .overlay(Circle().strokeBorder(ScanTheme.line))
        }
        .buttonStyle(ScanPressStyle())
        .accessibilityLabel(label)
    }
}

/// Close on the left, a title in the middle, one optional action on the right.
struct ScanHeader<Trailing: View>: View {
    let title: String
    let close: () -> Void
    @ViewBuilder let trailing: () -> Trailing

    var body: some View {
        HStack(spacing: 10) {
            ScanIconButton(icon: "xmark", label: "Close", action: close)
            Spacer(minLength: 0)
            Text(title)
                .font(.headline)
                .foregroundColor(ScanTheme.text)
                .lineLimit(1)
                .minimumScaleFactor(0.8)
            Spacer(minLength: 0)
            trailing().frame(minWidth: 44, minHeight: 44)
        }
    }
}

/// 0–100. Without a value it shows work in progress that cannot be measured.
struct ScanProgressBar: View {
    let value: Double?
    var color = ScanTheme.accent

    var body: some View {
        GeometryReader { space in
            ZStack(alignment: .leading) {
                Capsule().fill(ScanTheme.line)
                if let value = value {
                    Capsule().fill(color)
                        .frame(width: space.size.width * CGFloat(min(100, max(0, value)) / 100))
                        .animation(.easeOut(duration: 0.3), value: value)
                } else {
                    TimelineView(.animation) { time in
                        let t = time.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.4) / 1.4
                        Capsule().fill(color)
                            .frame(width: space.size.width * 0.3)
                            .offset(x: space.size.width * CGFloat(t * 1.3 - 0.3))
                    }
                }
            }
            .clipShape(Capsule())
        }
        .frame(height: 8)
        .accessibilityElement()
        .accessibilityLabel("Progress")
        .accessibilityValue(value.map { "\(Int($0)) percent" } ?? "Working")
    }
}

/// The L × W × H readout.
struct ScanDimensions: View {
    let size: ScanPoint
    let mode: ScanMode
    var inches = false

    var body: some View {
        let values = ScanTheme.extents(size, mode: mode)
        HStack(spacing: 8) {
            column("L", values[0])
            divider
            column("W", values[1])
            divider
            column("H", values[2])
        }
    }

    private var divider: some View {
        Rectangle().fill(ScanTheme.line).frame(width: 1, height: 30)
    }

    private func column(_ name: String, _ mm: Float) -> some View {
        VStack(spacing: 2) {
            ScanCaption(name)
            HStack(alignment: .firstTextBaseline, spacing: 3) {
                Text(ScanTheme.length(mm, inches: inches))
                    .font(.system(size: 18, weight: .semibold).monospacedDigit())
                    .foregroundColor(ScanTheme.text)
                Text(inches ? "in" : "mm").font(.caption2).foregroundColor(ScanTheme.muted)
            }
            .lineLimit(1)
            .minimumScaleFactor(0.6)
        }
        .frame(maxWidth: .infinity)
        .accessibilityElement(children: .combine)
    }
}

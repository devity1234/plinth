import SwiftUI

/// The viewing hemisphere seen from above: the rim is level with the part, the middle is straight over it.
/// Green has been seen. The red arrow points to the nearest gap.
struct ScanCoverageRadar: View {
    let coverage: CoverageEngine

    private var underside: Bool { coverage.flipped && coverage.lowerPassPct < 100 }

    var body: some View {
        VStack(spacing: 4) {
            ScanCaption(underside ? "Underside" : "Coverage")
            Canvas { context, size in draw(context, size) }
                .frame(width: 112, height: 112)
            HStack(spacing: 5) {
                if let guidance = coverage.guidance {
                    // Up means move higher, right means move to your right.
                    Image(systemName: "arrow.up")
                        .rotationEffect(.radians(atan2(guidance.azimuthDelta, guidance.elevationDelta)))
                        .foregroundColor(ScanTheme.accent)
                }
                Text(coverage.guidance?.direction ?? "Move around the part")
                    .foregroundColor(ScanTheme.text)
                    .lineLimit(2)
                    .multilineTextAlignment(.center)
            }
            .font(.caption2.weight(.medium))
            .frame(width: 124)
        }
        .padding(8)
        .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(ScanTheme.line))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Coverage radar. \(coverage.guidance?.direction ?? "Move around the part")")
    }

    /// The engine names the side of the nearest gap in 45 degree steps. Right is 0, back is 90.
    private static func azimuth(of direction: String) -> Double? {
        let sides = ["right", "back-right", "back", "back-left", "left", "front-left", "front", "front-right"]
        return sides.firstIndex { direction.hasSuffix("on the \($0)") }.map { Double($0) * 45 }
    }

    private func draw(_ context: GraphicsContext, _ size: CGSize) {
        let center = CGPoint(x: size.width / 2, y: size.height / 2)
        let radius = min(size.width, size.height) / 2 - 2
        let cap = radius * 0.22, step = (radius - cap) / 3
        let counts = underside ? coverage.lowerHits : coverage.hits
        func point(_ degrees: Double, _ r: CGFloat) -> CGPoint {
            let a = degrees * .pi / 180
            return CGPoint(x: center.x + CGFloat(cos(a)) * r, y: center.y - CGFloat(sin(a)) * r)
        }
        // Three rings of 24 sectors, then the cap: the same 73 cells the engine counts.
        for ring in 0..<3 {
            let outer = radius - CGFloat(ring) * step - 0.75
            let inner = radius - CGFloat(ring + 1) * step + 0.75
            for sector in 0..<24 {
                let from = Double(sector) * 15 + 0.9, to = Double(sector + 1) * 15 - 0.9
                var wedge = Path()
                wedge.move(to: point(from, outer))
                wedge.addLine(to: point((from + to) / 2, outer))
                wedge.addLine(to: point(to, outer))
                wedge.addLine(to: point(to, inner))
                wedge.addLine(to: point(from, inner))
                wedge.closeSubpath()
                context.fill(wedge, with: .color(counts[ring * 24 + sector] > 0 ? ScanTheme.emerald : ScanTheme.line))
            }
        }
        let middle = Path(ellipseIn: CGRect(x: center.x - cap + 1, y: center.y - cap + 1,
                                            width: (cap - 1) * 2, height: (cap - 1) * 2))
        context.fill(middle, with: .color(counts[72] > 0 ? ScanTheme.emerald : ScanTheme.line))
        guard let direction = coverage.guidance?.direction else { return }
        if let target = Self.azimuth(of: direction) {
            var arrow = Path()
            arrow.move(to: point(target, radius + 1))
            arrow.addLine(to: point(target - 14, radius - step))
            arrow.addLine(to: point(target, radius - step * 0.6))
            arrow.addLine(to: point(target + 14, radius - step))
            arrow.closeSubpath()
            context.fill(arrow, with: .color(ScanTheme.accent))
            context.stroke(arrow, with: .color(.white), lineWidth: 1)
        } else if direction.hasSuffix("overhead") {
            context.stroke(middle, with: .color(ScanTheme.accent), lineWidth: 2.5)
        }
    }
}

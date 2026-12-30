import SwiftUI

/// A wireframe bounding cube inside a reticle.
struct ScanEmblem: View {
    var color = ScanTheme.accent
    var spinning = true
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 30, paused: !spinning || still)) { time in
            let angle = spinning && !still
                ? time.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 12) / 12 * 2 * .pi
                : 0.6
            Canvas { context, size in draw(context, size, angle) }
        }
        .accessibilityHidden(true)
    }

    private func draw(_ context: GraphicsContext, _ size: CGSize, _ angle: Double) {
        let side = min(size.width, size.height)
        let center = CGPoint(x: size.width / 2, y: size.height / 2)
        let tilt = 0.5
        let points: [CGPoint] = (0..<8).map { i in
            let x: Double = i & 1 == 0 ? -1 : 1
            let y: Double = i & 2 == 0 ? -1 : 1
            let z: Double = i & 4 == 0 ? -1 : 1
            let rx = x * cos(angle) + z * sin(angle)
            let rz = z * cos(angle) - x * sin(angle)
            let ry = y * cos(tilt) - rz * sin(tilt)
            let depth = y * sin(tilt) + rz * cos(tilt)
            let scale = Double(side) * 0.21 * 5 / (5 - depth)
            return CGPoint(x: center.x + CGFloat(rx * scale), y: center.y + CGFloat(ry * scale))
        }
        // The twelve edges join corners that differ in one bit.
        var edges = Path()
        for a in 0..<8 {
            for bit in [1, 2, 4] where a & bit == 0 {
                edges.move(to: points[a])
                edges.addLine(to: points[a | bit])
            }
        }
        context.stroke(edges, with: .color(color), style: StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round))
        for p in points {
            context.fill(Path(ellipseIn: CGRect(x: p.x - 2.5, y: p.y - 2.5, width: 5, height: 5)), with: .color(.white))
        }
        let half = side / 2 - 2, arm = side * 0.14
        var corners = Path()
        for sx: CGFloat in [-1, 1] {
            for sy: CGFloat in [-1, 1] {
                let corner = CGPoint(x: center.x + sx * half, y: center.y + sy * half)
                corners.move(to: CGPoint(x: corner.x - sx * arm, y: corner.y))
                corners.addLine(to: corner)
                corners.addLine(to: CGPoint(x: corner.x, y: corner.y - sy * arm))
            }
        }
        context.stroke(corners, with: .color(color.opacity(0.7)), lineWidth: 2)
    }
}

import ARKit
import SceneKit
import SwiftUI
import simd

enum ScanDisplay: String, CaseIterable {
    case rgb, confidence, wireframe, shaded
}

struct PointCloudRenderer: UIViewRepresentable {
    let surface: ScanSurface
    var display: ScanDisplay = .rgb
    var session: ARSession?
    var pins: [ScanPoint] = []
    var scale: Double = 1
    var onPin: ((ScanPoint) -> Void)?

    func makeCoordinator() -> Renderer { Renderer() }

    func makeUIView(context: Context) -> SCNView {
        let view: SCNView
        if let session {
            let ar = ARSCNView(frame: .zero)
            ar.session = session
            view = ar
        } else {
            view = SCNView(frame: .zero)
            view.backgroundColor = .black
            view.allowsCameraControl = true
            view.defaultCameraController.interactionMode = .orbitTurntable
            view.defaultCameraController.inertiaEnabled = true
        }
        view.scene = SCNScene()
        view.preferredFramesPerSecond = 60
        view.autoenablesDefaultLighting = true
        view.scene?.rootNode.addChildNode(context.coordinator.model)
        view.scene?.rootNode.addChildNode(context.coordinator.markers)
        let tap = UITapGestureRecognizer(target: context.coordinator, action: #selector(Renderer.tap(_:)))
        view.addGestureRecognizer(tap)
        return view
    }

    func updateUIView(_ view: SCNView, context: Context) {
        let renderer = context.coordinator
        renderer.onPin = onPin
        if renderer.revision != surface.revision || renderer.mode != display {
            renderer.revision = surface.revision
            renderer.mode = display
            renderer.model.geometry = Self.geometry(surface, display: display)
            if session == nil, !renderer.framed, let bounds = ScaleCalibration.bounds(surface) {
                let camera = SCNNode()
                camera.camera = SCNCamera()
                camera.camera?.zNear = 0.001
                camera.camera?.automaticallyAdjustsZRange = true
                let diagonal = max(0.02, simd_distance(bounds.min, bounds.max))
                renderer.radius = diagonal * 0.006
                camera.simdPosition = bounds.center + ScanPoint(0.55, 0.4, 1.25) * diagonal
                camera.look(at: SCNVector3(bounds.center))
                view.scene?.rootNode.addChildNode(camera)
                view.pointOfView = camera
                view.defaultCameraController.target = SCNVector3(bounds.center)
                renderer.framed = true
            }
        }
        renderer.annotate(pins, scale: scale)
    }

    private static func geometry(_ surface: ScanSurface, display: ScanDisplay) -> SCNGeometry? {
        if !surface.triangles.isEmpty && (surface.points.isEmpty || display == .wireframe || display == .shaded) {
            let count = surface.triangles.count * 3
            var vertices: [SCNVector3] = [], normals: [SCNVector3] = []
            vertices.reserveCapacity(count)
            normals.reserveCapacity(count)
            for t in surface.triangles {
                let n = SCNVector3(t.normal)
                vertices.append(SCNVector3(t.a)); vertices.append(SCNVector3(t.b)); vertices.append(SCNVector3(t.c))
                normals.append(n); normals.append(n); normals.append(n)
            }
            let element = SCNGeometryElement(indices: Array(UInt32(0)..<UInt32(count)), primitiveType: .triangles)
            let mesh = SCNGeometry(sources: [SCNGeometrySource(vertices: vertices), SCNGeometrySource(normals: normals)], elements: [element])
            let material = SCNMaterial()
            material.diffuse.contents = UIColor.systemTeal
            material.isDoubleSided = true
            material.fillMode = display == .wireframe ? .lines : .fill
            mesh.materials = [material]
            return mesh
        }
        let points = surface.points
        guard !points.isEmpty else { return nil }
        let vertices = SCNGeometrySource(vertices: points.map { SCNVector3($0.position) })
        let colors = points.map { item -> SIMD4<Float> in
            if display == .confidence {
                return item.confidence > 0.75 ? SIMD4(0.1, 0.95, 0.45, 1) : SIMD4(1, 0.65, 0.1, 1)
            }
            return SIMD4<Float>(item.color, 1)
        }
        let rgb = SCNGeometrySource(data: colors.withUnsafeBytes { Data($0) }, semantic: .color, vectorCount: points.count,
                                    usesFloatComponents: true, componentsPerVector: 4, bytesPerComponent: 4,
                                    dataOffset: 0, dataStride: MemoryLayout<SIMD4<Float>>.stride)
        let dots = SCNGeometryElement(indices: Array(UInt32(0)..<UInt32(points.count)), primitiveType: .point)
        dots.pointSize = 0.003
        dots.minimumPointScreenSpaceRadius = 1.5
        dots.maximumPointScreenSpaceRadius = 6
        let result = SCNGeometry(sources: [vertices, rgb], elements: [dots])
        let material = SCNMaterial()
        material.lightingModel = .constant
        result.materials = [material]
        return result
    }

    @MainActor final class Renderer: NSObject {
        let model = SCNNode(), markers = SCNNode()
        var revision: UUID?
        var mode: ScanDisplay?
        var framed = false
        var radius: Float = 0.001
        var onPin: ((ScanPoint) -> Void)?
        private var previous: [ScanPoint] = []
        private var previousScale: Double = 1

        @objc func tap(_ gesture: UITapGestureRecognizer) {
            guard let view = gesture.view as? SCNView, let onPin else { return }
            let point = gesture.location(in: view)
            let hits = view.hitTest(point, options: [.backFaceCulling: false, .rootNode: model])
            if let hit = hits.first(where: { $0.node === model }) { onPin(ScanPoint(hit.worldCoordinates)) }
        }

        func annotate(_ pins: [ScanPoint], scale: Double) {
            guard previous != pins || previousScale != scale else { return }
            previous = pins
            previousScale = scale
            markers.childNodes.forEach { $0.removeFromParentNode() }
            func marker(_ geometry: SCNGeometry, at p: ScanPoint) -> SCNNode {
                let material = SCNMaterial()
                material.lightingModel = .constant
                material.diffuse.contents = UIColor.systemYellow
                material.readsFromDepthBuffer = false
                geometry.materials = [material]
                let node = SCNNode(geometry: geometry)
                node.renderingOrder = 10
                node.simdPosition = p
                markers.addChildNode(node)
                return node
            }
            for p in pins { _ = marker(SCNSphere(radius: CGFloat(radius)), at: p) }
            guard pins.count == 2 else { return }
            let a = pins[0], b = pins[1], length = simd_distance(a, b)
            guard length > 0 else { return }
            let line = marker(SCNCylinder(radius: CGFloat(radius * 0.22), height: CGFloat(length)), at: (a+b)/2)
            line.simdOrientation = simd_quatf(from: ScanPoint(0, 1, 0), to: (b-a) / length)
            let text = SCNText(string: String(format: "%.2f mm", Double(length) * 1000 * scale), extrusionDepth: 0)
            text.font = .monospacedDigitSystemFont(ofSize: 10, weight: .semibold)
            let label = marker(text, at: (a+b)/2 + ScanPoint(0, radius*2, 0))
            label.simdScale = ScanPoint(repeating: radius * 0.45)
            label.constraints = [SCNBillboardConstraint()]
        }
    }
}

struct InspectSceneView: View {
    let surface: ScanSurface
    @Binding var pins: [ScanPoint]
    var scale: Double = 1
    var display: ScanDisplay = .shaded

    var body: some View {
        PointCloudRenderer(surface: surface, display: display, pins: pins, scale: scale) { p in
            if pins.count >= 2 { pins = [] }
            pins.append(p)
        }
    }
}

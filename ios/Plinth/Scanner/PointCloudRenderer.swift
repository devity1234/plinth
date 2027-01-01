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
    var roi: ScanROI?
    var usdzURL: URL?
    var pins: [ScanPoint] = []
    var scale: Double = 1
    var onPin: ((ScanPoint) -> Void)?

    func makeCoordinator() -> Renderer { Renderer() }

    func makeUIView(context: Context) -> SCNView {
        let view: SCNView
        if let session {
            let ar = ARSCNView(frame: .zero)
            ar.session = session
            ar.delegate = context.coordinator.meshDelegate
            ar.automaticallyUpdatesLighting = false
            view = ar
        } else {
            view = SCNView(frame: .zero)
            view.backgroundColor = .black
            view.antialiasingMode = .multisampling4X
            view.allowsCameraControl = true
            view.defaultCameraController.interactionMode = .orbitTurntable
            view.defaultCameraController.inertiaEnabled = true
        }
        view.scene = SCNScene()
        view.preferredFramesPerSecond = 60
        if session == nil {
            let lights: [(SCNLight.LightType, CGFloat, Float, Float)] = [
                (.ambient, 480, 0, 0), (.directional, 1050, -0.7, -0.7), (.directional, 380, 0.4, 1.9)
            ]
            for (type, power, x, y) in lights {
                let node = SCNNode()
                node.light = SCNLight()
                node.light?.type = type
                node.light?.intensity = power
                node.eulerAngles = SCNVector3(x, y, 0)
                view.scene?.rootNode.addChildNode(node)
            }
        }
        view.scene?.rootNode.addChildNode(context.coordinator.model)
        view.scene?.rootNode.addChildNode(context.coordinator.markers)
        if session != nil {
            view.scene?.rootNode.addChildNode(context.coordinator.roiNode)
            context.coordinator.updateROI(roi)
        }
        let tap = UITapGestureRecognizer(target: context.coordinator, action: #selector(Renderer.tap(_:)))
        view.addGestureRecognizer(tap)
        return view
    }

    func updateUIView(_ view: SCNView, context: Context) {
        if session != nil {
            context.coordinator.updateROI(roi)
            return
        }
        let renderer = context.coordinator
        renderer.onPin = onPin
        let url = display == .wireframe || display == .confidence ? nil : (usdzURL ?? surface.usdzURL)
        if renderer.revision != surface.revision || renderer.mode != display || renderer.url != url {
            renderer.revision = surface.revision
            renderer.mode = display
            renderer.url = url
            let ticket = UUID()
            renderer.ticket = ticket
            let scan = surface, mode = display
            // Never rebuild an Inspect mesh or a large fallback point cloud on
            // the main thread. A newer display selection invalidates this load.
            renderer.loader.async { [weak renderer, weak view] in
                let content = SCNNode()
                var frameBounds = scan.modelBounds
                if let url, let scene = try? SCNScene(url: url, options: nil) {
                    content.addChildNode(scene.rootNode.clone())
                    let box = content.boundingBox
                    let rendered = ScanBounds(min: ScanPoint(box.min), max: ScanPoint(box.max))
                    if rendered.valid { frameBounds = rendered }
                } else {
                    content.geometry = Self.geometry(scan, display: mode)
                }
                let bounds = frameBounds ?? ScaleCalibration.bounds(scan)
                DispatchQueue.main.async { [weak renderer, weak view] in
                    guard let renderer, let view, renderer.ticket == ticket else { return }
                    renderer.model.childNodes.forEach { $0.removeFromParentNode() }
                    renderer.model.addChildNode(content)
                    if let bounds { renderer.frame(view, bounds: bounds) }
                }
            }
        }
        renderer.annotate(pins, scale: scale)
    }

    private nonisolated static func geometry(_ surface: ScanSurface, display: ScanDisplay) -> SCNGeometry? {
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

    // ARSCNView owns and transforms one node per anchor identifier. Keep the
    // callback on SceneKit's renderer thread. Never touch SwiftUI state here.
    final class MeshDelegate: NSObject, ARSCNViewDelegate {
        private let wireName = "plinth.mesh.edges"

        func renderer(_ renderer: SCNSceneRenderer, didAdd node: SCNNode, for anchor: ARAnchor) {
            guard let mesh = anchor as? ARMeshAnchor else { return }
            node.name = mesh.identifier.uuidString
            refresh(node, mesh.geometry)
        }

        func renderer(_ renderer: SCNSceneRenderer, didUpdate node: SCNNode, for anchor: ARAnchor) {
            guard let mesh = anchor as? ARMeshAnchor else { return }
            refresh(node, mesh.geometry)
        }

        func renderer(_ renderer: SCNSceneRenderer, didRemove node: SCNNode, for anchor: ARAnchor) {
            guard anchor is ARMeshAnchor else { return }
            node.geometry = nil
            node.childNode(withName: wireName, recursively: false)?.removeFromParentNode()
            node.childNode(withName: "plinth.mesh.depth", recursively: false)?.removeFromParentNode()
        }

        private func refresh(_ node: SCNNode, _ mesh: ARMeshGeometry) {
            let faces = mesh.faces
            guard faces.count > 0, faces.indexCountPerPrimitive == 3 else {
                node.geometry = nil
                node.childNode(withName: wireName, recursively: false)?.geometry = nil
                node.childNode(withName: "plinth.mesh.depth", recursively: false)?.geometry = nil
                return
            }
            func source(_ data: ARGeometrySource, _ semantic: SCNGeometrySource.Semantic) -> SCNGeometrySource {
                SCNGeometrySource(buffer: data.buffer, vertexFormat: data.format, semantic: semantic,
                                  vertexCount: data.count, dataOffset: data.offset, dataStride: data.stride)
            }
            let sources = [source(mesh.vertices, .vertex), source(mesh.normals, .normal)]
            let indices = Data(bytes: faces.buffer.contents(), count: faces.count * 3 * faces.bytesPerIndex)
            let element = SCNGeometryElement(data: indices, primitiveType: .triangles,
                                             primitiveCount: faces.count, bytesPerIndex: faces.bytesPerIndex)
            func layer(_ mode: SCNFillMode, color: UIColor) -> SCNGeometry {
                let geometry = SCNGeometry(sources: sources, elements: [element])
                let material = SCNMaterial()
                material.lightingModel = .constant
                material.diffuse.contents = color
                material.fillMode = mode
                material.isDoubleSided = true
                material.readsFromDepthBuffer = true
                material.writesToDepthBuffer = mode == .fill
                geometry.materials = [material]
                return geometry
            }
            // Pre-fill depth across all reconstructed real surfaces, so back
            // faces and wires behind closer anchors stay hidden through the tint.
            let occluder = node.childNode(withName: "plinth.mesh.depth", recursively: false) ?? SCNNode()
            occluder.name = "plinth.mesh.depth"
            occluder.renderingOrder = -1
            occluder.geometry = layer(.fill, color: .white)
            occluder.geometry?.firstMaterial?.colorBufferWriteMask = []
            if occluder.parent == nil { node.addChildNode(occluder) }
            node.geometry = layer(.fill, color: UIColor(red: 0, green: 0.88, blue: 0.59, alpha: 0.29))
            let wire = node.childNode(withName: wireName, recursively: false) ?? SCNNode()
            wire.name = wireName
            wire.renderingOrder = 1
            wire.geometry = layer(.lines, color: UIColor(red: 0.36, green: 1, blue: 0.9, alpha: 0.43))
            if wire.parent == nil { node.addChildNode(wire) }
        }
    }

    /// Updates a lightweight 3D targeting cube + corner brackets + center reticle
    /// around the locked foreground ROI so the user sees the active capture zone.
    static func applyROI(_ roi: ScanROI?, to container: SCNNode,
                         lastCenter: inout ScanPoint?, lastRadius: inout Float?) {
        guard let roi else {
            if !container.isHidden {
                SCNTransaction.begin()
                SCNTransaction.disableActions = true
                container.isHidden = true
                SCNTransaction.commit()
            }
            lastCenter = nil
            return
        }
        let radiusChanged = lastRadius.map { abs($0 - roi.radiusM) > 1e-4 } ?? true
        let centerChanged = lastCenter != roi.center
        guard radiusChanged || centerChanged || container.isHidden else { return }
        SCNTransaction.begin()
        SCNTransaction.disableActions = true
        container.isHidden = false
        container.simdPosition = roi.center
        lastCenter = roi.center
        if radiusChanged {
            lastRadius = roi.radiusM
            container.childNodes.forEach { $0.removeFromParentNode() }
            let r = roi.radiusM

            func lineNode(vertices: [SCNVector3], indices: [UInt32], color: UIColor, order: Int) -> SCNNode {
                let source = SCNGeometrySource(vertices: vertices)
                let element = SCNGeometryElement(indices: indices, primitiveType: .line)
                let geometry = SCNGeometry(sources: [source], elements: [element])
                let material = SCNMaterial()
                material.lightingModel = .constant
                material.diffuse.contents = color
                material.readsFromDepthBuffer = true
                material.writesToDepthBuffer = false
                geometry.materials = [material]
                let node = SCNNode(geometry: geometry)
                node.renderingOrder = order
                return node
            }

            // 1. Subtle outer wireframe cube (12 edges)
            let corners: [SCNVector3] = (0..<8).map { i in
                SCNVector3(i & 1 == 0 ? -r : r, i & 2 == 0 ? -r : r, i & 4 == 0 ? -r : r)
            }
            let cubeEdges: [UInt32] = [
                0, 1, 2, 3, 4, 5, 6, 7,
                0, 2, 1, 3, 4, 6, 5, 7,
                0, 4, 1, 5, 2, 6, 3, 7,
            ]
            container.addChildNode(lineNode(
                vertices: corners,
                indices: cubeEdges,
                color: UIColor(red: 0.36, green: 1.0, blue: 0.90, alpha: 0.30),
                order: 4
            ))

            // 2. Crisp 8 corner L-brackets (24 segments)
            let arm = r * 0.24
            var bracketVertices: [SCNVector3] = []
            bracketVertices.reserveCapacity(48)
            for sx: Float in [-1, 1] {
                for sy: Float in [-1, 1] {
                    for sz: Float in [-1, 1] {
                        let c = SCNVector3(sx * r, sy * r, sz * r)
                        bracketVertices.append(c); bracketVertices.append(SCNVector3(sx * (r - arm), sy * r, sz * r))
                        bracketVertices.append(c); bracketVertices.append(SCNVector3(sx * r, sy * (r - arm), sz * r))
                        bracketVertices.append(c); bracketVertices.append(SCNVector3(sx * r, sy * r, sz * (r - arm)))
                    }
                }
            }
            container.addChildNode(lineNode(
                vertices: bracketVertices,
                indices: Array(UInt32(0)..<UInt32(bracketVertices.count)),
                color: UIColor(red: 0.95, green: 0.98, blue: 1.0, alpha: 0.85),
                order: 5
            ))

            // 3. Subtle center reticle crosshair at locked roiCenter
            let tick = min(Float(0.025), r * 0.14)
            let cross: [SCNVector3] = [
                SCNVector3(-tick, 0, 0), SCNVector3(tick, 0, 0),
                SCNVector3(0, -tick, 0), SCNVector3(0, tick, 0),
                SCNVector3(0, 0, -tick), SCNVector3(0, 0, tick),
            ]
            container.addChildNode(lineNode(
                vertices: cross,
                indices: [0, 1, 2, 3, 4, 5],
                color: UIColor(red: 0.90, green: 0.22, blue: 0.27, alpha: 0.85),
                order: 6
            ))
        }
        SCNTransaction.commit()
    }

    @MainActor final class Renderer: NSObject {
        let meshDelegate = MeshDelegate()
        let loader = DispatchQueue(label: "studio.plinth.inspect", qos: .userInitiated)
        var ticket = UUID()
        var url: URL?
        let model = SCNNode(), markers = SCNNode(), roiNode = SCNNode()
        var revision: UUID?
        var mode: ScanDisplay?
        var framed = false
        var radius: Float = 0.001
        var onPin: ((ScanPoint) -> Void)?
        private var previous: [ScanPoint] = []
        private var previousScale: Double = 1
        private var lastROICenter: ScanPoint?
        private var lastROIRadius: Float?

        func updateROI(_ roi: ScanROI?) {
            PointCloudRenderer.applyROI(roi, to: roiNode, lastCenter: &lastROICenter, lastRadius: &lastROIRadius)
        }

        func frame(_ view: SCNView, bounds: ScanBounds) {
            guard !framed else { return }
            let camera = SCNNode()
            camera.camera = SCNCamera()
            camera.camera?.zNear = 0.001
            camera.camera?.automaticallyAdjustsZRange = true
            let diagonal = max(0.02, simd_distance(bounds.min, bounds.max))
            radius = diagonal * 0.006
            let portrait = Float(max(1, view.bounds.height / max(1, view.bounds.width)))
            camera.simdPosition = bounds.center + ScanPoint(0.55, 0.4, 1.25) * diagonal * portrait
            camera.look(at: SCNVector3(bounds.center))
            view.scene?.rootNode.addChildNode(camera)
            view.pointOfView = camera
            view.defaultCameraController.target = SCNVector3(bounds.center)
            framed = true
        }

        @objc func tap(_ gesture: UITapGestureRecognizer) {
            guard let view = gesture.view as? SCNView, let onPin else { return }
            let point = gesture.location(in: view)
            let hits = view.hitTest(point, options: [.backFaceCulling: false, .rootNode: model])
            for hit in hits {
                var ancestor: SCNNode? = hit.node
                while let node = ancestor, node !== markers {
                    if node === model {
                        onPin(ScanPoint(hit.worldCoordinates))
                        return
                    }
                    ancestor = node.parent
                }
            }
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
    var usdzURL: URL?

    var body: some View {
        PointCloudRenderer(surface: surface, display: display, usdzURL: usdzURL, pins: pins, scale: scale) { p in
            if pins.count >= 2 { pins = [] }
            pins.append(p)
        }
    }
}

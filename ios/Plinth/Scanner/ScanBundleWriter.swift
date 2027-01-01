#if os(iOS)
import ARKit
#endif
import SceneKit
import CryptoKit
import Foundation
import ModelIO
import simd
import zlib

private extension Data {
    mutating func le<T: FixedWidthInteger>(_ value: T) {
        var v = value.littleEndian
        Swift.withUnsafeBytes(of: &v) { append(contentsOf: $0) }
    }
}

enum BinarySTLWriter {
    static func write(_ triangles: [ScanTriangle], to url: URL) throws {
        guard (1...((128 * 1024 * 1024 - 84) / 50)).contains(triangles.count) else {
            throw ScanError("No usable surface or STL exceeds 128 MiB.")
        }
        var data = Data(repeating: 0, count: 80)
        data.le(UInt32(triangles.count))
        try data.write(to: url)
        let file = try FileHandle(forWritingTo: url)
        defer { try? file.close() }
        try file.seekToEnd()
        data.removeAll(keepingCapacity: true)
        for t in triangles {
            for v in [t.normal, t.a, t.b, t.c] {
                guard v.x.isFinite, v.y.isFinite, v.z.isFinite else { throw ScanError("Invalid triangle in scan.") }
                data.le(v.x.bitPattern)
                data.le(v.y.bitPattern)
                data.le(v.z.bitPattern)
            }
            data.le(UInt16(0))
            if data.count >= 65536 {
                try file.write(contentsOf: data)
                data.removeAll(keepingCapacity: true)
            }
        }
        try file.write(contentsOf: data)
    }

    #if os(iOS)
    static func triangles(_ anchor: ARMeshAnchor) -> [ScanTriangle] {
        let vertices = anchor.geometry.vertices, faces = anchor.geometry.faces
        guard faces.indexCountPerPrimitive == 3, faces.bytesPerIndex == 4 else { return [] }
        let indices = faces.buffer.contents().assumingMemoryBound(to: UInt32.self)
        return extract(count: faces.count * 3, indices: indices, vertices: vertices.buffer.contents() + vertices.offset,
                       stride: vertices.stride, vertexCount: vertices.count, transform: anchor.transform)
    }
    #endif

    static func triangles(_ asset: MDLAsset) throws -> [ScanTriangle] {
        var result: [ScanTriangle] = []
        func visit(_ object: MDLObject, parent: simd_float4x4, depth: Int) {
            guard depth < 64 else { return }
            let local = object.transform?.matrix ?? matrix_identity_float4x4
            let world = object.transform?.resetsTransform == true ? local : parent * local
            if let mesh = object as? MDLMesh,
               let positions = mesh.vertexAttributeData(forAttributeNamed: MDLVertexAttributePosition, as: .float3),
               let parts = mesh.submeshes as? [MDLSubmesh] {
                for part in parts {
                    let buffer = part.indexBuffer(asIndexType: .uInt32)
                    let map = buffer.map()
                    var counts: [UInt8] = []
                    if part.geometryType == .variableTopology, let topology = part.topology,
                       let faces = topology.faceTopology {
                        let faceMap = faces.map()
                        withExtendedLifetime(faceMap) {
                            counts = Array(UnsafeBufferPointer(start: faceMap.bytes.assumingMemoryBound(to: UInt8.self),
                                                               count: min(faces.length, topology.faceCount)))
                        }
                    }
                    withExtendedLifetime((positions, buffer, map)) {
                        result += extract(count: min(buffer.length / 4, part.indexCount),
                                          indices: map.bytes.assumingMemoryBound(to: UInt32.self),
                                          vertices: positions.dataStart, stride: positions.stride,
                                          vertexCount: mesh.vertexCount, transform: world,
                                          type: part.geometryType, counts: counts)
                    }
                }
            }
            if let instance = object.instance {
                visit(instance, parent: world, depth: depth + 1)
            }
            for child in object.children.objects { visit(child, parent: world, depth: depth + 1) }
        }
        for i in 0..<asset.count { visit(asset.object(at: i), parent: matrix_identity_float4x4, depth: 0) }
        if result.isEmpty, let url = asset.url, let scene = try? SCNScene(url: url, options: nil) {
            result = triangles(scene.rootNode)
        }
        return result
    }

    // SceneKit may resolve USD references that Model I/O cannot materialize.
    // Accumulate local transforms explicitly from the root so offscreen scenes never
    // lose parent scale (stale simdWorldTransform) or double-apply USDZ metersPerUnit.
    static func triangles(_ node: SCNNode, parent: simd_float4x4 = matrix_identity_float4x4) -> [ScanTriangle] {
        let world = parent * node.simdTransform
        var result: [ScanTriangle] = []
        if let mesh = node.geometry, let source = mesh.sources(for: .vertex).first,
           source.usesFloatComponents, source.bytesPerComponent == 4, source.componentsPerVector >= 3,
           source.vectorCount > 0, source.dataStride >= 12,
           source.dataOffset + (source.vectorCount - 1) * source.dataStride + 12 <= source.data.count {
            for element in mesh.elements {
                let width = element.bytesPerIndex
                guard [1, 2, 4].contains(width) else { continue }
                let type: MDLGeometryType
                switch element.primitiveType {
                case .triangles: type = .triangles
                case .triangleStrip: type = .triangleStrips
                case .polygon: type = .variableTopology
                default: continue
                }
                let indices: [UInt32] = element.data.withUnsafeBytes { bytes in
                    (0..<(bytes.count / width)).map { i -> UInt32 in
                        if width == 1 { return UInt32(bytes[i]) }
                        if width == 2 { return UInt32(bytes.loadUnaligned(fromByteOffset: i * 2, as: UInt16.self)) }
                        return bytes.loadUnaligned(fromByteOffset: i * 4, as: UInt32.self)
                    }
                }
                let skip = type == .variableTopology ? element.primitiveCount : 0
                guard skip < indices.count else { continue }
                let counts = indices.prefix(skip).compactMap { UInt8(exactly: $0) }
                guard counts.count == skip else { continue }
                source.data.withUnsafeBytes { raw in
                    indices.withUnsafeBufferPointer { ids in
                        guard let base = raw.baseAddress, let start = ids.baseAddress else { return }
                        result += extract(count: ids.count - skip, indices: start + skip,
                                          vertices: base + source.dataOffset, stride: source.dataStride,
                                          vertexCount: source.vectorCount, transform: world,
                                          type: type, counts: counts)
                    }
                }
            }
        }
        for child in node.childNodes { result += triangles(child, parent: world) }
        return result
    }

    static func sceneBounds(_ root: SCNNode) -> ScanBounds? {
        var box: ScanBounds?
        func visit(_ node: SCNNode, parent: simd_float4x4) {
            let world = parent * node.simdTransform
            if let mesh = node.geometry {
                let bb = mesh.boundingBox
                let lo = ScanPoint(Float(bb.min.x), Float(bb.min.y), Float(bb.min.z))
                let hi = ScanPoint(Float(bb.max.x), Float(bb.max.y), Float(bb.max.z))
                if (0..<3).allSatisfy({ lo[$0].isFinite && hi[$0].isFinite && lo[$0] <= hi[$0] }), lo != hi {
                    for corner in 0..<8 {
                        let local = SIMD4<Float>(
                            corner & 1 == 0 ? lo.x : hi.x,
                            corner & 2 == 0 ? lo.y : hi.y,
                            corner & 4 == 0 ? lo.z : hi.z,
                            1
                        )
                        let p4 = world * local
                        let p = ScanPoint(p4.x, p4.y, p4.z)
                        if box == nil { box = ScanBounds(min: p, max: p) }
                        box?.include(p)
                    }
                }
            }
            for child in node.childNodes { visit(child, parent: world) }
        }
        visit(root, parent: matrix_identity_float4x4)
        return box
    }

    static func extract(count: Int, indices: UnsafePointer<UInt32>, vertices: UnsafeRawPointer,
                        stride: Int, vertexCount: Int, transform: simd_float4x4,
                        type: MDLGeometryType = .triangles, counts: [UInt8] = []) -> [ScanTriangle] {
        guard count >= 3 else { return [] }
        let columns = transform.columns
        func xyz(_ v: SIMD4<Float>) -> ScanPoint { ScanPoint(v.x, v.y, v.z) }
        let reverse = simd_determinant(simd_float3x3(columns: (xyz(columns.0), xyz(columns.1), xyz(columns.2)))) < 0
        func vertex(_ index: Int) -> ScanPoint {
            let v = (vertices + index * stride).assumingMemoryBound(to: Float.self)
            let p = transform * SIMD4<Float>(v[0], v[1], v[2], 1)
            return ScanPoint(p.x, p.y, p.z)
        }
        var output: [ScanTriangle] = []
        output.reserveCapacity(count / 3)
        func emit(_ i: Int, _ j: Int, _ k: Int) {
            let a = Int(indices[i]), b = Int(indices[reverse ? k : j]), c = Int(indices[reverse ? j : k])
            guard max(a, b, c) < vertexCount else { return }
            let t = ScanTriangle(a: vertex(a), b: vertex(b), c: vertex(c))
            let normal = t.normal
            if normal.x.isFinite && normal.y.isFinite && normal.z.isFinite { output.append(t) }
        }
        switch type {
        case .triangles:
            for i in Swift.stride(from: 0, to: count - 2, by: 3) { emit(i, i+1, i+2) }
        case .triangleStrips:
            for i in 0..<(count - 2) {
                if i.isMultiple(of: 2) { emit(i, i+1, i+2) }
                else { emit(i+1, i, i+2) }
            }
        case .quads:
            for i in Swift.stride(from: 0, to: count - 3, by: 4) {
                emit(i, i+1, i+2)
                emit(i, i+2, i+3)
            }
        case .variableTopology:
            var start = 0
            for n in counts {
                let end = start + Int(n)
                guard end <= count else { break }
                if n >= 3 {
                    for i in (start+1)..<(end-1) { emit(start, i, i+1) }
                }
                start = end
            }
        default: break
        }
        return output
    }
}

enum ScanBundleWriter {
    static let maxBytes = 512 * 1024 * 1024

    static func hex(_ digest: SHA256.Digest) -> String {
        digest.map { String(format: "%02x", $0) }.joined()
    }

    static func hash(_ url: URL) throws -> String {
        var sha = SHA256()
        try read(url) { sha.update(data: $0) }
        return hex(sha.finalize())
    }

    private static func read(_ url: URL, body: (Data) throws -> Void) throws {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        while let block = try handle.read(upToCount: 256 * 1024), !block.isEmpty {
            try Task.checkCancellation()
            try body(block)
        }
    }

    private static func validate(_ scan: ScanManifest) throws {
        func positive(_ x: Double) -> Bool { x > 0 && x <= 1e6 }
        func vector(_ p: ScanPoint) -> Bool { (0..<3).allSatisfy { abs(p[$0]) <= 1e6 } }
        func pose(_ p: ScanPose) -> Bool {
            let q = p.quaternionXyzw
            return vector(p.translationM) && (0..<4).allSatisfy { abs(q[$0]) <= 1 } && abs((q*q).sum() - 1) <= 0.00019
        }
        func camera(_ k: ScanIntrinsics, limit: Int) -> Bool {
            (1...8192).contains(k.width) && (1...8192).contains(k.height) && k.width * k.height <= limit &&
                positive(Double(k.fx)) && positive(Double(k.fy)) &&
                (-0.5...Float(k.width)).contains(k.cx) && (-0.5...Float(k.height)).contains(k.cy)
        }
        let c = scan.coverage
        guard scan.captureId.range(of: #"^[a-f0-9]{32}\z"#, options: .regularExpression) != nil,
              scan.capturedAt.hasSuffix("Z"), scan.world == "right_handed_m", scan.device.platform == "ios",
              (1...128).contains(scan.device.model.count), (1...64).contains(scan.device.osVersion.count),
              Set(scan.sensors).count == scan.sensors.count, !scan.sensors.contains(.arcoreRawDepth),
              (1...72).contains(c.azimuthBins), (1...36).contains(c.elevationBins),
              c.hits.allSatisfy({ (0...65535).contains($0) }),
              [c.trackingFraction, c.validDepthFraction].compactMap({ $0 }).allSatisfy({ (0...1).contains($0) }),
              scan.gravity.map({ abs(simd_length_squared($0) - 1) < 0.00019 }) ?? true else {
            throw ScanError("Invalid device, origin or coverage grid.")
        }
        if let ref = scan.caliper {
            let mm = Double(simd_distance(ref.pointA, ref.pointB)) * 1000
            guard vector(ref.pointA), vector(ref.pointB), mm >= 0.1, positive(ref.knownMm),
                  ref.uncertaintyMm.map(positive) ?? true, (0.25...4).contains(ref.knownMm / mm) else {
                throw ScanError("Invalid scale anchors.")
            }
        }
        for mesh in scan.meshes {
            let ext = (mesh.path as NSString).pathExtension
            guard pose(mesh.meshToWorld), ["stl","obj","ply","usdz"].contains(ext),
                  ext == "usdz" ? mesh.metersPerUnit == nil : positive(mesh.metersPerUnit ?? 0) else {
                throw ScanError("Invalid mesh transform or units.")
            }
        }
        let times: ClosedRange<Int64> = 0...86_400_000_000
        var depthTimes = Set<Int64>()
        for f in scan.keyframes {
            guard f.cameraToWorld.map(pose) ?? true,
                  f.gravity.map({ abs(simd_length_squared($0) - 1) < 0.00019 }) ?? true,
                  f.angularSpeedRadS.map({ (0...1000).contains($0) }) ?? true,
                  f.pressurePa.map({ $0 > 0 && $0 <= 200000 }) ?? true else { throw ScanError("Invalid frame telemetry.") }
            if let d = f.depth {
                guard times.contains(d.timeUs), depthTimes.insert(d.timeUs).inserted,
                      d.path.hasSuffix(".d16"), [.lidar, .trueDepth].contains(d.source), scan.sensors.contains(d.source),
                      camera(d.intrinsics, limit: 4_000_000), positive(d.unitMm), d.encoding == "u16le_z",
                      d.confidence.map({ $0.path.hasSuffix(".c8") && $0.encoding == "arkit_012" }) ?? true else {
                    throw ScanError("Invalid depth frame.")
                }
            }
            if let rgb = f.rgb {
                guard times.contains(rgb.timeUs), rgb.path.hasSuffix(".jpg") || rgb.path.hasSuffix(".png"),
                      rgb.intrinsics.map({ camera($0, limit: 24_000_000) }) ?? true,
                      rgb.rgbToWorld.map(pose) ?? true else { throw ScanError("Invalid RGB frame.") }
            }
        }
    }

    static func write(_ input: ScanManifest, in folder: URL) throws -> URL {
        try validate(input)
        var manifest = input
        let paths = input.paths
        guard input.schemaVersion == 1, input.bounds.valid, input.prompt.unicodeScalars.count <= 8192,
              input.keyframes.count <= 2048, input.meshes.count <= 4,
              !input.meshes.isEmpty || input.keyframes.contains(where: { $0.depth != nil && $0.tracking == .normal && $0.cameraToWorld != nil }),
              input.coverage.hits.count == input.coverage.azimuthBins * input.coverage.elevationBins,
              (input.buildGoal == .buildAround) == (input.fit != nil),
              Set(paths).count == paths.count, !paths.isEmpty else { throw ScanError("Incomplete scan geometry or manifest.") }
        if let fit = input.fit {
            guard (1...16).contains(fit.regions.count), fit.regions.allSatisfy({ box in
                box.valid && (0..<3).allSatisfy { box.min[$0] <= input.bounds.max[$0] && box.max[$0] >= input.bounds.min[$0] }
            }),
                  (0...1000).contains(fit.clearanceMm), fit.toleranceMm > 0, fit.toleranceMm <= 1e6,
                  fit.insertionDirection.map({ simd_length_squared($0) > 0 }) ?? true else {
                throw ScanError("Specify a fit region, clearance and positive tolerance.")
            }
        }
        let temp = folder.appendingPathComponent("scan.zip.part")
        let destination = folder.appendingPathComponent("scan.zip")
        defer { try? FileManager.default.removeItem(at: temp) }
        try Data().write(to: temp)
        let file = try FileHandle(forWritingTo: temp)
        defer { try? file.close() }
        var directory = Data(), expanded = 0
        manifest.files = []
        var expected: [String: Int] = [:]
        var previous: Int64 = -1
        for frame in manifest.keyframes {
            guard frame.timeUs > previous, frame.timeUs <= 86_400_000_000,
                  frame.rgb != nil || frame.depth != nil,
                  (frame.rgb?.intrinsics == nil) == (frame.rgb?.rgbToWorld == nil) else { throw ScanError("Invalid frame sequence.") }
            previous = frame.timeUs
            if let depth = frame.depth {
                guard frame.cameraToWorld != nil else { throw ScanError("Depth frame has no camera pose.") }
                let pixels = depth.intrinsics.width * depth.intrinsics.height
                expected[depth.path] = pixels * 2
                if let confidence = depth.confidence { expected[confidence.path] = pixels }
            }
        }
        for path in paths + ["scan.json"] {
            guard path == "scan.json" || path.range(of: #"^f[0-9]{6}\.(jpg|png|d16|c8|stl|obj|ply|usdz)\z"#, options: .regularExpression) != nil else {
                throw ScanError("Invalid scan filename.")
            }
            let url = folder.appendingPathComponent(path)
            if path == "scan.json" {
                let data = try JSONEncoder().encode(manifest)
                guard data.count <= 4 * 1024 * 1024 else { throw ScanError("Too many frame records.") }
                try data.write(to: url, options: .atomic)
            }
            let offset = try file.offset()
            let name = Data(path.utf8)
            // Reserve local header, then backfill sizes. No ZIP64 or data descriptors.
            try file.write(contentsOf: Data(count: 30 + name.count))
            let start = try file.offset()
            var size = 0, crc: uLong = 0, sha = SHA256()
            var compress = ["d16", "c8", "json", "stl"].contains(url.pathExtension)
            let compressor = compress ? try RawDeflater(file: file) : nil
            try read(url) { block in
                size += block.count
                expanded += block.count
                guard size <= maxBytes, expanded <= 2 * maxBytes else { throw ScanError("Scan exceeds the extraction limit.") }
                sha.update(data: block)
                crc = block.withUnsafeBytes { crc32(crc, $0.bindMemory(to: UInt8.self).baseAddress, uInt(block.count)) }
                if let compressor { try compressor.push(block) } else { try file.write(contentsOf: block) }
            }
            try compressor?.push(Data(), finish: true)
            guard size > 0, expected[path] == nil || expected[path] == size else { throw ScanError("Invalid scan payload length.") }
            var stored = Int(try file.offset() - start)
            if compress && (stored >= size || stored * 95 < size) {
                compress = false
                try file.truncate(atOffset: start)
                try file.seek(toOffset: start)
                try read(url) { try file.write(contentsOf: $0) }
                stored = size
            }
            let end = try file.offset()
            guard end <= UInt64(maxBytes) else { throw ScanError("Bundle exceeds 512 MiB. Capture a shorter pass.") }
            var fields = Data()
            for word: UInt16 in [20, 0, compress ? 8 : 0, 0, 33] { fields.le(word) }
            fields.le(UInt32(crc)); fields.le(UInt32(stored)); fields.le(UInt32(size))
            fields.le(UInt16(name.count)); fields.le(UInt16(0))
            var header = Data()
            header.le(UInt32(0x04034b50)); header += fields; header += name
            try file.seek(toOffset: offset)
            try file.write(contentsOf: header)
            try file.seek(toOffset: end)
            directory.le(UInt32(0x02014b50)); directory.le(UInt16(20)); directory += fields
            directory += Data(count: 10)
            directory.le(UInt32(offset)); directory += name
            if path != "scan.json" { manifest.files.append(ScanFile(path: path, bytes: size, sha256: hex(sha.finalize()))) }
        }
        let offset = try file.offset(), count = directory.count
        directory.le(UInt32(0x06054b50)); directory.le(UInt32(0))
        directory.le(UInt16(paths.count + 1)); directory.le(UInt16(paths.count + 1))
        directory.le(UInt32(count)); directory.le(UInt32(offset)); directory.le(UInt16(0))
        guard Int(offset) + directory.count <= maxBytes else { throw ScanError("Bundle exceeds 512 MiB.") }
        try file.write(contentsOf: directory)
        try file.synchronize()
        try file.close()
        if FileManager.default.fileExists(atPath: destination.path) {
            _ = try FileManager.default.replaceItemAt(destination, withItemAt: temp)
        } else {
            try FileManager.default.moveItem(at: temp, to: destination)
        }
        return destination
    }
}

// One stable z_stream address for the entire raw DEFLATE stream.
private final class RawDeflater {
    private let state = UnsafeMutablePointer<z_stream>.allocate(capacity: 1)
    private let file: FileHandle
    private var initialized = false

    init(file: FileHandle) throws {
        self.file = file
        state.initialize(to: z_stream())
        initialized = deflateInit2_(state, 5, Z_DEFLATED, -MAX_WBITS, 8, Z_DEFAULT_STRATEGY,
                                    ZLIB_VERSION, Int32(MemoryLayout<z_stream>.size)) == Z_OK
        if !initialized { throw ScanError("Could not initialize ZIP compression.") }
    }

    deinit {
        if initialized { deflateEnd(state) }
        state.deinitialize(count: 1)
        state.deallocate()
    }

    func push(_ block: Data, finish: Bool = false) throws {
        try block.withUnsafeBytes { raw in
            state.pointee.next_in = UnsafeMutablePointer(mutating: raw.bindMemory(to: UInt8.self).baseAddress)
            state.pointee.avail_in = uInt(block.count)
            repeat {
                var out = Data(count: 65536)
                let code = out.withUnsafeMutableBytes { buffer -> Int32 in
                    state.pointee.next_out = buffer.bindMemory(to: UInt8.self).baseAddress
                    state.pointee.avail_out = uInt(buffer.count)
                    return deflate(state, finish ? Z_FINISH : Z_NO_FLUSH)
                }
                guard code == Z_OK || code == Z_STREAM_END else { throw ScanError("ZIP compression failed.") }
                out.count -= Int(state.pointee.avail_out)
                try file.write(contentsOf: out)
                if code == Z_STREAM_END { break }
            } while finish || state.pointee.avail_in > 0
        }
    }
}

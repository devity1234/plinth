import CryptoKit
import Foundation

struct ScanTarget: Equatable {
    let base: URL
    let token: String
    let invitation: Bool

    init(home: Home) {
        base = home.base
        token = home.token
        invitation = false
    }

    // Only an explicitly supplied credential may be used with a new origin.
    init(web: String, bearer: String? = nil) throws {
        guard var parts = URLComponents(string: web.trimmingCharacters(in: .whitespacesAndNewlines)),
              parts.scheme?.lowercased() == "https", let host = parts.host, !host.isEmpty,
              parts.user == nil, parts.password == nil, parts.query == nil else {
            throw ScanError("Use an HTTPS scan link or a paired computer.")
        }
        if let fragment = parts.fragment {
            guard fragment.range(of: #"^scan=[A-Za-z0-9_-]{43}\z"#, options: .regularExpression) != nil else {
                throw ScanError("Invalid one-time scan link.")
            }
            token = String(fragment.dropFirst(5))
            invitation = true
        } else {
            guard let bearer, !bearer.isEmpty, !bearer.contains(where: { $0.isWhitespace }) else {
                throw ScanError("Supply the phone credential for this HTTPS origin.")
            }
            token = bearer
            invitation = false
        }
        parts.fragment = nil
        parts.path = ""
        guard let origin = parts.url else { throw ScanError("Invalid scan host.") }
        base = origin
    }
}

struct CoachTelemetry: Encodable {
    let seq: Int
    let timeUs: Int64
    let coverage: ScanCoverage
    let tracking: Tracking
    let depthMedianMm, angularSpeedRadS: Double?
    let gravity: ScanPoint?
    let pressurePa, blurFraction: Double?
}

struct ScanProgress: Decodable {
    let id: String
    let designId: String?
    let runId: String
    let seq: Int
    let phase: String
    var percent: Double
    let attempt: Int
    let detail: String
    var event = "progress"
    enum CodingKeys: String, CodingKey { case id, designId, runId, seq, phase, percent, attempt, detail }
}

private final class NoScanRedirect: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

actor ScanTransport {
    struct Receipt: Decodable {
        let id, designId, state: String
        let version: Int
    }
    private struct Created: Decodable {
        struct Capabilities: Decodable { let coach: Bool }
        let id: String
        let maxBytes, chunkBytes: Int
        let capabilities: Capabilities
        let sessionToken: String?
    }
    private struct Create: Encodable {
        let schemaVersion = 1
        let captureId: String
        let device: ScanDevice
        let sensors: [Sensor]
        let mode: ScanMode
        let buildGoal: BuildGoal
        let prompt: String
        let allowCoach: Bool?
    }
    private struct Status: Decodable {
        let nextOffset: Int?
        let receipt: Receipt?
    }
    private struct HTTPFailure: LocalizedError {
        let code: Int
        var errorDescription: String? {
            switch code {
            case 401, 403, 410: return "Scan access expired or was refused. Reconnect or use a fresh link."
            case 413: return "The scan exceeds the server’s size limit."
            case 422: return "The server rejected scan geometry or calibration."
            default: return "Scan server returned HTTP \(code)."
            }
        }
    }
    private let base: URL
    private let invitation: Bool
    private var token: String
    private let client: URLSession
    private var session: Created?
    private var captureId: String?
    private var opening: Task<Created, Error>?
    private var coaching = false
    private var lastCoach = -Double.infinity
    private let chunk = 8 * 1024 * 1024

    init(target: ScanTarget) {
        base = target.base
        token = target.token
        invitation = target.invitation
        let config = URLSessionConfiguration.ephemeral
        config.httpShouldSetCookies = false
        config.urlCache = nil
        config.timeoutIntervalForRequest = 50
        client = URLSession(configuration: config, delegate: NoScanRedirect(), delegateQueue: nil)
    }

    deinit { client.invalidateAndCancel() }

    private func request(_ path: String, method: String = "POST", type: String? = nil) -> URLRequest {
        var req = URLRequest(url: base.appendingPathComponent("api/scans/" + path))
        req.httpMethod = method
        req.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
        if let type { req.setValue(type, forHTTPHeaderField: "Content-Type") }
        return req
    }

    private func checked(_ response: URLResponse, _ allowed: [Int]) throws -> HTTPURLResponse {
        guard let http = response as? HTTPURLResponse, allowed.contains(http.statusCode) else {
            throw HTTPFailure(code: (response as? HTTPURLResponse)?.statusCode ?? 0)
        }
        return http
    }

    func createSession(_ manifest: ScanManifest, allowCoach: Bool) async throws {
        guard captureId == nil || captureId == manifest.captureId else { throw ScanError("This session belongs to a different scan.") }
        if session != nil { return }
        captureId = manifest.captureId
        let body = Create(captureId: manifest.captureId, device: manifest.device, sensors: manifest.sensors,
                          mode: manifest.mode, buildGoal: manifest.buildGoal, prompt: manifest.prompt,
                          allowCoach: invitation ? nil : allowCoach)
        var req = request("session", type: "application/json")
        let data = try JSONEncoder().encode(body)
        guard data.count <= 16384 else { throw ScanError("Shorten the scan prompt.") }
        req.httpBody = data
        let task: Task<Created, Error>
        if let opening { task = opening } else {
            task = Task {
                let (response, http) = try await client.data(for: req)
                _ = try checked(http, [200, 201])
                return try JSONDecoder().decode(Created.self, from: response)
            }
            opening = task
        }
        defer { opening = nil }
        let created = try await task.value
        guard created.id.range(of: #"^[0-9a-f]{32}\z"#, options: .regularExpression) != nil,
              created.chunkBytes == chunk else { throw ScanError("Incompatible scan session.") }
        if let scoped = created.sessionToken, !scoped.isEmpty { token = scoped }
        else if invitation { throw ScanError("The upload link did not issue a session credential.") }
        session = created
    }

    func requestCoach(_ telemetry: CoachTelemetry, snapshot: Data) async throws -> CoachFeedback? {
        let now = ProcessInfo.processInfo.systemUptime
        guard let session, session.capabilities.coach, !coaching, now - lastCoach >= 12 else { return nil }
        lastCoach = now
        coaching = true
        defer { coaching = false }
        let boundary = UUID().uuidString
        var req = request(session.id + "/analyze", type: "multipart/form-data; boundary=" + boundary)
        req.timeoutInterval = 11
        let json = try JSONEncoder().encode(telemetry)
        guard json.count <= 65536 else { return nil }
        var body = Data()
        func line(_ value: String) { body.append(Data((value + "\r\n").utf8)) }
        line("--" + boundary)
        line("Content-Disposition: form-data; name=\"telemetry\"")
        line("Content-Type: application/json\r\n")
        body.append(json)
        line("\r\n--" + boundary)
        line("Content-Disposition: form-data; name=\"snapshot\"; filename=\"view.jpg\"")
        line("Content-Type: image/jpeg\r\n")
        body.append(snapshot)
        line("\r\n--" + boundary + "--")
        guard body.count <= 4 * 1024 * 1024 else { return nil }
        let (data, response) = try await client.upload(for: req, from: body)
        let http = try checked(response, [200])
        if let sequence = http.value(forHTTPHeaderField: "X-Coach-Seq"), Int(sequence) != telemetry.seq { return nil }
        var result = try JSONDecoder().decode(CoachFeedback.self, from: data)
        guard (0...100).contains(result.completeness), (0...100).contains(result.quality),
              result.missingAngles.count <= 32, result.warnings.count <= 32,
              (result.missingAngles + result.warnings).allSatisfy({ $0.count <= 160 }),
              result.coachingTip.count <= 320 else { return nil }
        result.source = http.value(forHTTPHeaderField: "X-Coach-Source") == "hybrid" ? "hybrid" : "local"
        return result
    }

    private func status(_ id: String) async throws -> Status {
        let (data, response) = try await client.data(for: request(id, method: "GET"))
        _ = try checked(response, [200])
        return try JSONDecoder().decode(Status.self, from: data)
    }

    func uploadBundle(_ url: URL, progress: @escaping @Sendable (Double) -> Void) async throws -> Receipt {
        guard let session else { throw ScanError("Start a scan session first.") }
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        let total = Int(try handle.seekToEnd())
        guard total > 0, total <= min(session.maxBytes, ScanBundleWriter.maxBytes) else { throw ScanError("Invalid upload size.") }
        let digest = try ScanBundleWriter.hash(url)
        var offset = 0, failures = 0
        var resume = true
        while true {
            try Task.checkCancellation()
            do {
                if resume {
                    let current = try await status(session.id)
                    if let receipt = current.receipt {
                        guard receipt.id == session.id else { throw ScanError("Mismatched upload receipt.") }
                        progress(100)
                        return receipt
                    }
                    offset = current.nextOffset ?? 0
                    // Replaying the final range recovers a lost commit acknowledgement.
                    if offset == total { offset = ((total - 1) / chunk) * chunk }
                    resume = false
                }
                guard offset >= 0, offset < total, offset % chunk == 0 else { throw ScanError("Invalid upload offset.") }
                progress(100 * Double(offset) / Double(total))
                try handle.seek(toOffset: UInt64(offset))
                let length = min(chunk, total - offset)
                guard let bytes = try handle.read(upToCount: length), bytes.count == length else { throw ScanError("Scan file changed during upload.") }
                var req = request(session.id + "/upload", type: "application/octet-stream")
                req.setValue("bytes \(offset)-\(offset + length - 1)/\(total)", forHTTPHeaderField: "Content-Range")
                req.setValue(digest, forHTTPHeaderField: "X-Bundle-SHA256")
                req.setValue(ScanBundleWriter.hex(SHA256.hash(data: bytes)), forHTTPHeaderField: "X-Chunk-SHA256")
                let (data, response) = try await client.upload(for: req, from: bytes)
                let http = try checked(response, [200, 202])
                if http.statusCode == 202 {
                    let receipt = try JSONDecoder().decode(Receipt.self, from: data)
                    guard receipt.id == session.id, receipt.version == 1 else { throw ScanError("Mismatched upload receipt.") }
                    progress(100)
                    return receipt
                }
                let next = try JSONDecoder().decode(Status.self, from: data)
                guard next.nextOffset == offset + length, offset + length < total else { throw ScanError("Expected a commit receipt.") }
                offset += length
                failures = 0
            } catch {
                let code = (error as? HTTPFailure)?.code ?? 0
                guard failures < 5, error is URLError || [408, 409, 429].contains(code) || code >= 500 else { throw error }
                try await Task.sleep(nanoseconds: UInt64(500_000_000) << failures)
                failures += 1
                resume = true
            }
        }
    }

    func streamProgress(_ receive: @escaping @Sendable (ScanProgress) -> Void) async throws {
        guard let session else { throw ScanError("No active scan session.") }
        var lastID = "", run = "", high = 0.0, sequence = -1, failures = 0
        while !Task.isCancelled {
            var req = request(session.id + "/events", method: "GET")
            req.setValue("text/event-stream", forHTTPHeaderField: "Accept")
            if !lastID.isEmpty { req.setValue(lastID, forHTTPHeaderField: "Last-Event-ID") }
            do {
                let (stream, response) = try await client.bytes(for: req)
                _ = try checked(response, [200])
                // Parse bytes directly. AsyncBytes.lines may elide empty event delimiters.
                var line = Data(), payload = Data(), event = "", identifier = ""
                for try await byte in stream {
                    try Task.checkCancellation()
                    if byte == 13 { continue }
                    if byte != 10 {
                        guard line.count < 65536 else { throw ScanError("Oversized scan event.") }
                        line.append(byte)
                        continue
                    }
                    let text = String(decoding: line, as: UTF8.self)
                    line.removeAll(keepingCapacity: true)
                    if text.isEmpty {
                        defer { payload.removeAll(keepingCapacity: true); event = ""; identifier = "" }
                        guard !payload.isEmpty else { continue }
                        var item = try JSONDecoder().decode(ScanProgress.self, from: payload)
                        guard item.id == session.id else { continue }
                        if !identifier.isEmpty { lastID = identifier }
                        if run != item.runId { run = item.runId; sequence = -1; high = 0 }
                        guard item.seq > sequence || event == "reset" else { continue }
                        sequence = item.seq
                        item.event = event.isEmpty ? "progress" : event
                        high = max(high, min(100, item.percent))
                        item.percent = high
                        receive(item)
                        failures = 0
                        if ["done", "review", "failed", "cancelled"].contains(item.event) || item.percent == 100 { return }
                    } else if let colon = text.firstIndex(of: ":") {
                        let key = text[..<colon]
                        var value = text[text.index(after: colon)...]
                        if value.first == " " { value = value.dropFirst() }
                        switch key {
                        case "event": event = String(value)
                        case "id": identifier = String(value)
                        case "data":
                            guard payload.count + value.utf8.count <= 65536 else { throw ScanError("Oversized progress record.") }
                            payload.append(contentsOf: value.utf8)
                            payload.append(10)
                        default: break
                        }
                    }
                }
            } catch {
                if !(error is URLError) && ((error as? HTTPFailure)?.code ?? 0) < 500 { throw error }
            }
            guard failures < 6 else { throw ScanError("Lost the scan progress stream. The upload is saved.") }
            try await Task.sleep(nanoseconds: UInt64(500_000_000) << failures)
            failures += 1
        }
    }
}

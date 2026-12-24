import Foundation
import Security

/// Where Plinth runs and the key to it.
struct Home: Hashable {
    let base: URL
    let token: String
}

/// The paired computers. Any of them that is on does the work with its own subscriptions. Each can have
/// several addresses: one at home and one on a private network such as Tailscale. Whichever answers first is used.
@MainActor
final class Computer: ObservableObject {
    @Published private(set) var home: Home?
    @Published private(set) var looking = false
    @Published var problem: String?

    struct Pairing: Codable {
        var addresses: [String]
        var token: String
    }
    private var pairings: [Pairing] = Computer.saved()
    /// The person wants to pair one more, so the pairing page shows although others are known.
    @Published var adding = false
    var isPaired: Bool { !pairings.isEmpty && !adding }
    var knowsOthers: Bool { !pairings.isEmpty }

    init() {
        #if targetEnvironment(simulator)
        // The release test has no camera to scan with. This does not exist in the app for real phones.
        if let link = ProcessInfo.processInfo.environment["PLINTH_PAIR"] {
            pair(link)
            return
        }
        #endif
        if !pairings.isEmpty { Task { await find() } }
    }

    /// Earlier versions kept a single computer.
    private static func saved() -> [Pairing] {
        guard let data = Vault.read() else { return [] }
        let decoder = JSONDecoder()
        return (try? decoder.decode([Pairing].self, from: data)) ?? (try? decoder.decode(Pairing.self, from: data)).map { [$0] } ?? []
    }

    /// Takes the link behind the code on the computer: http://192.168.1.20:7337/#pair=KEY&also=100.64.0.3
    func pair(_ link: String) {
        let text = link.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = URL(string: text), let host = url.host, let fragment = url.fragment else {
            problem = "That is not a Plinth pairing link."
            return
        }
        var parts = URLComponents()
        parts.query = fragment
        let values = Dictionary((parts.queryItems ?? []).map { ($0.name, $0.value ?? "") }, uniquingKeysWith: { first, _ in first })
        guard let token = values["pair"], !token.isEmpty else {
            problem = "That is not a Plinth pairing link."
            return
        }
        let port = url.port ?? 7337
        let hosts = [host] + (values["also"] ?? "").split(separator: ",").map(String.init)
        let made = Pairing(addresses: hosts.map { "http://\($0):\(port)" }, token: token)
        // The key is the computer: scanning the same one again only updates its addresses.
        pairings.removeAll { $0.token == token }
        pairings.insert(made, at: 0)
        if let data = try? JSONEncoder().encode(pairings) { Vault.write(data) }
        adding = false
        home = nil
        Task { await find(first: made) }
    }

    func forget() {
        Vault.write(nil)
        pairings = []
        adding = false
        home = nil
        problem = nil
    }

    /// Asks every address of every computer at the same time and takes the first that knows its key.
    /// The computer in use, or the one just paired, is asked before the others.
    /// With `leave`, the page is closed when no address answers.
    @discardableResult
    func find(leave: Bool = false, first: Pairing? = nil) async -> Bool {
        guard !pairings.isEmpty, !looking else { return home != nil }
        looking = true
        problem = nil
        defer { looking = false }
        // The first tries can fail while iOS asks whether Plinth may use the local network.
        for attempt in 0..<(home == nil ? 4 : 1) {
            if attempt > 0 { try? await Task.sleep(nanoseconds: 2_000_000_000) }
            if let now = first ?? pairings.first(where: { $0.token == home?.token }), pairings.count > 1, await tryAll([now], wait: 2) { return true }
            if await tryAll(pairings) { return true }
        }
        if leave { home = nil }
        return false
    }

    private func tryAll(_ list: [Pairing], wait: TimeInterval = 5) async -> Bool {
        let found = await withTaskGroup(of: (Home?, Bool).self) { group -> (Home?, Bool) in
            for pairing in list {
                for address in pairing.addresses {
                    group.addTask { await Computer.knock(address, pairing.token, wait) }
                }
            }
            var refused = false
            for await (found, no) in group {
                if let found {
                    group.cancelAll()
                    return (found, false)
                }
                refused = refused || no
            }
            return (nil, refused)
        }
        if let now = found.0 {
            if home != now { home = now }
            problem = nil
            return true
        } else if found.1 {
            problem = "Your computer no longer knows this phone. Scan its code again."
        } else {
            problem = "\(pairings.count > 1 ? "None of your computers answers" : "Your computer does not answer"). Check that Plinth is open there and that both are on the same network, or that Tailscale is on when you are away."
        }
        return false
    }

    /// The computer if this address works, and whether the computer was there but refused the key.
    private nonisolated static func knock(_ address: String, _ token: String, _ wait: TimeInterval) async -> (Home?, Bool) {
        guard let base = URL(string: address) else { return (nil, false) }
        var request = URLRequest(url: base.appendingPathComponent("api/pairing"), timeoutInterval: wait)
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        guard let (_, response) = try? await URLSession.shared.data(for: request), let http = response as? HTTPURLResponse else { return (nil, false) }
        return http.statusCode == 200 ? (Home(base: base, token: token), false) : (nil, http.statusCode == 401)
    }
}

/// The key can start prints, so it lives in the keychain and never leaves this device.
private enum Vault {
    private static let item: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "studio.plinth",
        kSecAttrAccount as String: "computer",
    ]

    static func read() -> Data? {
        var query = item
        query[kSecReturnData as String] = true
        var out: CFTypeRef?
        return SecItemCopyMatching(query as CFDictionary, &out) == errSecSuccess ? out as? Data : nil
    }

    static func write(_ data: Data?) {
        SecItemDelete(item as CFDictionary)
        guard let data else { return }
        var new = item
        new[kSecValueData as String] = data
        new[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        SecItemAdd(new as CFDictionary, nil)
    }
}

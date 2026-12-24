import Foundation
import Security

/// Where Plinth runs and the key to it.
struct Home: Hashable {
    let base: URL
    let token: String
}

/// The paired computer. It can have several addresses: one at home and one on a private
/// network such as Tailscale. Whichever answers first is used.
@MainActor
final class Computer: ObservableObject {
    @Published private(set) var home: Home?
    @Published private(set) var looking = false
    @Published var problem: String?

    private struct Pairing: Codable {
        var addresses: [String]
        var token: String
    }
    private var pairing: Pairing? = Vault.read().flatMap { try? JSONDecoder().decode(Pairing.self, from: $0) }
    var isPaired: Bool { pairing != nil }

    init() {
        if pairing != nil { Task { await find() } }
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
        pairing = made
        if let data = try? JSONEncoder().encode(made) { Vault.write(data) }
        home = nil
        Task { await find() }
    }

    func forget() {
        Vault.write(nil)
        pairing = nil
        home = nil
        problem = nil
    }

    /// Asks every address at the same time and takes the first that knows the key.
    /// With `leave`, the page is closed when no address answers.
    @discardableResult
    func find(leave: Bool = false) async -> Bool {
        guard let pairing, !looking else { return home != nil }
        looking = true
        problem = nil
        defer { looking = false }
        // The first tries can fail while iOS asks whether Plinth may use the local network.
        for attempt in 0..<(home == nil ? 4 : 1) {
            if attempt > 0 { try? await Task.sleep(nanoseconds: 2_000_000_000) }
            if await tryAll(pairing) { return true }
        }
        if leave { home = nil }
        return false
    }

    private func tryAll(_ pairing: Pairing) async -> Bool {
        let token = pairing.token
        let found = await withTaskGroup(of: (URL?, Bool).self) { group -> (URL?, Bool) in
            for address in pairing.addresses {
                group.addTask { await Computer.knock(address, token) }
            }
            var refused = false
            for await (url, no) in group {
                if let url {
                    group.cancelAll()
                    return (url, false)
                }
                refused = refused || no
            }
            return (nil, refused)
        }
        if let base = found.0 {
            let now = Home(base: base, token: token)
            if home != now { home = now }
            problem = nil
            return true
        } else if found.1 {
            problem = "Your computer no longer knows this phone. Scan its code again."
        } else {
            problem = "Your computer does not answer. Check that Plinth is open there and that both are on the same network, or that Tailscale is on when you are away."
        }
        return false
    }

    /// The address if it works, and whether the computer was there but refused the key.
    private nonisolated static func knock(_ address: String, _ token: String) async -> (URL?, Bool) {
        guard let base = URL(string: address) else { return (nil, false) }
        var request = URLRequest(url: base.appendingPathComponent("api/pairing"), timeoutInterval: 5)
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        guard let (_, response) = try? await URLSession.shared.data(for: request), let http = response as? HTTPURLResponse else { return (nil, false) }
        return http.statusCode == 200 ? (base, false) : (nil, http.statusCode == 401)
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

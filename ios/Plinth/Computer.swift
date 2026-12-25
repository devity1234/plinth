import Foundation
import Security

/// Where Plinth runs and the key to it.
struct Home: Hashable {
    let base: URL
    let token: String

    /// Whether an address is Plinth itself. Only that may use the key.
    func owns(_ url: URL?) -> Bool {
        url?.scheme == base.scheme && url?.host == base.host && url?.port == base.port
    }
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
    @Published var adding = false {
        // The old computer must not take over the page while someone types the link of a new one.
        didSet { if adding, !oldValue { search?.cancel(); turn += 1; looking = false; problem = nil } }
    }
    var isPaired: Bool { !pairings.isEmpty && !adding }
    var knowsOthers: Bool { !pairings.isEmpty }

    /// Goes up every time a computer answers, also when it is the same one as before.
    @Published private(set) var answers = 0
    private var search: Task<Void, Never>?
    private var turn = 0

    init() {
        #if targetEnvironment(simulator)
        // The release test has no camera to scan with. This does not exist in the app for real phones.
        if let link = ProcessInfo.processInfo.environment["PLINTH_PAIR"] {
            pair(link)
            return
        }
        #endif
        find()
    }

    /// Earlier versions kept a single computer.
    private static func saved() -> [Pairing] {
        guard let data = Vault.read() else { return [] }
        let decoder = JSONDecoder()
        return (try? decoder.decode([Pairing].self, from: data)) ?? (try? decoder.decode(Pairing.self, from: data)).map { [$0] } ?? []
    }

    /// Reads the link behind the code on the computer: http://192.168.1.20:7337/#pair=KEY&also=100.64.0.3
    private static func read(_ link: String) -> Pairing? {
        guard let url = URL(string: link.trimmingCharacters(in: .whitespacesAndNewlines)), let host = url.host, let fragment = url.fragment else { return nil }
        var parts = URLComponents()
        parts.query = fragment
        let values = Dictionary((parts.queryItems ?? []).map { ($0.name, $0.value ?? "") }, uniquingKeysWith: { first, _ in first })
        guard let token = values["pair"], !token.isEmpty else { return nil }
        let scheme = url.scheme?.lowercased() == "https" ? "https" : "http"
        let port = url.port.map { ":\($0)" } ?? (scheme == "http" ? ":7337" : "")
        let hosts = [host] + (values["also"] ?? "").split(separator: ",").map(String.init)
        return Pairing(addresses: hosts.map { "\(scheme)://\($0)\(port)" }, token: token)
    }

    func pair(_ link: String) {
        guard let made = Self.read(link) else {
            problem = "That is not a Plinth pairing link."
            return
        }
        search?.cancel()
        turn += 1
        let mine = turn
        looking = true
        problem = nil
        search = Task {
            // Only a computer that answered is kept, so a typo or an old code leaves nothing behind.
            // The first tries can fail because iOS is still asking whether Plinth may use the local network.
            var said = Said.nothing
            for attempt in 0..<8 where said == .nothing && !Task.isCancelled {
                if attempt > 0 { try? await Task.sleep(nanoseconds: 2_000_000_000) }
                said = await tryAll([made]) {
                    // The key is the computer: scanning the same one again only updates its addresses.
                    self.pairings.removeAll { $0.token == made.token }
                    self.pairings.insert(made, at: 0)
                    self.adding = false
                    self.save()
                }
            }
            guard mine == turn else { return }
            looking = false
            if case .refused = said { problem = "That code is no longer valid. Scan the one Plinth shows now." }
        }
    }

    func forget() {
        search?.cancel()
        looking = false
        pairings = []
        save()
        adding = false
        home = nil
        problem = nil
    }

    private func save() {
        Vault.write(pairings.isEmpty ? nil : try? JSONEncoder().encode(pairings))
    }

    /// A computer gets new addresses over time. It says them whenever it answers, so the code need not be scanned again.
    private func learn(_ link: String, _ token: String) {
        guard let now = Self.read(link), let i = pairings.firstIndex(where: { $0.token == token }) else { return }
        let all = Array((now.addresses + pairings[i].addresses.filter { !now.addresses.contains($0) }).prefix(8))
        guard all != pairings[i].addresses else { return }
        pairings[i].addresses = all
        save()
    }

    /// Asks every address of every computer at the same time and takes the first that knows its key.
    /// The computer in use, or the one just paired, is asked before the others.
    /// With `leave`, the page is closed when no address answers. Asking again starts over.
    func find(first: Pairing? = nil, leave: Bool = false) {
        guard !pairings.isEmpty, !adding else { return }
        search?.cancel()
        turn += 1
        let mine = turn
        looking = true
        problem = nil
        search = Task {
            await ask(first, leave)
            if mine == turn { looking = false }
        }
    }

    private func ask(_ first: Pairing?, _ leave: Bool) async {
        // iOS asks once whether Plinth may use the local network. Until that is answered every try fails, so it keeps trying.
        for attempt in 0..<15 {
            if attempt > 0 { try? await Task.sleep(nanoseconds: 2_000_000_000) }
            var said = Said.nothing
            if let now = first ?? pairings.first(where: { $0.token == home?.token }), pairings.count > 1 { said = await tryAll([now], wait: 2) }
            if said != .yes, !Task.isCancelled { said = await tryAll(pairings) }
            if Task.isCancelled || said == .yes { return }
            // Asking again does not change its mind, and the page would only show errors.
            if case .refused(let token) = said, pairings.count == 1 || token == home?.token {
                home = nil
                return
            }
        }
        if leave { home = nil }
    }

    private enum Said: Equatable { case yes, refused(token: String), nothing }

    /// `keep` runs before the answer is used, for a computer that is not saved yet.
    private func tryAll(_ list: [Pairing], wait: TimeInterval = 5, keep: (() -> Void)? = nil) async -> Said {
        let (found, link, refused) = await withTaskGroup(of: (Home?, String?, String?).self) { group -> (Home?, String?, String?) in
            for pairing in list {
                for address in pairing.addresses {
                    group.addTask { await Computer.knock(address, pairing.token, wait) }
                }
            }
            var refused: String?
            for await (found, link, no) in group {
                if let found {
                    group.cancelAll()
                    return (found, link, nil)
                }
                refused = refused ?? no
            }
            return (nil, nil, refused)
        }
        if Task.isCancelled { return .nothing }
        if let found {
            keep?()
            if let link { learn(link, found.token) }
            problem = nil
            answers += 1
            if home != found { home = found }
            return .yes
        }
        problem = refused != nil
            ? "Your computer no longer knows this phone. Scan its code again."
            : "\(list.count > 1 ? "None of your computers answers" : "Your computer does not answer"). Check that Plinth is open there and that both are on the same network, or that Tailscale is on when you are away. In the Settings app, Plinth also needs \u{201C}Local Network\u{201D} switched on."
        return refused.map { .refused(token: $0) } ?? .nothing
    }

    /// The computer if this address works, its newest pairing link, and the key if it was there but refused that.
    private nonisolated static func knock(_ address: String, _ token: String, _ wait: TimeInterval) async -> (Home?, String?, String?) {
        guard let base = URL(string: address) else { return (nil, nil, nil) }
        var request = URLRequest(url: base.appendingPathComponent("api/pairing"), timeoutInterval: wait)
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        guard let (data, response) = try? await URLSession.shared.data(for: request), let http = response as? HTTPURLResponse else { return (nil, nil, nil) }
        // On someone else's network the same address can be a router with a page of its own.
        let said = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
        if http.statusCode == 200, let link = said?["url"] as? String { return (Home(base: base, token: token), link, nil) }
        return (nil, nil, http.statusCode == 401 && said?["error"] != nil ? token : nil)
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
        guard let data else {
            SecItemDelete(item as CFDictionary)
            return
        }
        if SecItemUpdate(item as CFDictionary, [kSecValueData as String: data] as CFDictionary) == errSecSuccess { return }
        var new = item
        new[kSecValueData as String] = data
        new[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        SecItemAdd(new as CFDictionary, nil)
    }
}

import SwiftUI
import WebKit

/// A browser for model sites. The person signs in there as always; when they press the site's own
/// print or download button, the model goes to Plinth.
struct SiteBrowser: View {
    private let start: URL
    @StateObject private var model: SiteModel
    @Environment(\.dismiss) private var dismiss

    init(home: Home, start: URL, done: @escaping (Bridge.Caught) -> Void) {
        self.start = start
        _model = StateObject(wrappedValue: SiteModel(home: home, done: done))
    }

    var body: some View {
        NavigationStack {
            SitePage(start: start, model: model)
                .ignoresSafeArea(edges: .bottom)
                .navigationTitle(model.host)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } }
                    ToolbarItemGroup(placement: .primaryAction) {
                        Button { model.web?.goBack() } label: { Image(systemName: "chevron.left") }
                            .disabled(!model.canGoBack)
                            .accessibilityLabel("Back")
                    }
                }
                .overlay(alignment: .bottom) {
                    if model.busy {
                        Label("Bringing it to Plinth", systemImage: "arrow.down.circle")
                            .padding(.horizontal, 18).padding(.vertical, 12)
                            .background(.regularMaterial, in: Capsule())
                            .padding(.bottom, 28)
                    }
                }
                .alert("That did not work", isPresented: Binding(get: { model.problem != nil }, set: { if !$0 { model.problem = nil } })) {
                    Button("OK", role: .cancel) {}
                } message: { Text(model.problem ?? "") }
        }
    }
}

@MainActor
final class SiteModel: NSObject, ObservableObject {
    @Published var host = ""
    @Published var canGoBack = false
    @Published var busy = false
    @Published var problem: String?
    weak var web: WKWebView?
    private let home: Home
    private let done: (Bridge.Caught) -> Void
    private var files: [ObjectIdentifier: URL] = [:]
    private var watches: [NSKeyValueObservation] = []

    init(home: Home, done: @escaping (Bridge.Caught) -> Void) {
        self.home = home
        self.done = done
    }

    func watch(_ web: WKWebView) {
        self.web = web
        watches = [
            web.observe(\.canGoBack) { [weak self] web, _ in Task { @MainActor in self?.canGoBack = web.canGoBack } },
            web.observe(\.url) { [weak self] web, _ in Task { @MainActor in self?.host = web.url?.host ?? "" } },
        ]
    }

    private var here: String { web?.url?.absoluteString ?? "" }

    private static let slicers: Set<String> = ["bambustudio", "bambustudioopen", "orcaslicer", "snapmaker-orca", "snapmakerorca", "prusaslicer", "crealityprintlink", "cura", "elegooslicer"]

    /// The page script turns most slicer links into plinth://open?file=...&page=...
    func take(_ url: URL) -> Bool {
        let scheme = url.scheme?.lowercased() ?? ""
        if Self.slicers.contains(scheme) {
            // It could not catch this one. The computer can read it as it is.
            done(.link(file: url.absoluteString, page: here))
            return true
        }
        guard scheme == "plinth", let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems,
              let file = items.first(where: { $0.name == "file" })?.value else { return false }
        done(.link(file: file, page: items.first(where: { $0.name == "page" })?.value ?? here))
        return true
    }

    /// Sends a downloaded file to the computer.
    private func send(_ file: URL, from page: String) async {
        busy = true
        defer {
            busy = false
            Downloads.drop(file)
        }
        do {
            let edge = "plinth-\(UUID().uuidString)"
            let body = try await Task.detached { try Self.form(file, page: page, edge: edge) }.value
            var request = URLRequest(url: home.base.appendingPathComponent("api/import"), timeoutInterval: 300)
            request.httpMethod = "POST"
            request.setValue("Bearer \(home.token)", forHTTPHeaderField: "Authorization")
            request.setValue("multipart/form-data; boundary=\(edge)", forHTTPHeaderField: "Content-Type")
            let (data, _) = try await URLSession.shared.upload(for: request, fromFile: body)
            let answer = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
            if let ids = answer?["ids"] as? [String], !ids.isEmpty {
                done(.designs(ids))
            } else {
                problem = answer?["error"] as? String ?? "Plinth could not use that file."
            }
        } catch {
            problem = "The file did not reach your computer. \(error.localizedDescription)"
        }
    }

    /// The form as a file next to the model, copied in pieces: models can be larger than the memory a phone gives an app.
    private nonisolated static func form(_ file: URL, page: String, edge: String) throws -> URL {
        let made = file.deletingLastPathComponent().appendingPathComponent("\(edge).form")
        FileManager.default.createFile(atPath: made.path, contents: nil)
        let out = try FileHandle(forWritingTo: made), model = try FileHandle(forReadingFrom: file)
        defer {
            try? out.close()
            try? model.close()
        }
        func write(_ text: String) throws { try out.write(contentsOf: Data(text.utf8)) }
        try write("--\(edge)\r\nContent-Disposition: form-data; name=\"page\"\r\n\r\n\(page)\r\n")
        try write("--\(edge)\r\nContent-Disposition: form-data; name=\"file\"; filename=\"\(file.lastPathComponent)\"\r\n\r\n")
        while let piece = try model.read(upToCount: 1 << 20), !piece.isEmpty { try out.write(contentsOf: piece) }
        try write("\r\n--\(edge)--\r\n")
        return made
    }
}

extension SiteModel: WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate {
    func webView(_ web: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        if let url = action.request.url, take(url) { return .cancel }
        if action.shouldPerformDownload { return .download }
        return ["http", "https", "about", "blob", "data"].contains(action.request.url?.scheme?.lowercased() ?? "") ? .allow : .cancel
    }

    func webView(_ web: WKWebView, decidePolicyFor response: WKNavigationResponse) async -> WKNavigationResponsePolicy {
        let head = (response.response as? HTTPURLResponse)?.value(forHTTPHeaderField: "Content-Disposition")?.lowercased() ?? ""
        return head.hasPrefix("attachment") || !response.canShowMIMEType ? .download : .allow
    }

    func webView(_ web: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) { download.delegate = self }
    func webView(_ web: WKWebView, navigationResponse: WKNavigationResponse, didBecome download: WKDownload) { download.delegate = self }

    // Everything stays in this one page, also links that ask for a new tab.
    func webView(_ web: WKWebView, createWebViewWith config: WKWebViewConfiguration, for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        if let url = action.request.url, !take(url) { web.load(action.request) }
        return nil
    }

    func download(_ download: WKDownload, decideDestinationUsing response: URLResponse, suggestedFilename name: String) async -> URL? {
        // A second press while the first file is on its way would bring the model twice.
        guard !busy else { return nil }
        let file = Downloads.place(name)
        files[ObjectIdentifier(download)] = file
        busy = true
        return file
    }

    func downloadDidFinish(_ download: WKDownload) {
        guard let file = files.removeValue(forKey: ObjectIdentifier(download)) else { return }
        let page = here
        Task { await send(file, from: page) }
    }

    func download(_ download: WKDownload, didFailWithError error: Error, resumeData: Data?) {
        guard let file = files.removeValue(forKey: ObjectIdentifier(download)) else { return }
        Downloads.drop(file)
        busy = false
        problem = error.localizedDescription
    }
}

private struct SitePage: UIViewRepresentable {
    let start: URL
    let model: SiteModel

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        if let file = Bundle.main.url(forResource: "catch", withExtension: "js"), let script = try? String(contentsOf: file, encoding: .utf8) {
            config.userContentController.addUserScript(WKUserScript(source: script, injectionTime: .atDocumentStart, forMainFrameOnly: false))
        }
        // The phone versions of these sites offer their own apps instead of the file.
        config.defaultWebpagePreferences.preferredContentMode = .desktop
        let web = WKWebView(frame: .zero, configuration: config)
        web.navigationDelegate = model
        web.uiDelegate = model
        web.allowsBackForwardNavigationGestures = true
        model.watch(web)
        web.load(URLRequest(url: start))
        return web
    }

    func updateUIView(_ web: WKWebView, context: Context) {}
}

import SwiftUI
import WebKit

/// Plinth itself. The page comes from the computer, so phone and computer always match.
struct HomeView: View {
    let home: Home
    @ObservedObject var computer: Computer
    @ObservedObject var scanner: ScanCoordinator
    @StateObject private var bridge = Bridge()

    var body: some View {
        PlinthPage(home: home, bridge: bridge, computer: computer, scanner: scanner)
            // Not the keyboard: the page makes room for that.
            .ignoresSafeArea(.container)
            .background(Color("Background").ignoresSafeArea())
            .onAppear { deliverScan() }
            .onChange(of: scanner.landedDesignId) { _ in deliverScan() }
            .fullScreenCover(item: $bridge.site) { site in
                SiteBrowser(home: home, start: site.url) { bridge.landed($0) }
            }
            .onChange(of: computer.answers) { _ in
                guard bridge.failed else { return }
                bridge.failed = false
                bridge.page?.load(URLRequest(url: home.base))
            }
            .preferredColorScheme(bridge.theme)
            .alert("That did not work", isPresented: Binding(get: { bridge.problem != nil }, set: { if !$0 { bridge.problem = nil } })) {
                Button("OK", role: .cancel) {}
            } message: { Text(bridge.problem ?? "") }
    }

    private func deliverScan() {
        guard let designId = scanner.landedDesignId, scanner.canLand(in: home) else { return }
        bridge.landed(.designs([designId]))
        scanner.landedDesignId = nil
        scanner.isPresented = false
    }
}

/// What the page and the app say to each other.
@MainActor
final class Bridge: ObservableObject {
    struct Site: Identifiable {
        let id = UUID()
        let url: URL
    }
    enum Caught {
        case link(file: String, page: String)
        case designs([String])
    }
    @Published var site: Site?
    @Published var problem: String?
    /// What was picked in Plinth's settings. Nil follows the phone.
    @Published var theme: ColorScheme?
    weak var page: WKWebView?
    /// The page did not load. It is asked for again as soon as the computer answers.
    var failed = false
    /// iOS may have closed the page while the model site was open, so what was caught waits until it is back.
    var ready = false { didSet { deliver() } }
    private var caught: Caught?

    func landed(_ what: Caught) {
        site = nil
        caught = what
        deliver()
    }

    private func deliver() {
        guard ready, let what = caught else { return }
        caught = nil
        switch what {
        case .link(let file, let from):
            call("plinthCaught", [file, from])
        case .designs(let ids):
            call("plinthLanded", [ids])
        }
    }

    /// Not callAsyncJavaScript(in:in:): that needs a library many iPhones don't have, and the app then closes while it starts.
    private func call(_ name: String, _ given: [Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: given), let list = String(data: data, encoding: .utf8) else { return }
        page?.evaluateJavaScript("void \(name)(...\(list))", completionHandler: nil)
    }
}

private struct PlinthPage: UIViewRepresentable {
    let home: Home
    let bridge: Bridge
    let computer: Computer
    let scanner: ScanCoordinator

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> WKWebView {
        let given = ["base": home.base.absoluteString, "token": home.token, "shell": "ios"]
        let json = (try? JSONSerialization.data(withJSONObject: given)).flatMap { String(data: $0, encoding: .utf8) } ?? "null"
        let config = WKWebViewConfiguration()
        config.userContentController.addUserScript(WKUserScript(source: "{ const home = \(json); if (location.origin === home.base) window.__PLINTH__ = home; }", injectionTime: .atDocumentStart, forMainFrameOnly: true))
        config.userContentController.add(context.coordinator, name: "plinth")
        let web = WKWebView(frame: .zero, configuration: config)
        web.navigationDelegate = context.coordinator
        web.uiDelegate = context.coordinator
        web.isOpaque = false
        web.backgroundColor = .clear
        web.scrollView.bounces = false
        web.scrollView.contentInsetAdjustmentBehavior = .never
        web.load(URLRequest(url: home.base))
        bridge.page = web
        return web
    }

    func updateUIView(_ web: WKWebView, context: Context) {}

    static func dismantleUIView(_ web: WKWebView, coordinator: Coordinator) {
        web.configuration.userContentController.removeScriptMessageHandler(forName: "plinth")
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler {
        let view: PlinthPage
        private var files: [ObjectIdentifier: URL] = [:]
        init(_ view: PlinthPage) { self.view = view }

        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            let from = message.frameInfo.securityOrigin, base = view.home.base
            guard message.frameInfo.isMainFrame, from.protocol == base.scheme, from.host == base.host, from.port == (base.port ?? 0),
                  let body = message.body as? [String: Any] else { return }
            if body["scan"] as? Bool == true {
                view.scanner.isPresented = true
            } else if let text = body["browse"] as? String, let url = URL(string: text), url.scheme == "https" {
                view.bridge.site = Bridge.Site(url: url)
            } else if body["add"] != nil {
                view.computer.adding = true
            } else if body["lost"] != nil {
                // This computer went to sleep; another one may be on.
                view.computer.find()
            } else if let theme = body["theme"] as? String {
                view.bridge.theme = theme == "dark" ? .dark : theme == "light" ? .light : nil
            }
        }

        // Links to websites open in Safari; only Plinth itself stays in here.
        func webView(_ web: WKWebView, createWebViewWith config: WKWebViewConfiguration, for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
            if let url = action.request.url, outside(url) { UIApplication.shared.open(url) }
            return nil
        }

        private func outside(_ url: URL) -> Bool { ["http", "https"].contains(url.scheme?.lowercased() ?? "") }

        func webView(_ web: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            let url = action.request.url
            let own = view.home.owns(url)
            if action.shouldPerformDownload { return own ? .download : .cancel }
            if own || url?.scheme == "about" || url?.scheme == "blob" { return .allow }
            if let url, action.navigationType == .linkActivated, outside(url) { _ = await UIApplication.shared.open(url) }
            return .cancel
        }

        func webView(_ web: WKWebView, decidePolicyFor response: WKNavigationResponse) async -> WKNavigationResponsePolicy {
            let head = (response.response as? HTTPURLResponse)?.value(forHTTPHeaderField: "Content-Disposition")?.lowercased() ?? ""
            return head.hasPrefix("attachment") || !response.canShowMIMEType ? .download : .allow
        }

        func webView(_ web: WKWebView, didFinish navigation: WKNavigation!) { view.bridge.ready = true }

        func webView(_ web: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            // 102 means it became a download and -999 that something newer took its place. Both are fine.
            guard ![102, NSURLErrorCancelled].contains((error as NSError).code) else { return }
            view.bridge.failed = true
            Task {
                try? await Task.sleep(nanoseconds: 1_000_000_000)
                view.computer.find(leave: true)
            }
        }

        // iOS closes the page's process when memory runs short.
        func webViewWebContentProcessDidTerminate(_ web: WKWebView) {
            view.bridge.ready = false
            web.load(URLRequest(url: view.home.base))
        }

        func webView(_ web: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) { download.delegate = self }
        func webView(_ web: WKWebView, navigationResponse: WKNavigationResponse, didBecome download: WKDownload) { download.delegate = self }
    }
}

/// Saved models and printer files go to the share sheet.
extension PlinthPage.Coordinator: WKDownloadDelegate {
    func download(_ download: WKDownload, decideDestinationUsing response: URLResponse, suggestedFilename name: String) async -> URL? {
        let file = Downloads.place(name)
        files[ObjectIdentifier(download)] = file
        return file
    }

    func downloadDidFinish(_ download: WKDownload) {
        guard let file = files.removeValue(forKey: ObjectIdentifier(download)), let web = view.bridge.page, var top = web.window?.rootViewController else { return }
        while let over = top.presentedViewController, !over.isBeingDismissed { top = over }
        let sheet = UIActivityViewController(activityItems: [file], applicationActivities: nil)
        sheet.popoverPresentationController?.sourceView = web
        sheet.popoverPresentationController?.sourceRect = CGRect(x: web.bounds.midX, y: web.bounds.midY, width: 1, height: 1)
        sheet.completionWithItemsHandler = { _, _, _, _ in Downloads.drop(file) }
        top.present(sheet, animated: true)
    }

    func download(_ download: WKDownload, didFailWithError error: Error, resumeData: Data?) {
        if let file = files.removeValue(forKey: ObjectIdentifier(download)) { Downloads.drop(file) }
        view.bridge.problem = "The file could not be saved. \(error.localizedDescription)"
    }
}

enum Downloads {
    /// A folder of its own for every file, so two with the same name never meet.
    static func place(_ name: String) -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let plain = (name as NSString).lastPathComponent.components(separatedBy: CharacterSet(charactersIn: "\"\\/:").union(.controlCharacters)).joined()
        return folder.appendingPathComponent(plain.isEmpty || plain.hasPrefix(".") ? "model\(plain)" : plain)
    }

    static func drop(_ file: URL) {
        try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
    }
}

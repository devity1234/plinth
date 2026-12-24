import SwiftUI
import WebKit

/// Plinth itself. The page comes from the computer, so phone and computer always match.
struct HomeView: View {
    let home: Home
    @ObservedObject var computer: Computer
    @StateObject private var bridge = Bridge()
    @Environment(\.scenePhase) private var phase

    var body: some View {
        PlinthPage(home: home, bridge: bridge, computer: computer, lost: {
            Task {
                try? await Task.sleep(nanoseconds: 1_000_000_000)
                if await computer.find(leave: true) { bridge.page?.load(URLRequest(url: home.base)) }
            }
        })
            .ignoresSafeArea()
            .background(Color("Background").ignoresSafeArea())
            .fullScreenCover(item: $bridge.site) { site in
                SiteBrowser(home: home, start: site.url) { bridge.landed($0) }
            }
            .onChange(of: phase) { now in
                // At home and on the road the computer has different addresses.
                if now == .active { Task { await computer.find() } }
            }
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
    weak var page: WKWebView?

    func landed(_ what: Caught) {
        site = nil
        switch what {
        case .link(let file, let from):
            page?.callAsyncJavaScript("plinthCaught(file, from)", arguments: ["file": file, "from": from], in: nil, in: .page)
        case .designs(let ids):
            page?.callAsyncJavaScript("plinthLanded(ids)", arguments: ["ids": ids], in: nil, in: .page)
        }
    }
}

private struct PlinthPage: UIViewRepresentable {
    let home: Home
    let bridge: Bridge
    let computer: Computer
    let lost: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> WKWebView {
        let given = ["base": home.base.absoluteString, "token": home.token, "shell": "ios"]
        let json = (try? JSONSerialization.data(withJSONObject: given)).flatMap { String(data: $0, encoding: .utf8) } ?? "null"
        let config = WKWebViewConfiguration()
        config.userContentController.addUserScript(WKUserScript(source: "window.__PLINTH__ = \(json);", injectionTime: .atDocumentStart, forMainFrameOnly: true))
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
            guard let body = message.body as? [String: Any] else { return }
            if let text = body["browse"] as? String, let url = URL(string: text), url.scheme == "https" {
                view.bridge.site = Bridge.Site(url: url)
            } else if body["add"] != nil {
                view.computer.adding = true
            } else if body["lost"] != nil {
                // This computer went to sleep; another one may be on.
                Task { await view.computer.find() }
            }
        }

        // Links to websites open in Safari; only Plinth itself stays in here.
        func webView(_ web: WKWebView, createWebViewWith config: WKWebViewConfiguration, for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
            if let url = action.request.url { UIApplication.shared.open(url) }
            return nil
        }

        func webView(_ web: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            let url = action.request.url
            let own = url?.host == view.home.base.host && url?.port == view.home.base.port
            if action.shouldPerformDownload { return own ? .download : .cancel }
            if own || url?.scheme == "about" || url?.scheme == "blob" { return .allow }
            if let url, action.navigationType == .linkActivated { _ = await UIApplication.shared.open(url) }
            return .cancel
        }

        func webView(_ web: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            // 102 means it became a download, which is fine.
            if (error as NSError).code != 102 { view.lost() }
        }

        // iOS closes the page's process when memory runs short.
        func webViewWebContentProcessDidTerminate(_ web: WKWebView) { web.reload() }

        func webView(_ web: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) { download.delegate = self }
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
        guard let file = files.removeValue(forKey: ObjectIdentifier(download)), let web = view.bridge.page, let top = web.window?.rootViewController else { return }
        let sheet = UIActivityViewController(activityItems: [file], applicationActivities: nil)
        sheet.popoverPresentationController?.sourceView = web
        sheet.popoverPresentationController?.sourceRect = CGRect(x: web.bounds.midX, y: web.bounds.midY, width: 1, height: 1)
        top.present(sheet, animated: true)
    }
}

enum Downloads {
    /// A folder of its own for every file, so two with the same name never meet.
    static func place(_ name: String) -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder.appendingPathComponent((name as NSString).lastPathComponent)
    }
}

import AVFoundation
import SwiftUI
import Vision
import VisionKit

/// First start, and whenever the computer can't be reached.
struct PairView: View {
    @ObservedObject var computer: Computer
    @State private var link = ""
    @State private var scanning = false
    /// Used once the camera has closed, because pairing may close this page as well.
    @State private var scanned: String?
    @State private var forgetting = false

    var body: some View {
        GeometryReader { space in
            // Scrolls when the keyboard or large text leaves too little room.
            ScrollView { content.frame(minHeight: space.size.height).frame(maxWidth: .infinity) }
                .scrollDismissesKeyboard(.interactively)
        }
        .sheet(isPresented: $scanning, onDismiss: {
            guard let text = scanned else { return }
            scanned = nil
            computer.pair(text)
        }) {
            NavigationStack {
                Scanner(found: { text in
                    scanned = text
                    scanning = false
                }, failed: {
                    scanning = false
                    computer.problem = "The camera did not start. Paste the link instead, or scan the code with the Camera app and copy it."
                })
                .ignoresSafeArea()
                .navigationTitle("Scan the code")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { scanning = false } } }
            }
        }
        .confirmationDialog("Forget your computers?", isPresented: $forgetting, titleVisibility: .visible) {
            Button("Forget", role: .destructive) { computer.forget() }
        } message: { Text("To use one again, scan its code again. Your designs stay on the computer.") }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 14) {
            Spacer()
            Image("Mark")
                .resizable()
                .frame(width: 60, height: 60)
                .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            Text(computer.isPaired ? "Looking for your computer" : computer.knowsOthers ? "Add another computer" : "Connect to your computer")
                .font(.title.weight(.semibold))
            Text(computer.problem ?? (computer.isPaired || computer.looking
                ? "This takes a moment."
                : "Open Plinth on your Mac or PC, go to Settings, turn on \u{201C}Let other devices connect\u{201D} and scan the code."))
                .foregroundStyle(.secondary)
            Spacer()
            if computer.isPaired {
                if computer.looking {
                    ProgressView().frame(maxWidth: .infinity)
                } else {
                    Button { computer.find() } label: { wide("Try again") }
                        .buttonStyle(.borderedProminent)
                }
                Button { computer.adding = true } label: { wide("Add another computer") }
                    .buttonStyle(.bordered)
                Button("Forget my computers", role: .destructive) { forgetting = true }
                    .tint(.red)
                    .frame(maxWidth: .infinity)
            } else {
                if computer.looking { ProgressView().frame(maxWidth: .infinity) }
                if DataScannerViewController.isSupported {
                    Button { Task { await scan() } } label: { wide("Scan the code") }
                        .buttonStyle(.borderedProminent)
                }
                HStack {
                    TextField("Or paste the link here", text: $link)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .keyboardType(.URL)
                        .submitLabel(.go)
                        .onSubmit { computer.pair(link) }
                    if !link.isEmpty {
                        Button("Connect") { computer.pair(link) }
                    }
                }
                .padding(14)
                .background(.quaternary, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                if computer.knowsOthers {
                    Button { computer.adding = false } label: { wide("Back") }
                        .buttonStyle(.bordered)
                }
            }
        }
        .controlSize(.large)
        .tint(.primary)
        .padding(24)
        .frame(maxWidth: 460)
    }

    private func scan() async {
        if await AVCaptureDevice.requestAccess(for: .video), DataScannerViewController.isAvailable {
            scanning = true
        } else {
            computer.problem = "Plinth may not use the camera. Allow it in the Settings app, or paste the link below."
        }
    }

    private func wide(_ text: String) -> some View {
        Text(text)
            .foregroundStyle(text == "Add another computer" || text == "Back" ? Color.primary : Color(uiColor: .systemBackground))
            .frame(maxWidth: .infinity)
    }
}

private struct Scanner: UIViewControllerRepresentable {
    let found: (String) -> Void
    let failed: () -> Void

    func makeUIViewController(context: Context) -> ScannerPage { ScannerPage(found: found, failed: failed) }
    func updateUIViewController(_ page: ScannerPage, context: Context) {}
}

/// The camera only starts once it is on screen, so it needs a page that knows when that is.
private final class ScannerPage: UIViewController, DataScannerViewControllerDelegate {
    private let found: (String) -> Void
    private let failed: () -> Void
    private let scanner = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])], isHighlightingEnabled: true)
    private var done = false

    init(found: @escaping (String) -> Void, failed: @escaping () -> Void) {
        self.found = found
        self.failed = failed
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError("made in code only") }

    override func viewDidLoad() {
        super.viewDidLoad()
        scanner.delegate = self
        addChild(scanner)
        scanner.view.frame = view.bounds
        scanner.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(scanner.view)
        scanner.didMove(toParent: self)
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        do { try scanner.startScanning() } catch { failed() }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        scanner.stopScanning()
    }

    func dataScanner(_ scanner: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
        for case .barcode(let code) in items {
            guard !done, let text = code.payloadStringValue, text.contains("pair=") else { continue }
            done = true
            found(text)
        }
    }

    func dataScanner(_ scanner: DataScannerViewController, becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable) {
        if !done { failed() }
    }
}

import AVFoundation
import SwiftUI
import Vision
import VisionKit

/// First start, and whenever the computer can't be reached.
struct PairView: View {
    @ObservedObject var computer: Computer
    @State private var link = ""
    @State private var scanning = false

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Spacer()
            Image("Mark")
                .resizable()
                .frame(width: 60, height: 60)
                .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            Text(computer.isPaired ? "Looking for your computer" : computer.knowsOthers ? "Add another computer" : "Connect to your computer")
                .font(.title.weight(.semibold))
            Text(computer.problem ?? (computer.isPaired
                ? "This takes a moment."
                : "Open Plinth on your Mac or PC, go to Settings, turn on \u{201C}Let other devices connect\u{201D} and scan the code."))
                .foregroundStyle(.secondary)
            Spacer()
            if computer.looking {
                ProgressView().frame(maxWidth: .infinity)
            } else if computer.isPaired {
                Button { Task { await computer.find() } } label: { wide("Try again") }
                    .buttonStyle(.borderedProminent)
                Button { computer.adding = true } label: { wide("Add another computer") }
                    .buttonStyle(.bordered)
            } else {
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
        .sheet(isPresented: $scanning) {
            Scanner { text in
                scanning = false
                computer.pair(text)
            }
            .ignoresSafeArea()
        }
    }

    private func scan() async {
        if await AVCaptureDevice.requestAccess(for: .video) {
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

    func makeCoordinator() -> Coordinator { Coordinator(found: found) }

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])], isHighlightingEnabled: true)
        scanner.delegate = context.coordinator
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {
        try? scanner.startScanning()
    }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let found: (String) -> Void
        private var done = false
        init(found: @escaping (String) -> Void) { self.found = found }

        func dataScanner(_ scanner: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
            for case .barcode(let code) in items {
                guard !done, let text = code.payloadStringValue, text.contains("pair=") else { continue }
                done = true
                scanner.stopScanning()
                found(text)
            }
        }
    }
}

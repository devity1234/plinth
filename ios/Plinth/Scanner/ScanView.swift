import SwiftUI
import UIKit

/// The scanner. The coordinator's phase decides which of the four screens shows.
struct ScanView: View {
    @ObservedObject var coordinator: ScanCoordinator
    @State private var sheet: ScanSheet?
    /// Runs once the sheet has closed, so that an alert or a new screen is free to appear.
    @State private var afterSheet: (() -> Void)?
    @State private var sendAfterSave = false
    /// Kept apart from the dialog's own flag, which may clear before the button's action runs.
    @State private var leaving = Leave.reset
    @State private var confirming = false

    private enum Leave { case close, reset }

    var body: some View {
        ZStack {
            ScanTheme.canvas.ignoresSafeArea()
            screen.transition(.opacity)
        }
        .animation(.easeInOut(duration: 0.25), value: stage)
        .tint(ScanTheme.accent)
        .preferredColorScheme(.dark)
        .sheet(item: $sheet, onDismiss: {
            let next = afterSheet
            afterSheet = nil
            next?()
        }) { page($0) }
        .alert("Scanner", isPresented: showsProblem) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(coordinator.problem ?? "")
        }
        .confirmationDialog(question, isPresented: $confirming, titleVisibility: .visible) {
            Button(coordinator.phase == .uploading || coordinator.phase == .processing ? "Stop" : "Discard", role: .destructive) {
                coordinator.reset()
                if leaving == .close { coordinator.isPresented = false }
            }
            Button("Keep going", role: .cancel) {}
        }
        .onAppear { stayAwake(coordinator.phase) }
        .onDisappear { UIApplication.shared.isIdleTimerDisabled = false }
        .onChange(of: coordinator.phase) { phase in
            stayAwake(phase)
            guard sendAfterSave, phase != .saving else { return }
            sendAfterSave = false
            if phase == .saved { coordinator.upload() }
        }
        // A failed build waits for the user, so the screen may sleep again.
        .onChange(of: coordinator.canRetryReconstruction) { _ in stayAwake(coordinator.phase) }
    }

    @ViewBuilder private var screen: some View {
        switch coordinator.phase {
        case .setup:
            ScanHomeView(coordinator: coordinator, sheet: $sheet, close: close)
        case .capturing:
            ScanCaptureView(coordinator: coordinator, close: close, reset: reset)
        case .inspecting:
            ScanInspectView(coordinator: coordinator, sheet: $sheet, close: close, reset: reset) { send in
                sendAfterSave = send
                coordinator.problem = nil
                coordinator.save()
            }
        case .reconstructing, .saving, .saved, .uploading, .processing, .done:
            ScanFinishView(coordinator: coordinator, sheet: $sheet, close: close, reset: reset)
        }
    }

    private var stage: Int {
        switch coordinator.phase {
        case .setup: return 0
        case .capturing: return 1
        case .inspecting: return 2
        case .reconstructing, .saving, .saved, .uploading, .processing, .done: return 3
        }
    }

    @ViewBuilder private func page(_ sheet: ScanSheet) -> some View {
        switch sheet {
        case .modes:
            ScanStartSheet(coordinator: coordinator, pick: { mode in
                afterSheet = { coordinator.startQuick(mode: mode) }
                self.sheet = nil
            }, tips: {
                afterSheet = { self.sheet = .tips }
                self.sheet = nil
            })
        case .tips:
            ScanSheetPage(title: "Scanning tips") { ScanTipsView() }
        case .destination:
            ScanSheetPage(title: "Send scans to") { ScanDestinationView(coordinator: coordinator) }
        case .saved(let item):
            ScanSavedSheet(coordinator: coordinator, item: item) {
                afterSheet = { coordinator.upload(item) }
                self.sheet = nil
            }
        }
    }

    /// The finish screen shows its own errors beside the retry button.
    private var showsProblem: Binding<Bool> {
        Binding(get: { coordinator.problem != nil && sheet == nil && stage < 3 },
                set: { if !$0 { coordinator.problem = nil } })
    }

    private var question: String {
        switch coordinator.phase {
        case .uploading: return "Stop sending? The scan stays on this phone."
        case .processing: return "Stop watching? Plinth keeps building on your computer."
        default: return "Discard this scan?"
        }
    }

    private func close() {
        // The camera must not keep running behind a closed scanner. Other stages carry on.
        if coordinator.phase == .capturing {
            if coordinator.telemetry.acceptedKeyframes > 0 {
                leaving = .close
                confirming = true
                return
            }
            coordinator.reset()
        }
        coordinator.isPresented = false
    }

    private func reset() {
        if coordinator.phase == .capturing && coordinator.telemetry.acceptedKeyframes == 0 {
            coordinator.reset()
        } else {
            leaving = .reset
            confirming = true
        }
    }

    private func stayAwake(_ phase: ScanCoordinator.Phase) {
        UIApplication.shared.isIdleTimerDisabled = !coordinator.canRetryReconstruction
            && [.capturing, .reconstructing, .saving, .uploading, .processing].contains(phase)
    }
}

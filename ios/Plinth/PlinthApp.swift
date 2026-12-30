import SwiftUI

/// Plinth on iPhone and iPad. The computer at home does the work with its own AI subscriptions;
/// this app is the window to it.
@main
struct PlinthApp: App {
    @StateObject private var computer = Computer()
    @StateObject private var scanner = ScanCoordinator()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            ZStack {
                if let home = computer.home {
                    HomeView(home: home, computer: computer, scanner: scanner).id(home)
                        .sheet(isPresented: $computer.adding) { PairView(computer: computer) }
                } else {
                    PairView(computer: computer)
                        .safeAreaInset(edge: .bottom) {
                            Button("Scan in 3D") { scanner.isPresented = true }
                                .buttonStyle(.bordered).padding(.bottom)
                        }
                }
            }
            .onAppear { scanner.setHome(computer.home) }
            .onChange(of: computer.home) { scanner.setHome($0) }
            .fullScreenCover(isPresented: $scanner.isPresented) {
                ScanView(coordinator: scanner)
            }
            .onChange(of: phase) { now in
                // At home and on the road the computer has different addresses.
                if now == .active { computer.find() }
            }
        }
    }
}

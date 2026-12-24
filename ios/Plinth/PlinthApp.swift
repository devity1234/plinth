import SwiftUI

/// Plinth on iPhone and iPad. The computer at home does the work with its own AI subscriptions;
/// this app is the window to it.
@main
struct PlinthApp: App {
    @StateObject private var computer = Computer()

    var body: some Scene {
        WindowGroup {
            Group {
                if let home = computer.home {
                    HomeView(home: home, computer: computer).id(home)
                        .sheet(isPresented: $computer.adding) { PairView(computer: computer) }
                } else {
                    PairView(computer: computer)
                }
            }
        }
    }
}

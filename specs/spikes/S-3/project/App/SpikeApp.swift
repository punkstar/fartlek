import SwiftUI

@main
struct SpikeApp: App {
    @State private var count = 0

    var body: some Scene {
        WindowGroup {
            Button("Pressed \(count)") { count += 1 }
                .accessibilityIdentifier("button")
                .padding(80)
        }
    }
}

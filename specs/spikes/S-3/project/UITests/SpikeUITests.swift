import XCTest

final class SpikeUITests: XCTestCase {
    /// Passes only if the app gets a window, comes to the front, and can be clicked.
    func testAButtonCanBePressed() {
        let app = XCUIApplication()
        app.launch()
        let button = app.buttons["button"]
        XCTAssertTrue(button.waitForExistence(timeout: 30))
        #if os(macOS)
        button.click()
        #else
        button.tap()
        #endif
        XCTAssertEqual(button.label, "Pressed 1")
    }
}

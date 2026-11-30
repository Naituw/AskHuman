import XCTest

/// What the UI tests that type into a question form need to know about the answer bar at its foot
/// (`docs/specs/ios-answer-flow.md` §3.4).
///
/// The accessibility tree calls a field hittable while it is under the bar's row, but a touch there does not reach it, not even
/// in the gap between the count and the buttons where the field can be seen: the keyboard stays with the field that had it, and
/// `typeText` fails with "Neither element nor any descendant has keyboard focus". A user scrolls the field out from under the
/// bar, and so must a test: `isTappable` says whether a field has been, `lift` moves it.
extension XCUIApplication {
    /// The top of the answer bar's controls on the screen, when it has any.
    var answerBarTop: CGFloat? {
        ["send-button", "next-button", "quick-reply-menu", "annotations-button", "add-todo-button", "discard-todo-button"]
            .map { descendants(matching: .any).matching(identifier: $0).firstMatch }
            .filter(\.exists)
            .map { $0.frame.minY }
            .min()
    }

    /// Whether a tap in the middle of the field reaches it: it can be hit, and its middle is above the bar's controls.
    func isTappable(_ field: XCUIElement) -> Bool {
        guard field.exists, field.isHittable else { return false }
        guard let top = answerBarTop else { return true }
        return field.frame.midY < top - 4
    }

    /// Moves the page up by what puts the field above the bar. A swipe would carry it far past, and take the field of the
    /// question before it out of the page's accessibility tree, which the tests read afterwards.
    func lift(_ field: XCUIElement) {
        guard field.exists, let top = answerBarTop else { return }
        let travel = field.frame.midY - top + 40
        let start = coordinate(withNormalizedOffset: CGVector(dx: 0.08, dy: 0.5))
        start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -travel)), withVelocity: .slow, thenHoldForDuration: 0.2)
    }
}

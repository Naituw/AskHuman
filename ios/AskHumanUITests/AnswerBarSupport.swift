import XCTest

func requireEnglishForAccessoryReload(_ inputLanguage: String?, file: StaticString = #filePath, line: UInt = #line) throws {
    let language = try XCTUnwrap(inputLanguage, "The armed editor must report its keyboard input mode", file: file, line: line)
    try XCTSkipUnless(language.hasPrefix("en"),
                      "Focused keyboard \(language). After the Done accessory reloads, a composing keyboard can cancel a marked range it did not create. The English keyboard keeps it.",
                      file: file, line: line)
}

/// What the UI tests that type into a question form need to know about the bars over the page: the answer bar at its foot
/// (`docs/specs/ios-answer-flow.md` §3.4) and, above, the navigation bar and the status bar.
///
/// The accessibility tree calls a field hittable while it is under one of them, but a touch there does not reach it, not even
/// in the gap between the count and the buttons where the field can be seen: the keyboard stays with the field that had it,
/// and `typeText` fails with "Neither element nor any descendant has keyboard focus" a minute later. A user scrolls the field
/// out from under the bar, and so must a test: `isTappable` says whether a field has been, `lift` moves it.
extension XCUIApplication {
    /// The top of the answer bar's controls on the screen, when it has any.
    var answerBarTop: CGFloat? {
        ["send-button", "next-button", "quick-reply-menu", "annotations-button", "add-todo-button", "discard-todo-button"]
            .map { descendants(matching: .any).matching(identifier: $0).firstMatch }
            .filter(\.exists)
            .map { $0.frame.minY }
            .min()
    }

    /// The foot of the navigation bar: the page runs under it, and under the status bar above it, which a touch only
    /// scrolls to the top.
    var navigationBarBottom: CGFloat? {
        let bar = navigationBars.firstMatch
        return bar.exists ? bar.frame.maxY : nil
    }

    /// Whether a tap in the middle of the field reaches it: it can be hit, and its middle is below the navigation bar and
    /// above the bar's controls.
    func isTappable(_ field: XCUIElement) -> Bool {
        guard field.exists, field.isHittable else { return false }
        if let bottom = navigationBarBottom, field.frame.midY < bottom + 4 { return false }
        guard let top = answerBarTop else { return true }
        return field.frame.midY < top - 4
    }

    /// Moves the page by what puts the field clear of the bar it is under: up for the answer bar, down for the navigation
    /// bar. A swipe would carry it far past, and take the field of the question before it out of the page's accessibility
    /// tree, which the tests read afterwards.
    func lift(_ field: XCUIElement) {
        guard field.exists else { return }
        let travel: CGFloat
        if let bottom = navigationBarBottom, field.frame.midY < bottom + 4 {
            travel = bottom - field.frame.midY + 40
        } else if let top = answerBarTop {
            travel = -(field.frame.midY - top + 40)
        } else {
            return
        }
        let start = coordinate(withNormalizedOffset: CGVector(dx: 0.08, dy: 0.5))
        start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: travel)), withVelocity: .slow, thenHoldForDuration: 0.2)
    }
}

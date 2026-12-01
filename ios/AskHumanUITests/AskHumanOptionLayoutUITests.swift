import XCTest

/// The options of a question are as tall as their text, whatever page they are on (`docs/specs/ios-session-history.md` §7.3,
/// `requestRoom`). The `optionWrap` scenario has two questions whose options break lines on purpose, so that the lines do
/// not depend on the width of the screen: the first has five options of one line and two of two lines, the second three of
/// three lines. The first card is the taller one and the one that can give up less height, which is the shape in which a
/// page that handed its content a height of its own took the lines out of the options of the first card (they were left
/// cut to one line, with an ellipsis, while the second card showed all of its lines).
///
/// The same page can also be scrolled to its end: the content of its scroll view is as tall as the content is
/// (`pageMargins()` in `Views/Common/ListDetail.swift`, `docs/specs/ios-large-screen.md` §9).
@MainActor
final class AskHumanOptionLayoutUITests: XCTestCase {
    private var app: XCUIApplication!
    private var language: String { ProcessInfo.processInfo.environment["AH_UI_LANG"] ?? "en" }

    override func setUp() async throws {
        continueAfterFailure = false
    }

    override func tearDown() async throws {
        // What the screen looked like when a test failed.
        if let run = testRun, run.totalFailureCount > 0, app != nil { shot("failed-" + name.filter { $0.isLetter }) }
    }

    // MARK: helpers

    /// `textSize` is the short name of a content size category (`XL`, `AccessibilityXXXL`).
    @discardableResult
    private func launch(scenario: String = "optionWrap", textSize: String? = nil) -> XCUIApplication {
        let app = XCUIApplication()
        let locale = language == "en" ? "en_US" : "zh_CN"
        app.launchArguments = [
            "-AHMock", "YES", "-AHScenario", scenario, "-AHLatency", "0.05", "-AHAutoAdvance", "NO", "-AHWebMarkdown", "NO",
            "-AppleLanguages", "(\(language))", "-AppleLocale", locale,
        ]
        if let textSize { app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategory" + textSize] }
        app.launch()
        self.app = app
        return app
    }

    private func element(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    @discardableResult
    private func requireElement(_ id: String, timeout: TimeInterval = 20, file: StaticString = #filePath, line: UInt = #line) -> XCUIElement {
        let found = element(id)
        XCTAssertTrue(found.waitForExistence(timeout: timeout), "\(id) did not appear", file: file, line: line)
        return found
    }

    private func waitUntil(timeout: TimeInterval = 6, _ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.2)
        }
        return condition()
    }

    private func shot(_ name: String) {
        let screenshot = XCUIScreen.main.screenshot()
        if let folder = ProcessInfo.processInfo.environment["AH_UI_SHOTS"], !folder.isEmpty {
            let url = URL(fileURLWithPath: folder).appendingPathComponent("\(language)-\(name).png")
            try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? screenshot.pngRepresentation.write(to: url)
            return
        }
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "\(language)-\(name)"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    // MARK: the options of a card that is taller and less flexible than the next

    func testOptionsThatBreakLinesKeepAllTheirLines() {
        launch()
        requireElement("inbox-row-req-wrap").tap()
        let oneLine = requireElement("option-0-0").frame.height
        // A row of one line is 44 pt; every further line adds about 20 pt. The thresholds sit between the height of a row
        // that shows its lines and the one it falls to when a line is taken away (a row cut to one line is 44 pt, one cut
        // from three lines to two is about 62 pt).
        let wrapped: [(id: String, lines: Int)] = [
            ("option-0-5", 2), ("option-0-6", 2), ("option-1-0", 3), ("option-1-1", 3), ("option-1-2", 3),
        ]
        func tallEnough(_ row: (id: String, lines: Int)) -> Bool {
            element(row.id).frame.height > oneLine + CGFloat(row.lines - 1) * 14
        }
        let shown = waitUntil { wrapped.allSatisfy(tallEnough) }
        shot("option-wrap")
        let heights = wrapped.map { "\($0.id) \($0.lines) lines: \(element($0.id).frame.height)" }.joined(separator: ", ")
        XCTAssertTrue(shown, "an option lost lines (one line is \(oneLine) pt): \(heights)")
    }

    // MARK: the end of the page is where its content ends

    /// The last card can be scrolled out from under the bar, and nothing of the page lies below the end of the content
    /// of its scroll view. Where the content was measured shorter than it was placed (the system's side margins of
    /// iOS 27.1 and later narrow the content only when it is placed, so text that wraps was measured too short:
    /// `pageMargins()`), the scroll view stopped short of the end and the bottom of the last card stayed under the bar,
    /// with its button and its text. A larger text wraps more, so the cut is longer than the padding below the last
    /// element and shows up in the positions of the elements. Before iOS 27.1 the page was never short; the test then
    /// passes as it did before, and tells the two apart only on a 27.1 or later simulator (the Duo).
    func testTheLastCardCanBeScrolledOutFromUnderTheBar() throws {
        launch(textSize: "AccessibilityXXXL")
        requireElement("inbox-row-req-wrap").tap()
        let last = requireElement("option-1-2")
        _ = requireElement("answered-count")
        try scrollToTheEnd(keeping: last)
        shot("end-of-page")

        let scroll = app.scrollViews.containing(.any, identifier: "option-1-2").firstMatch
        let content = try XCTUnwrap(try scroll.snapshot().children.max { $0.frame.height < $1.frame.height })
        let lowest = lowestEdge(below: content)
        XCTAssertLessThanOrEqual(
            lowest, content.frame.maxY + 1,
            "the page has content \(lowest - content.frame.maxY) pt below the end of its scroll view (content \(content.frame))")
        // The bar starts with the hint above the count, when there is a hint.
        let barTop = ["request-hint", "answered-count"].map(element).filter(\.exists).map(\.frame.minY).min() ?? .infinity
        XCTAssertLessThanOrEqual(last.frame.maxY, barTop, "the last option, \(last.frame), is under the bar, which starts at \(barTop)")
    }

    /// A flick that starts in the upper part of the window: at the largest text sizes the bar is taller than half of the
    /// screen, and a swipe from the middle of the window would start on it.
    private func flickUp() {
        let window = app.windows.firstMatch
        let start = window.coordinate(withNormalizedOffset: CGVector(dx: 0.45, dy: 0.33))
        let end = window.coordinate(withNormalizedOffset: CGVector(dx: 0.45, dy: 0.04))
        start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .fast, thenHoldForDuration: 0)
    }

    /// Flicks up until the element stops moving: the end of the page.
    private func scrollToTheEnd(keeping marker: XCUIElement) throws {
        var previous = marker.frame.minY
        for _ in 0..<24 {
            flickUp()
            // A flick decelerates for about half a second.
            Thread.sleep(forTimeInterval: 0.7)
            let now = marker.frame.minY
            if abs(now - previous) < 0.5 { return }
            previous = now
        }
        XCTFail("the page kept scrolling")
    }

    /// The lowest bottom edge of the elements below the snapshot.
    private func lowestEdge(below snapshot: any XCUIElementSnapshot) -> CGFloat {
        var lowest = -CGFloat.infinity
        for child in snapshot.children {
            if child.frame.height > 0 { lowest = max(lowest, child.frame.maxY) }
            lowest = max(lowest, lowestEdge(below: child))
        }
        return lowest
    }
}

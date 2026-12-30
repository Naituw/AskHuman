import XCTest

/// The search of a screen (`docs/specs/html-annotations.md` §3.5 for the pages, `ios/AskHuman/Views/Find/` for the code),
/// through the real UI over the mock Mac's `find` scenario: a request whose message, questions and attachments all say
/// "lighthouse" a known number of times (`MockData+Find.swift`).
///
/// Counts of "lighthouse", ignoring the case: the message 6 (3 with a capital L), the two questions and the options 3, so the
/// request page has 9; the attachments: Markdown 6, text 4, HTML 3 as shown and 5 as source, the diff 5, the PDF 3, the 9 MB
/// log 3; the finished request in the History tab 5; the confirmation 4; the message with an inline HTML preview 5; the
/// request with a session thread 2, and 3 more in the two exchanges above it once they are open.
///
/// The screenshots (`AH_UI_SHOTS`) are drawn in the device's appearance. For the dark one, set it on a freshly booted simulator
/// with `xcrun simctl ui <udid> appearance dark`: flipping it from a test (`XCUIDevice.shared.appearance`) interrupts the runner.
@MainActor
final class AskHumanFindUITests: XCTestCase {
    private var app: XCUIApplication!
    private var language: String { ProcessInfo.processInfo.environment["AH_UI_LANG"] ?? "en" }

    override func setUp() async throws {
        continueAfterFailure = false
    }

    override func tearDown() async throws {
        if let run = testRun, run.totalFailureCount > 0, app != nil { shot("failed-" + name.filter { $0.isLetter }) }
    }

    // MARK: helpers

    @discardableResult
    private func launch(web: Bool, open request: String? = "req-find", extra: [String] = []) -> XCUIApplication {
        app?.terminate()
        let app = XCUIApplication()
        let locale = language == "en" ? "en_US" : "zh_CN"
        var arguments = [
            "-AHMock", "YES", "-AHLatency", "0.05", "-AHScenario", "find", "-AHWebMarkdown", web ? "YES" : "NO",
            "-AHAutoAdvance", "NO", "-AppleLanguages", "(\(language))", "-AppleLocale", locale,
        ] + extra
        if let request { arguments += ["-AHOpen", request] }
        app.launchArguments = arguments
        app.launch()
        self.app = app
        if request != nil { _ = requireElement("request-menu") }
        return app
    }

    private func localized(_ en: String, _ zh: String) -> String { language == "en" ? en : zh }

    private func element(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    @discardableResult
    private func requireElement(_ id: String, timeout: TimeInterval = 20, file: StaticString = #filePath, line: UInt = #line) -> XCUIElement {
        let found = element(id)
        let exists = found.waitForExistence(timeout: timeout)
        if !exists { add(XCTAttachment(string: app.debugDescription)) }
        XCTAssertTrue(exists, "\(id) did not appear", file: file, line: line)
        return found
    }

    private func waitFor(_ message: String, timeout: TimeInterval = 20, file: StaticString = #filePath, line: UInt = #line, _ condition: () -> Bool) {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if condition() { return }
            Thread.sleep(forTimeInterval: 0.1)
        }
        XCTFail(message, file: file, line: line)
    }

    private func shot(_ name: String) {
        let screenshot = XCUIScreen.main.screenshot()
        if let folder = ProcessInfo.processInfo.environment["AH_UI_SHOTS"], !folder.isEmpty {
            let url = URL(fileURLWithPath: folder).appendingPathComponent("find-\(language)-\(name).png")
            try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? screenshot.pngRepresentation.write(to: url)
            return
        }
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// Drags the page, in steps shorter than the middle band, until the element is in the middle of the screen, clear of the
    /// bars that float over the page's top and bottom (a row under them can be "hittable" and yet receive the bar's touch).
    private func scrollTo(_ id: String, file: StaticString = #filePath, line: UInt = #line) {
        let target = element(id)
        let window = app.windows.firstMatch
        let height = window.frame.height
        func clear() -> Bool { target.exists && target.frame.midY > height * 0.2 && target.frame.midY < height * 0.7 }
        func drag(towardsTheEnd: Bool) {
            let upper = window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3))
            let lower = window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.55))
            let (from, to) = towardsTheEnd ? (lower, upper) : (upper, lower)
            from.press(forDuration: 0.05, thenDragTo: to, withVelocity: .slow, thenHoldForDuration: 0.3)
        }
        for _ in 0..<24 {
            if clear() { return }
            drag(towardsTheEnd: !(target.exists && target.frame.midY < height * 0.2))
        }
        XCTAssertTrue(clear(), "\(id) could not be brought to the middle of the screen", file: file, line: line)
    }

    /// Drags the page down, in steps, until the element is in the visible part of it.
    private func reveal(_ element: XCUIElement, file: StaticString = #filePath, line: UInt = #line) {
        let window = app.windows.firstMatch
        let height = window.frame.height
        func visible() -> Bool { element.exists && element.frame.minY > height * 0.12 && element.frame.maxY < height * 0.8 }
        for _ in 0..<12 {
            if visible() { return }
            let from = window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3))
            let to = window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.55))
            from.press(forDuration: 0.05, thenDragTo: to, withVelocity: .slow, thenHoldForDuration: 0.3)
        }
        XCTAssertTrue(visible(), "the element could not be brought into view: \(element.frame)", file: file, line: line)
    }

    // MARK: the bar

    private var count: XCUIElement { element("find-count") }

    /// Types the words into the bar's field.
    private func search(_ text: String, file: StaticString = #filePath, line: UInt = #line) {
        let field = requireElement("find-field", file: file, line: line)
        if element("find-clear").exists { element("find-clear").tap() }
        field.tap()
        field.typeText(text)
    }

    private func expectCount(_ expected: String, timeout: TimeInterval = 15, file: StaticString = #filePath, line: UInt = #line) {
        let deadline = Date().addingTimeInterval(timeout)
        var last = ""
        while Date() < deadline {
            if count.exists { last = count.label }
            if last == expected { return }
            Thread.sleep(forTimeInterval: 0.1)
        }
        XCTFail("the count says “\(last)”, not “\(expected)”", file: file, line: line)
    }

    private func openFindFromTheRequestMenu() {
        requireElement("request-menu").tap()
        requireElement("request-menu-find").tap()
        requireElement("find-bar")
    }

    private func closeFind() {
        requireElement("find-done").tap()
        waitFor("the bar did not go") { !self.element("find-bar").exists }
    }

    private func setMatchCase(_ on: Bool) {
        requireElement("find-options").tap()
        let item = app.buttons[localized("Match Case", "区分大小写")].firstMatch
        XCTAssertTrue(item.waitForExistence(timeout: 5), "the Match Case item is not in the menu")
        item.tap()
    }

    /// Walks the hits forward from the first and checks the counter for each; the first has already been selected.
    private func stepThrough(_ total: Int, shots: String? = nil, file: StaticString = #filePath, line: UInt = #line) {
        guard total > 1 else { return }
        for expected in 2...total {
            requireElement("find-next", file: file, line: line).tap()
            expectCount("\(expected) / \(total)", file: file, line: line)
            if let shots { shot("\(shots)-\(expected)") }
        }
    }

    /// Opens the attachment's viewer from the request page and then the search in it.
    private func openAttachment(_ assetId: String, search words: String? = "lighthouse") {
        scrollTo("asset-file-\(assetId)")
        element("asset-file-\(assetId)").tap()
        requireElement("asset-close")
        requireElement("find-button").tap()
        requireElement("find-bar")
        if let words { search(words) }
    }

    private func closeAttachment() {
        requireElement("asset-close").tap()
        waitFor("the viewer did not close") { !self.element("asset-close").exists }
    }

    private func showSource() {
        let source = app.segmentedControls.buttons[localized("Source", "源码")].firstMatch
        XCTAssertTrue(source.waitForExistence(timeout: 10), "no Source segment")
        source.tap()
    }

    // MARK: the request page

    /// The whole page, as a stack of native views (`-AHWebMarkdown NO`): the message, the questions and the options.
    func testTheRequestPageIsSearchedAsNativeText() {
        launch(web: false)
        openFindFromTheRequestMenu()
        search("lighthouse")
        expectCount("1 / 9")
        shot("request-native-first")
        stepThrough(9)
        shot("request-native-last")
        requireElement("find-next").tap()
        expectCount("1 / 9")
        requireElement("find-previous").tap()
        expectCount("9 / 9")

        setMatchCase(true)
        // Only the lower-case ones: three in the message, and the first question and its first option.
        expectCount("1 / 5")
        search("Lighthouse")
        expectCount("1 / 4")
        setMatchCase(false)
        expectCount("1 / 9")
        closeFind()
    }

    /// The same page with a web page for the message (`-AHWebMarkdown YES`): the hits of the page and of the native text
    /// come in one list, in reading order.
    func testTheRequestPageIsSearchedAcrossTheWebPageAndTheNativeText() {
        launch(web: true)
        openFindFromTheRequestMenu()
        search("lighthouse")
        expectCount("1 / 9")
        shot("request-web-first")
        stepThrough(9)
        shot("request-web-last")
        setMatchCase(true)
        search("Lighthouse")
        expectCount("1 / 4")
        setMatchCase(false)
        closeFind()
    }

    // MARK: the attachments

    func testMarkdownAttachmentIsSearchedRenderedAndAsSource() {
        launch(web: true)
        openAttachment("asset-find-md")
        expectCount("1 / 6")
        shot("md-rendered-first")
        stepThrough(6)
        shot("md-rendered-last")
        showSource()
        // The search runs again on what is now shown.
        expectCount("1 / 6")
        shot("md-source-first")
        closeAttachment()
    }

    func testMarkdownAttachmentIsSearchedAsNativeViews() {
        launch(web: false)
        openAttachment("asset-find-md")
        expectCount("1 / 6")
        shot("md-native-first")
        stepThrough(6)
        shot("md-native-last")
        closeAttachment()
    }

    func testTextAttachmentIsSearchedAndScrolledTo() {
        launch(web: false)
        openAttachment("asset-find-txt")
        expectCount("1 / 4")
        shot("txt-first")
        stepThrough(4)
        shot("txt-last")
        closeAttachment()
    }

    /// The 135,000-line log keeps the first and last hits in separate groups of mounted rows.
    func testSourceFindMovesBetweenUnmountedLines() {
        launch(web: false)
        openAttachment("asset-find-huge")
        requireElement("asset-source-text")
        expectCount("1 / 3", timeout: 60)
        let first = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "worker-0100")).firstMatch
        let last = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "worker-end")).firstMatch
        waitFor("Find did not reveal the first hit") { first.exists && first.isHittable }
        XCTAssertFalse(last.exists)

        requireElement("find-previous").tap()
        expectCount("3 / 3")
        waitFor("Find did not reveal the last hit") { last.exists && last.isHittable }
        XCTAssertFalse(first.exists)
        shot("source-last-hit")

        requireElement("find-next").tap()
        expectCount("1 / 3")
        waitFor("Find did not return to the first hit") { first.exists && first.isHittable }
        closeAttachment()
    }

    func testHtmlAttachmentIsSearchedAsPreviewAndAsSource() {
        launch(web: false)
        openAttachment("asset-find-html")
        expectCount("1 / 3")
        shot("html-preview-first")
        stepThrough(3)
        shot("html-preview-last")
        showSource()
        expectCount("1 / 5")
        shot("html-source-first")
        stepThrough(5)
        shot("html-source-last")
        closeAttachment()
    }

    func testDiffAttachmentIsSearchedAndScrolledTo() {
        launch(web: false)
        openAttachment("asset-find-diff")
        expectCount("1 / 5")
        shot("diff-first")
        stepThrough(5)
        shot("diff-last")
        closeAttachment()
    }

    func testPdfAttachmentIsSearched() {
        launch(web: false)
        openAttachment("asset-find-pdf")
        expectCount("1 / 3", timeout: 30)
        shot("pdf-first")
        stepThrough(3)
        shot("pdf-last")
        closeAttachment()
    }

    func testPdfThatAsksForAPasswordIsLeftToTheSystemViewer() {
        launch(web: false)
        scrollTo("asset-file-asset-find-locked")
        element("asset-file-asset-find-locked").tap()
        requireElement("asset-close")
        // PDFKit shows no page of it, so the app's own PDF view gives way to the system viewer, which asks for the password.
        waitFor("the app's own PDF view stayed over a file that is locked") { !self.element("asset-pdf").exists }
        shot("pdf-locked")
        closeAttachment()
    }

    /// A file that is left to the system viewer is not searched: its viewer has no search button, and the keys of a find open no
    /// bar over it (nor the bar of the page under it).
    func testFileOfTheSystemViewerHasNoSearch() {
        launch(web: false)
        scrollTo("asset-file-asset-find-bin")
        element("asset-file-asset-find-bin").tap()
        requireElement("asset-close")
        XCTAssertFalse(element("find-button").exists, "the viewer of a file that cannot be searched has a search button")
        for _ in 0..<3 { app.typeKey("f", modifierFlags: .command) }
        XCTAssertFalse(element("find-bar").waitForExistence(timeout: 3), "⌘F opened a search over a file that has none")
        closeAttachment()
        // The page has the keys again.
        pressFind()
        closeFind()
    }

    func testHugeLogIsSearchedInAcceptableTime() {
        launch(web: false)
        scrollTo("asset-file-asset-find-huge")
        element("asset-file-asset-find-huge").tap()
        requireElement("asset-close")
        requireElement("find-button").tap()
        requireElement("find-bar")
        let started = Date()
        search("lighthouse")
        expectCount("1 / 3", timeout: 60)
        let seconds = Date().timeIntervalSince(started)
        add(XCTAttachment(string: String(format: "huge.log searched in %.1f s", seconds)))
        print("FIND-HUGE searched in \(seconds) s")
        shot("huge-first")
        stepThrough(3)
        shot("huge-last")
        XCTAssertLessThan(seconds, 20, "searching the 9 MB log took \(seconds) s")
        closeAttachment()
    }

    // MARK: the other screens

    /// With a hardware keyboard the search is opened and stepped through without touching the screen: ⌘F opens it with the
    /// field ready for the words, ⌘G and ⇧⌘G step through the hits. In a viewer the keys are the viewer's, not the page's
    /// under it. (Esc is not tested: the test runner's Esc never reaches the app, where ⌘F and ⌘G do.)
    func testTheKeyboardShortcutsDriveTheSearch() {
        launch(web: false)
        pressFind()
        app.typeText("lighthouse")
        expectCount("1 / 9")
        app.typeKey("g", modifierFlags: .command)
        expectCount("2 / 9")
        app.typeKey("g", modifierFlags: .command)
        expectCount("3 / 9")
        app.typeKey("g", modifierFlags: [.command, .shift])
        expectCount("2 / 9")
        closeFind()

        // The viewer of an attachment, opened over the page, has the keys while it is up.
        scrollTo("asset-file-asset-find-txt")
        element("asset-file-asset-find-txt").tap()
        requireElement("asset-close")
        pressFind()
        app.typeText("lighthouse")
        expectCount("1 / 4")
        closeFind()
        closeAttachment()
        XCTAssertFalse(element("find-bar").exists, "the page under the viewer must not have taken the keys")
    }

    /// ⌘F. The first key the test runner sends after the app was launched is lost, so it is sent again until the bar is there.
    private func pressFind(file: StaticString = #filePath, line: UInt = #line) {
        for _ in 0..<8 {
            app.typeKey("f", modifierFlags: .command)
            if element("find-bar").waitForExistence(timeout: 2) { return }
        }
        XCTFail("⌘F did not open the bar", file: file, line: line)
    }

    /// At the largest accessibility text size the bar still has a field to type in and all its controls on the screen.
    func testTheBarHoldsAtTheLargestTextSize() {
        launch(web: false, extra: ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"])
        openFindFromTheRequestMenu()
        search("lighthouse")
        expectCount("1 / 9")
        shot("bar-largest-text")
        let window = app.windows.firstMatch.frame
        for id in ["find-field", "find-previous", "find-next", "find-done", "find-count"] {
            let control = requireElement(id)
            XCTAssertTrue(window.contains(control.frame), "\(id) is off the screen: \(control.frame) in \(window)")
        }
        XCTAssertGreaterThan(requireElement("find-field").frame.width, window.width * 0.3, "the field is squeezed out")
        requireElement("find-next").tap()
        expectCount("2 / 9")
    }

    /// The words in the label of a button are found once at the largest accessibility text size. There SwiftUI on iOS 18 makes a
    /// second copy of the label that it never draws and still tells that it appeared: it counted the words of every option, of
    /// every file and of every choice twice.
    func testTheLabelOfAButtonIsFoundOnceAtTheLargestTextSize() {
        let largest = ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        // The choices of a confirmation.
        launch(web: false, open: "req-find-confirm", extra: largest)
        openFindFromTheRequestMenu()
        search("Run it once")
        expectCount("1 / 1")
        search("Allow lighthouse")
        expectCount("1 / 2")
        // The options of a question and the rows of the files.
        launch(web: false, extra: largest)
        openFindFromTheRequestMenu()
        search("ship")
        expectCount("1 / 2")
        search("report-notes")
        expectCount("1 / 1")
    }

    /// A sheet over the page that has no search of its own (the session info) takes the keys of a find: they do not reach the
    /// page under it, whose bar would open behind the sheet and take the keyboard from it.
    func testTheKeysOfTheFindDoNotReachThePageUnderASheet() {
        launch(web: false)
        pressFind()
        closeFind()
        requireElement("request-title").tap()
        requireElement("session-info-sheet")
        for _ in 0..<3 { app.typeKey("f", modifierFlags: .command) }
        XCTAssertFalse(element("find-bar").waitForExistence(timeout: 3), "the page under the sheet took ⌘F")
        requireElement("session-info-done").tap()
        waitFor("the sheet did not close") { !self.element("session-info-sheet").exists }
        // The page has the keys again.
        pressFind()
        closeFind()
    }

    /// The exchanges of the session shown above the request: an open card is searched like the page, a closed one (which
    /// shows a few lines of its message) is left out.
    func testOpenCardsOfTheSessionThreadAreSearched() {
        launch(web: false, open: "req-find-thread")
        requireElement("request-menu").tap()
        requireElement("request-menu-session-history").tap()
        let cards = app.descendants(matching: .any).matching(identifier: "session-exchange")
        waitFor("the thread did not come") { cards.count >= 2 }
        Thread.sleep(forTimeInterval: 1.2)

        openFindFromTheRequestMenu()
        search("lighthouse")
        expectCount("1 / 2")
        shot("thread-closed")
        closeFind()

        for index in 0..<2 {
            let card = cards.element(boundBy: index)
            reveal(card)
            card.tap()
            waitFor("the card did not open") { (card.value as? String) == self.localized("Expanded", "已展开") }
        }
        openFindFromTheRequestMenu()
        search("lighthouse")
        expectCount("1 / 5")
        shot("thread-open-first")
        stepThrough(5, shots: "thread-open")
        closeFind()
    }

    /// A message with an inline HTML preview in it: the preview is a page of its own, in a frame of the message page, and
    /// its hits come in the middle of the message's. (With native views the same words are the source of the preview.)
    func testInlineHtmlPreviewInTheMessageIsSearched() {
        for web in [true, false] {
            launch(web: web, open: "req-find-card")
            openFindFromTheRequestMenu()
            search("lighthouse")
            expectCount("1 / 5")
            shot("card-\(web ? "web" : "native")-first")
            stepThrough(5, shots: "card-\(web ? "web" : "native")")
            closeFind()
        }
    }

    /// The confirmation page: its title, a field, the summary reason, the body (a web page or native views) and the choices.
    func testConfirmationIsSearched() {
        for web in [false, true] {
            launch(web: web, open: "req-find-confirm")
            openFindFromTheRequestMenu()
            search("lighthouse")
            expectCount("1 / 5")
            shot("confirm-\(web ? "web" : "native")-first")
            stepThrough(5)
            shot("confirm-\(web ? "web" : "native")-last")
            closeFind()
        }
    }

    func testFinishedRequestInTheHistoryIsSearched() {
        for web in [false, true] {
            launch(web: web, open: nil, extra: ["-AHTab", "history"])
            requireElement("history-row-req-find-old").tap()
            requireElement("history-title")
            requireElement("find-button").tap()
            requireElement("find-bar")
            search("lighthouse")
            expectCount("1 / 5")
            shot("history-\(web ? "web" : "native")-first")
            stepThrough(5)
            shot("history-\(web ? "web" : "native")-last")
            closeFind()
        }
    }
}

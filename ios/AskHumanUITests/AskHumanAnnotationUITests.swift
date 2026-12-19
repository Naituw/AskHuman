import XCTest

/// The round "Annotations" button of the answer bar, the list of notes it opens, and where a row of that list leads
/// (docs/specs/message-annotations.md D18, docs/plans/message-annotations.md §7.3), over the mock's `annotations`
/// scenario. Notes are written the way a person writes them: press on a one-word paragraph, choose the entry of the
/// selection menu, type, add (`AskHumanWebUITests` has the writing itself).
///
/// The menus and buttons they look for are found by their English names, except in the one test that is about Chinese.
@MainActor
final class AskHumanAnnotationUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() async throws {
        continueAfterFailure = false
    }

    override func tearDown() async throws {
        if let run = testRun, run.totalFailureCount > 0, app != nil {
            let label = "failed-" + name.filter { $0.isLetter }
            shot(label)
            dumpTheTree(label)
        }
    }

    /// What the app showed at the failure, element by element, next to the screenshot (only when there is a folder for them).
    private func dumpTheTree(_ label: String) {
        guard let folder = ProcessInfo.processInfo.environment["AH_UI_SHOTS"], !folder.isEmpty else { return }
        let url = URL(fileURLWithPath: folder).appendingPathComponent("\(label).txt")
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? Data(app.debugDescription.utf8).write(to: url)
    }

    // MARK: helpers

    /// `webTimeout` is long because the simulator takes seconds to start web content the first time.
    @discardableResult
    private func launch(language: String = "en", scenario: String = "annotations", extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AHMock", "YES", "-AHScenario", scenario, "-AHLatency", "0.05", "-AHAutoAdvance", "NO", "-AHWebTimeout", "60",
            "-AppleLanguages", "(\(language))", "-AppleLocale", language == "en" ? "en_US" : "zh_CN",
        ] + extra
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

    private func gone(_ id: String, timeout: TimeInterval = 10) -> Bool {
        let expectation = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: element(id))
        return XCTWaiter().wait(for: [expectation], timeout: timeout) == .completed
    }

    /// Polls until the condition holds, for at most `timeout` seconds.
    private func eventually(_ timeout: TimeInterval = 15, _ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.3)
        }
        return condition()
    }

    private func shot(_ name: String, screenshot: XCUIScreenshot? = nil) {
        let screenshot = screenshot ?? XCUIScreen.main.screenshot()
        if let folder = ProcessInfo.processInfo.environment["AH_UI_SHOTS"], !folder.isEmpty {
            let url = URL(fileURLWithPath: folder).appendingPathComponent("\(name).png")
            try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? screenshot.pngRepresentation.write(to: url)
            return
        }
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    private func open(_ id: String) {
        requireElement("inbox-row-\(id)").tap()
        _ = requireElement("request-title")
    }

    private func back() {
        app.navigationBars.buttons.element(boundBy: 0).tap()
    }

    /// The one-word paragraph, whatever the page has put after it (the number of a note on it).
    private func word(_ text: String) -> XCUIElement {
        let pattern = NSRegularExpression.escapedPattern(for: text) + ".{0,3}"
        return app.staticTexts.matching(NSPredicate(format: "label MATCHES %@", pattern)).firstMatch
    }

    /// On the screen and not behind anything: what a person could press.
    private func visible(_ element: XCUIElement) -> Bool { element.exists && element.isHittable }

    /// Inside the part of the screen the message is read in: below the navigation bar and above the bar at the foot. The
    /// words of a web page that is taller than the screen are all in the accessibility tree, and the ones far down it
    /// can report themselves hittable; where they are is told by their frame.
    private func inReach(_ element: XCUIElement) -> Bool {
        guard element.exists else { return false }
        let window = app.windows.firstMatch.frame
        let frame = element.frame
        return frame.height > 0 && frame.minY > 110 && frame.maxY < window.height - 130
    }

    /// A line in the log of the run saying where a word is (the one thing a screenshot cannot say exactly).
    private func noteWhere(_ label: String, _ element: XCUIElement) {
        let frame = element.frame
        let window = app.windows.firstMatch.frame
        XCTContext.runActivity(named: String(
            format: "WHERE %@: exists=%@ hittable=%@ frame=%.0f,%.0f %.0fx%.0f window=%.0fx%.0f", label,
            element.exists ? "yes" : "no", element.isHittable ? "yes" : "no", frame.minX, frame.minY, frame.width, frame.height,
            window.width, window.height
        )) { _ in }
    }

    /// An entry of the selection menu (or of anything else that is up) by its title.
    private func entry(_ title: String) -> XCUIElement {
        for query in [app.menuItems, app.buttons, app.staticTexts, app.otherElements] {
            let found = query[title]
            if found.exists { return found }
        }
        return app.menuItems[title]
    }

    private func pollFor(_ title: String, seconds: TimeInterval) -> XCUIElement? {
        let deadline = Date().addingTimeInterval(seconds)
        while Date() < deadline {
            let found = entry(title)
            if found.exists { return found }
            Thread.sleep(forTimeInterval: 0.25)
        }
        return nil
    }

    /// Presses on a word until the menu of its selection shows `title` (see `AskHumanWebUITests.selectWord`).
    private func selectWord(_ word: XCUIElement, until title: String) -> XCUIElement? {
        for _ in 1...3 {
            word.press(forDuration: 1.2)
            if let found = pollFor(title, seconds: 8) { return found }
            word.tap()
            if let found = pollFor(title, seconds: 8) { return found }
            app.navigationBars.firstMatch.tap()
            Thread.sleep(forTimeInterval: 0.5)
        }
        return nil
    }

    private func waitForTheSheetToGo(file: StaticString = #filePath, line: UInt = #line) {
        let gone = NSPredicate(format: "exists == false")
        let wait = XCTNSPredicateExpectation(predicate: gone, object: element("annotation-field"))
        XCTAssertEqual(XCTWaiter().wait(for: [wait], timeout: 10), .completed, "the sheet is still up", file: file, line: line)
    }

    /// Writes a note on a one-word paragraph, as a person does.
    private func writeNote(on text: String, _ note: String, file: StaticString = #filePath, line: UInt = #line) {
        guard let add = selectWord(word(text), until: "Add annotation") else {
            XCTFail("the menu of \(text) has no entry for a note", file: file, line: line)
            return
        }
        add.tap()
        requireElement("annotation-field", timeout: 10, file: file, line: line).typeText(note)
        requireElement("annotation-commit", file: file, line: line).tap()
        waitForTheSheetToGo(file: file, line: line)
        // The page draws the note and tells the screen where it is.
        Thread.sleep(forTimeInterval: 0.8)
    }

    private func openTheList(file: StaticString = #filePath, line: UInt = #line) {
        requireElement("annotations-button", timeout: 10, file: file, line: line).tap()
        _ = requireElement("annotation-row-0", timeout: 10, file: file, line: line)
    }

    private func scrollToTop() {
        for _ in 0..<12 { app.swipeDown(velocity: .fast) }
        Thread.sleep(forTimeInterval: 0.5)
    }

    // MARK: HTML preview selection

    // The inline fixture wraps on a phone. Press the first line so the menu applies to a word.
    func testInlineWebSelection() {
        launch(scenario: "htmlAnnotations", extra: ["-AHOpen", "req-html", "-AHWebMarkdown", "YES"])
        let preview = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "点击右上角展开")).firstMatch
        XCTAssertTrue(preview.waitForExistence(timeout: 14))
        shot("inline-start")
        preview.coordinate(withNormalizedOffset: CGVector(dx: 0.38, dy: 0.25)).press(forDuration: 1.2)
        guard let add = pollFor("Add annotation", seconds: 3) else { return XCTFail("Missing inline annotation menu") }
        shot("inline-menu")
        add.tap()
        let field = requireElement("html-note-field", timeout: 8)
        shot("inline-editor")
        field.tap()
        field.typeText("Inline feedback")
        requireElement("html-note-save").tap()
        XCTAssertTrue(element("html-tool-browse").waitForExistence(timeout: 5))
        shot("inline-saved")
        let full = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "内联卡片预览")).firstMatch
        XCTAssertTrue(full.waitForExistence(timeout: 6))
        full.press(forDuration: 1.2)
        guard let another = pollFor("Add annotation", seconds: 3) else { return XCTFail("Missing expanded preview annotation menu") }
        shot("full-menu")
        another.tap()
        _ = requireElement("html-note-field", timeout: 6)
        shot("full-editor")
    }

    func testFileWebSelection() {
        launch(scenario: "htmlAnnotations", extra: ["-AHOpen", "req-html", "-AHWebMarkdown", "YES"])
        requireElement("asset-file-asset-html").tap()
        let copy = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "支持无限量云端同步")).firstMatch
        XCTAssertTrue(copy.waitForExistence(timeout: 6))
        copy.press(forDuration: 1.2)
        guard let add = pollFor("Add annotation", seconds: 3) else { return XCTFail("Missing file annotation menu") }
        shot("file-menu")
        add.tap()
        // The attachment sheet applies its identifier to the entire file preview.
        let field = app.textFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 6))
        shot("file-editor")
        field.typeText("File feedback")
        app.buttons["Done"].tap()
        XCTAssertTrue(field.waitForNonExistence(timeout: 5))
        shot("file-saved")
    }

    // MARK: HTML theme colours

    private func launchTokenPreviews() {
        launch(scenario: "htmlAnnotations", extra: [
            "-AHOpen", "req-html-tokens", "-AHWebMarkdown", "YES", "-AHDarkAppearance", "YES",
        ])
        XCTAssertTrue(barButtons("Automatic banner").firstMatch.waitForExistence(timeout: 30))
    }

    private func assertBanner(_ label: String, onPaper: Bool, shotName: String) throws {
        let banner = barButtons(label).firstMatch
        XCTAssertTrue(banner.waitForExistence(timeout: 15))
        let window = app.windows.firstMatch
        let frame = banner.frame.offsetBy(dx: -window.frame.minX, dy: -window.frame.minY)
        XCTAssertGreaterThan(frame.width, 150)
        let screenshot = window.screenshot()
        shot(shotName, screenshot: screenshot)
        let image = screenshot.image
        let pixels = try XCTUnwrap(image.cgImage)
        let bounds = CGRect(x: 0, y: 0, width: pixels.width, height: pixels.height)

        // Convert window points to image pixels and read each patch as one sRGB pixel.
        func sample(_ x: CGFloat, _ y: CGFloat) throws -> (r: Int, g: Int, b: Int) {
            let patch = CGRect(x: x - 2, y: y - 2, width: 4, height: 4)
                .applying(CGAffineTransform(scaleX: image.scale, y: image.scale)).integral.intersection(bounds)
            let crop = try XCTUnwrap(pixels.cropping(to: patch))
            let bitmap = try XCTUnwrap(CGContext(
                data: nil, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.premultipliedLast.rawValue
            ))
            bitmap.draw(crop, in: CGRect(x: 0, y: 0, width: 1, height: 1))
            let bytes = bitmap.data!.assumingMemoryBound(to: UInt8.self)
            return (Int(bytes[0]), Int(bytes[1]), Int(bytes[2]))
        }

        // Sample the right padding and the centre of the 20px swatch inset 24px from the right.
        let fill = try sample(frame.maxX - 12, frame.midY)
        XCTAssertTrue(fill.b > 200 && fill.b > fill.r + 120 && fill.b > fill.g + 60, "\(label) lost --primary: \(fill)")
        let orange = try sample(frame.maxX - 34, frame.midY)
        // The green channel of --orange is 159 in the dark palette and 85 in the light palette.
        XCTAssertTrue(orange.r > 220 && orange.g > 130 && orange.g < 190 && orange.b < 50,
                      "\(label) expected dark --orange, got \(orange)")
        let canvas = try sample(frame.midX, frame.maxY + 100)
        if onPaper {
            XCTAssertGreaterThan(min(canvas.r, canvas.g, canvas.b), 235, "Expected white paper, got \(canvas)")
        } else {
            XCTAssertLessThan(max(canvas.r, canvas.g, canvas.b), 90, "Expected the dark message surface, got \(canvas)")
        }
    }

    func testExpandedAutomaticPreviewKeepsTheDarkThemeAndPrimaryColour() throws {
        launchTokenPreviews()
        barButtons("Expand").element(boundBy: 0).tap()
        requireElement("html-tool-browse")
        try assertBanner("Automatic banner", onPaper: false, shotName: "tokens-automatic-dark")
    }

    func testExpandedManualPreviewHasThePrimaryColourOnWhitePaper() throws {
        launchTokenPreviews()
        sourceSwitches("Preview HTML").firstMatch.tap()
        XCTAssertTrue(barButtons("Manual banner").firstMatch.waitForExistence(timeout: 15))
        barButtons("Expand").element(boundBy: 1).tap()
        requireElement("html-tool-browse")
        try assertBanner("Manual banner", onPaper: true, shotName: "tokens-manual-paper")
    }

    func testHtmlAttachmentHasThePrimaryColourOnWhitePaper() throws {
        launchTokenPreviews()
        let file = element("asset-file-asset-html-tokens")
        if !visible(file) { app.swipeUp() }
        requireElement("asset-file-asset-html-tokens").tap()
        requireElement("asset-close")
        try assertBanner("File banner", onPaper: true, shotName: "tokens-attachment-paper")
    }

    // MARK: the bar over an auto HTML preview

    /// The buttons of the bars the page puts over its previews, by name (the page is in English in these tests).
    private func barButtons(_ name: String) -> XCUIElementQuery {
        app.buttons.matching(NSPredicate(format: "label == %@", name))
    }

    /// The source button is a toggle (pressed while the source is up), which the accessibility tree has as a switch
    /// whose value is 0 or 1.
    private func sourceSwitches(_ name: String) -> XCUIElementQuery {
        app.switches.matching(NSPredicate(format: "label == %@", name))
    }

    /// `req-html-run` has three previews in a row, then one taller than the screen. Each has its own quiet line over it
    /// (docs/specs/html-annotations.md §7.2): the buttons are as big as a finger needs, and line up at the right edge.
    func testARunOfPreviewsHasOneQuietBarOverEach() {
        launch(scenario: "htmlAnnotations", extra: ["-AHOpen", "req-html-run", "-AHWebMarkdown", "YES"])
        XCTAssertTrue(barButtons("Expand").element(boundBy: 0).waitForExistence(timeout: 30), "the first bar did not appear")
        XCTAssertTrue(eventually { barButtons("Expand").count == 4 }, "the four previews do not have four bars")
        XCTAssertEqual(sourceSwitches("Show HTML source").count, 4, "the source button is not on every bar")
        for name in ["Annotate", "Expand", "Copy"] {
            XCTAssertEqual(barButtons(name).count, 4, "\(name) is not on every bar")
        }
        let first = barButtons("Expand").element(boundBy: 0).frame
        XCTAssertGreaterThanOrEqual(first.width, 39.5, "a button is narrower than a finger")
        XCTAssertGreaterThanOrEqual(first.height, 35.5, "a button is lower than a finger")
        let edges = (0..<3).map { barButtons("Copy").element(boundBy: $0).frame.maxX }
        XCTAssertLessThan((edges.max() ?? 0) - (edges.min() ?? 0), 1, "the bars do not end at the same edge")
        shot("preview-bars")
    }

    /// With no frame to say where a preview ends, a bar has to sit clearly nearer to the preview under it than to the
    /// content above it, or in a run of previews it reads as the foot of the one over it (docs/specs/html-annotations.md
    /// §7.2): the space over a bar, from the end of the preview above, is at least twice the space under it, down to the
    /// first line of its own preview.
    func testABarSitsNearerToItsOwnPreviewThanToTheOneAboveIt() {
        launch(scenario: "htmlAnnotations", extra: ["-AHOpen", "req-html-run", "-AHWebMarkdown", "YES"])
        XCTAssertTrue(eventually(30) { barButtons("Expand").count == 4 })
        let captions = app.staticTexts.matching(NSPredicate(format: "label == %@", "HTML preview"))
        XCTAssertTrue(eventually(10) { captions.count == 4 }, "the four bars do not have a caption each")
        // The pages themselves are the elements of that name that are not text; the nearest one over a bar is the preview above it.
        let pages = app.otherElements.matching(NSPredicate(format: "label == %@", "HTML preview")).allElementsBoundByIndex.map(\.frame)
        // The second and the third preview start with a line of text, and have a preview over their bar.
        for (index, line) in [(1, "各模块覆盖率"), (2, "收到")] {
            let caption = captions.element(boundBy: index).frame
            let first = app.staticTexts[line].firstMatch
            XCTAssertTrue(first.exists, "the first line of preview \(index + 1) is not there")
            let ends = pages.filter { $0.maxY <= caption.minY }.map(\.maxY)
            XCTAssertFalse(ends.isEmpty, "there is no preview over the bar \(index + 1)")
            let over = caption.minY - (ends.max() ?? 0)
            let under = first.frame.minY - caption.maxY
            XCTContext.runActivity(named: String(format: "BAR %d: over %.1f, under %.1f", index + 1, over, under)) { _ in }
            XCTAssertGreaterThanOrEqual(over, 2 * under, String(
                format: "the bar of preview %d is as near to the preview above as to its own (over %.1f, under %.1f)", index + 1, over, under
            ))
        }
        shot("preview-bars-spacing")
    }

    /// A bar is a line of the message: it goes with the text, and nothing of it stays on the screen while the preview
    /// under it (taller than the screen) is read. The tree has the elements that are off the screen too, with their
    /// frames, so the bar is followed up to the top of the page and past it.
    func testTheBarOfATallPreviewGoesWithTheText() {
        launch(scenario: "htmlAnnotations", extra: ["-AHOpen", "req-html-run", "-AHWebMarkdown", "YES"])
        XCTAssertTrue(eventually(30) { barButtons("Expand").count == 4 })
        let tall = barButtons("Expand").element(boundBy: 3)
        let start = tall.frame.minY
        var passed = false
        for step in 1...16 {
            app.swipeUp(velocity: .slow)
            Thread.sleep(forTimeInterval: 0.4)
            // About where the preview is being read, in the middle of the screen.
            if step == 4 { shot("preview-bar-tall-read") }
            if tall.frame.maxY < 110 { passed = true; break }
        }
        XCTAssertTrue(passed, "the bar stayed on the screen while the preview was read")
        XCTAssertFalse(inReach(tall), "the bar is still where the message is read")
        XCTAssertLessThan(tall.frame.minY, start, "the bar did not go up with the text")
    }

    /// Expand opens the preview in the full-screen view, and so does Annotate (with the element tool up, which the
    /// screenshot shows: the dock has no state a test can read).
    func testTheButtonsOfTheBarOpenTheFullScreenView() {
        launch(scenario: "htmlAnnotations", extra: ["-AHOpen", "req-html-run", "-AHWebMarkdown", "YES"])
        let expand = barButtons("Expand").element(boundBy: 0)
        XCTAssertTrue(expand.waitForExistence(timeout: 30))
        expand.tap()
        XCTAssertTrue(element("html-tool-browse").waitForExistence(timeout: 10), "Expand did not open the preview")
        shot("preview-expanded")
        app.buttons["Close"].tap()
        XCTAssertTrue(gone("html-tool-browse"), "the full-screen view did not close")
        let annotate = barButtons("Annotate").element(boundBy: 0)
        XCTAssertTrue(annotate.waitForExistence(timeout: 10))
        annotate.tap()
        XCTAssertTrue(element("html-tool-element").waitForExistence(timeout: 10), "Annotate did not open the preview")
        shot("preview-annotate")
    }

    /// The source button swaps a preview for its source and back, and the button says which way it goes.
    func testTheSourceButtonSwitchesAPreviewToItsSource() {
        launch(scenario: "htmlAnnotations", extra: ["-AHOpen", "req-html-run", "-AHWebMarkdown", "YES"])
        let source = sourceSwitches("Show HTML source").element(boundBy: 0)
        XCTAssertTrue(source.waitForExistence(timeout: 30))
        XCTAssertEqual(source.value as? String, "0", "the source is up before it was asked for")
        source.tap()
        let code = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", ".kpis")).firstMatch
        XCTAssertTrue(code.waitForExistence(timeout: 6), "the source did not appear")
        shot("preview-source")
        let back = sourceSwitches("Show HTML preview").element(boundBy: 0)
        XCTAssertTrue(back.exists, "the button does not offer the preview")
        XCTAssertEqual(back.value as? String, "1", "the button is not pressed while the source is up")
        back.tap()
        XCTAssertTrue(eventually(8) { !code.exists }, "the source is still there")
        XCTAssertEqual(sourceSwitches("Show HTML source").count, 4, "the button does not offer the source again")
    }

    /// A note written on a preview is on its Annotate button, in its name and as a number.
    func testAnnotateSaysHowManyNotesItsPreviewHas() {
        launch(scenario: "htmlAnnotations", extra: ["-AHOpen", "req-html", "-AHWebMarkdown", "YES"])
        XCTAssertTrue(barButtons("Annotate").element(boundBy: 0).waitForExistence(timeout: 30))
        XCTAssertEqual(barButtons("Annotate (1)").count, 0, "the button has a count before any note")
        let preview = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "点击右上角展开")).firstMatch
        XCTAssertTrue(preview.waitForExistence(timeout: 14))
        preview.coordinate(withNormalizedOffset: CGVector(dx: 0.38, dy: 0.25)).press(forDuration: 1.2)
        // The first press after a cold start of the simulator can take a while to raise its menu.
        guard let add = pollFor("Add annotation", seconds: 8) else { return XCTFail("Missing inline annotation menu") }
        add.tap()
        let field = requireElement("html-note-field", timeout: 8)
        field.tap()
        field.typeText("A note")
        requireElement("html-note-save").tap()
        XCTAssertTrue(element("html-tool-browse").waitForExistence(timeout: 5))
        app.buttons["Close"].tap()
        let said = eventually(8) { barButtons("Annotate (1)").count == 1 }
        shot("preview-count")
        XCTAssertTrue(said, "the button does not say that its preview has a note")
    }

    // MARK: the bar's button

    func testTheBarHasNoAnnotationsButtonUntilANoteIsWritten() {
        launch()
        open("req-notes")
        XCTAssertTrue(word("Redis").waitForExistence(timeout: 60), "the page is drawn")
        XCTAssertFalse(element("annotations-button").exists, "nothing is written yet")

        writeNote(on: "Redis", "Does it survive a restart?")
        let button = requireElement("annotations-button", timeout: 10)
        XCTAssertEqual(button.label, "Annotations · 1", "the button says how many notes there are")
        shot("50-bar-button")

        // Taking the note away takes the button away with it.
        let edit = selectWord(word("Redis"), until: "Edit annotation")
        XCTAssertNotNil(edit, "a word with a note offers to edit it")
        edit?.tap()
        requireElement("annotation-delete", timeout: 10).tap()
        waitForTheSheetToGo()
        XCTAssertTrue(gone("annotations-button"), "no notes, no button")
    }

    // MARK: the list

    func testTheListHasTheNotesInTheOrderOfTheirPassages() {
        launch()
        open("req-notes")
        XCTAssertTrue(word("Redis").waitForExistence(timeout: 60), "the page is drawn")
        // Written the other way round: the list follows the message, not the order of writing.
        writeNote(on: "Memcached", "Is it simpler to run?")
        writeNote(on: "Redis", "Does it survive a restart?")

        openTheList()
        let first = element("annotation-row-0"), second = element("annotation-row-1")
        XCTAssertTrue(second.exists, "two notes, two rows")
        XCTAssertTrue(first.label.contains("Redis") && first.label.contains("Does it survive a restart?"), "first: \(first.label)")
        XCTAssertTrue(second.label.contains("Memcached") && second.label.contains("Is it simpler to run?"), "second: \(second.label)")
        XCTAssertTrue(app.navigationBars["Annotations · 2"].exists, "the title counts the notes")
        shot("51-list")

        requireElement("annotation-list-done").tap()
        XCTAssertTrue(gone("annotation-row-0"), "Done puts the list away")
        XCTAssertEqual(element("annotations-button").label, "Annotations · 2")
    }

    /// A row leads back to its passage, which is out of sight from the top of a message taller than the screen.
    func testATapOnARowGoesBackToThePassage() {
        launch()
        open("req-notes-tall")
        XCTAssertTrue(word("Alpha").waitForExistence(timeout: 60), "the page is drawn")

        // The last paragraph is a long way down: go there, write on it, and come back to the top.
        noteWhere("Omega at the top", word("Omega"))
        var swipes = 0
        while !inReach(word("Omega")), swipes < 18 {
            app.swipeUp(velocity: .slow)
            swipes += 1
        }
        noteWhere("Omega after \(swipes) swipes", word("Omega"))
        XCTAssertTrue(inReach(word("Omega")), "the last paragraph is within reach after \(swipes) swipes")
        writeNote(on: "Omega", "Is this really the end?")
        scrollToTop()
        noteWhere("Omega back at the top", word("Omega"))
        XCTAssertFalse(inReach(word("Omega")), "from the top the passage is out of sight")
        shot("52-passage-out-of-sight")

        openTheList()
        element("annotation-row-0").tap()
        XCTAssertTrue(gone("annotation-row-0"), "the list leaves")
        XCTAssertTrue(eventually(20) { inReach(word("Omega")) }, "the screen scrolled to the passage")
        noteWhere("Omega revealed", word("Omega"))
        // Not at the very top (it was not there) and not under the bar: in the upper part of what can be seen.
        let frame = word("Omega").frame
        let window = app.windows.firstMatch.frame
        XCTAssertGreaterThan(frame.minY, 80, "the passage is below the navigation bar")
        XCTAssertLessThan(frame.midY, window.height * 0.65, "and well clear of the bar at the bottom")
        shot("53-passage-revealed")
    }

    func testSwipingARowDeletesTheNoteAndEditingGoesToTheEditor() {
        launch()
        open("req-notes")
        XCTAssertTrue(word("Redis").waitForExistence(timeout: 60), "the page is drawn")
        writeNote(on: "Redis", "Does it survive a restart?")
        writeNote(on: "Memcached", "Is it simpler to run?")

        openTheList()
        element("annotation-row-0").swipeLeft()
        let delete = app.buttons["Delete"]
        XCTAssertTrue(delete.waitForExistence(timeout: 5), "a swipe to the left offers Delete")
        XCTAssertTrue(app.buttons["Edit"].exists, "and Edit")
        shot("54-swipe-actions")
        delete.tap()
        XCTAssertTrue(app.navigationBars["Annotations · 1"].waitForExistence(timeout: 5), "one note is left")
        XCTAssertTrue(element("annotation-row-0").label.contains("Memcached"), "and it is the other one")
        XCTAssertFalse(element("annotation-row-1").exists)

        // Edit: the list goes, the editor comes, on that note.
        element("annotation-row-0").swipeLeft()
        let edit = app.buttons["Edit"]
        XCTAssertTrue(edit.waitForExistence(timeout: 5))
        edit.tap()
        let field = requireElement("annotation-field", timeout: 15)
        XCTAssertEqual(field.value as? String, "Is it simpler to run?", "the editor has the note as it was written")
        field.tap()
        field.typeText(" And to monitor?")
        requireElement("annotation-commit").tap()
        waitForTheSheetToGo()
        XCTAssertFalse(element("annotation-row-0").exists, "the list does not come back by itself")
        XCTAssertEqual(element("annotations-button").label, "Annotations · 1")

        openTheList()
        XCTAssertTrue(element("annotation-row-0").label.contains("Is it simpler to run? And to monitor?"), "the change was kept")
    }

    func testDeletingTheLastNoteFromTheListClosesIt() {
        launch()
        open("req-notes")
        XCTAssertTrue(word("Redis").waitForExistence(timeout: 60), "the page is drawn")
        writeNote(on: "Redis", "Does it survive a restart?")

        openTheList()
        element("annotation-row-0").swipeLeft()
        let delete = app.buttons["Delete"]
        XCTAssertTrue(delete.waitForExistence(timeout: 5))
        delete.tap()
        XCTAssertTrue(gone("annotation-row-0"), "nothing is left to list")
        XCTAssertTrue(gone("annotation-list-done"), "the sheet went with the last note")
        XCTAssertTrue(gone("annotations-button"), "and so did the button")
    }

    // MARK: staying with the form

    func testNotesStayWhenTheRequestIsLeftAndOpenedAgain() {
        launch()
        open("req-notes")
        XCTAssertTrue(word("Redis").waitForExistence(timeout: 60), "the page is drawn")
        writeNote(on: "Redis", "Does it survive a restart?")

        back()
        requireElement("inbox-row-req-notes").tap()
        let button = requireElement("annotations-button", timeout: 20)
        XCTAssertEqual(button.label, "Annotations · 1", "the note is part of the draft")
        // The page draws it again too: the word offers to edit it.
        XCTAssertTrue(word("Redis").waitForExistence(timeout: 60), "the page is drawn again")
        XCTAssertNotNil(selectWord(word("Redis"), until: "Edit annotation"), "the passage is a note again")
        app.navigationBars.firstMatch.tap()
    }

    /// A message the phone cannot select in (drawn as plain text) offers no way to write a note, but the notes that are
    /// in the form stay, are listed, and are sent: the way to them is still there.
    func testNotesOfAMessageDrawnAsPlainTextStayReachable() {
        launch(extra: ["-AHOpen", "req-notes-plain", "-AHNotes", "1"])
        _ = requireElement("request-title")
        let button = requireElement("annotations-button", timeout: 30)
        XCTAssertEqual(button.label, "Annotations · 1")
        button.tap()
        let row = requireElement("annotation-row-0", timeout: 10)
        XCTAssertTrue(row.label.contains("Note 1"), row.label)
        shot("55-list-of-a-plain-message")
        // There is no passage to go to on a page that is not there: the tap only closes the list.
        row.tap()
        XCTAssertTrue(gone("annotation-row-0"), "the list leaves")
        XCTAssertTrue(element("annotations-button").exists, "the notes are still in the form")
    }

    // MARK: sending

    func testQuestionBodyAnnotationEnablesSendOnAMixedPage() {
        launch(scenario: "sessionPageMixed", extra: ["-AHOpen", "req-session-question", "-AHWebMarkdown", "YES"])
        XCTAssertTrue(word("Juniper").waitForExistence(timeout: 60))
        XCTAssertTrue(word("Cedar").waitForExistence(timeout: 60))
        let send = requireElement("send-button")
        XCTAssertFalse(send.isEnabled)
        writeNote(on: "Cedar", "Why this change?")
        XCTAssertTrue(send.isEnabled)
        XCTAssertTrue(requireElement("answered-count").label.contains("0/1"))
        send.tap()
        _ = requireElement("filter-menu")
        app.tabBars.buttons["History"].tap()
        requireElement("history-row-req-session-question").tap()
        XCTAssertTrue(app.staticTexts["Why this change?"].waitForExistence(timeout: 10))
    }

    func testTheNotesAreInTheHistoryOfTheAnsweredRequest() {
        launch()
        open("req-notes")
        XCTAssertTrue(word("Redis").waitForExistence(timeout: 60), "the page is drawn")
        writeNote(on: "Redis", "Does it survive a restart?")

        requireElement("option-0-0").tap()
        let send = requireElement("send-button", timeout: 15)
        XCTAssertTrue(send.isEnabled, "the notes do not stop an answer")
        send.tap()
        // After a send the app goes back to the list by itself (when the finish overtakes the "sending" state of the mock the
        // page stays on its banner, and the way back is the button).
        if !element("filter-menu").waitForExistence(timeout: 8) { back() }
        XCTAssertTrue(element("filter-menu").waitForExistence(timeout: 10), "back at the list")

        app.tabBars.buttons["History"].tap()
        requireElement("history-row-req-notes").tap()
        XCTAssertTrue(app.staticTexts["Annotations · 1"].waitForExistence(timeout: 10), "the note section is there")
        XCTAssertTrue(app.staticTexts["Does it survive a restart?"].exists, "with what was written")
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "Redis")).firstMatch.exists, "and the passage")
        shot("56-history")
    }

    // MARK: Chinese

    func testTheListSpeaksChinese() {
        launch(language: "zh-Hans", extra: ["-AHOpen", "req-notes-plain", "-AHNotes", "2"])
        _ = requireElement("request-title")
        let button = requireElement("annotations-button", timeout: 30)
        XCTAssertEqual(button.label, "附注 · 2 条")
        button.tap()
        _ = requireElement("annotation-row-1", timeout: 10)
        XCTAssertTrue(app.navigationBars["附注 · 2 条"].exists, "the title is in Chinese")
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "左滑可编辑或删除")).firstMatch.exists, "so is the hint")
        shot("57-list-zh")
    }
}

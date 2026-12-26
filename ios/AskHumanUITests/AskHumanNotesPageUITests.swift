import XCTest

@MainActor
final class AskHumanNotesPageUITests: XCTestCase {
    private let app = XCUIApplication()
    private var field: XCUIElement { app.textViews["answer-text-0"] }
    private var keyboard: XCUIElement { app.keyboards.firstMatch }
    private var done: XCUIElement { element("note-reply-done") }

    override func setUp() async throws { continueAfterFailure = false }

    private func launch(_ scenario: String = "notesPage", latency: String = "0.05", inbox: Bool = false,
                        autoAdvance: Bool = false, language: String = "en", extra: [String] = []) {
        app.launchArguments = [
            "-AHMock", "YES", "-AHScenario", scenario, "-AHLatency", latency,
            "-AHAutoAdvance", autoAdvance ? "YES" : "NO",
            "-AHWebMarkdown", "NO", "-AppleLanguages", "(\(language))", "-AppleLocale", language == "en" ? "en_US" : "zh_CN"
        ] + (inbox ? [] : ["-AHOpen", "req-note-group-1"]) + extra
        app.launch()
        let initial = inbox ? inboxGroup : element("note-action")
        XCTAssertTrue(initial.waitForExistence(timeout: 10))
    }

    private func element(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    private func card(_ name: String, _ number: Int) -> XCUIElement {
        element("note-\(name)-req-note-group-\(number)")
    }

    private func action(_ title: String) -> XCUIElement {
        let button = app.buttons.matching(identifier: "note-action")
            .matching(NSPredicate(format: "label == %@", title)).firstMatch
        XCTAssertTrue(button.waitForExistence(timeout: 5), title)
        return button
    }

    /// Bring a card control clear of the fixed bars before tapping it.
    private func tap(_ control: XCUIElement) {
        let page = app.scrollViews.firstMatch
        for _ in 0..<6 {
            let top = app.navigationBarBottom ?? 0
            // Stay clear of the bar: the page fades out under it.
            let foot = app.buttons.matching(NSPredicate(format: "identifier IN %@", ["note-action", "note-reply-done", "add-todo-button"])).firstMatch.frame.minY - 12
            if control.exists, control.isHittable, control.frame.midY > top, control.frame.midY < foot {
                control.tap()
                return
            }
            if control.exists && control.frame.midY < top { page.swipeDown(velocity: .slow) }
            else { page.swipeUp(velocity: .slow) }
        }
        XCTFail("Could not reach \(control)")
    }

    /// The frame of `control` once it has stopped moving.
    private func settledFrame(_ control: XCUIElement) -> CGRect {
        var last = control.frame
        for _ in 0..<20 {
            _ = element("never-exists").waitForExistence(timeout: 0.3)
            let now = control.frame
            if now == last { return now }
            last = now
        }
        return last
    }

    private func shot(_ name: String) throws {
        let screenshot = XCUIScreen.main.screenshot()
        let filename = "notegroup-en-\(name)"
        if let folder = ProcessInfo.processInfo.environment["AH_UI_SHOTS"], !folder.isEmpty {
            let directory = URL(fileURLWithPath: folder)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try screenshot.pngRepresentation.write(to: directory.appendingPathComponent(filename + ".png"))
        } else {
            let attachment = XCTAttachment(screenshot: screenshot)
            attachment.name = filename
            attachment.lifetime = .keepAlways
            add(attachment)
        }
    }

    private var inboxGroup: XCUIElement { element("inbox-row-req-note-group-1") }

    /// Reveal the actions without crossing the full-swipe threshold.
    private func revealInboxActions() {
        let start = inboxGroup.coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: 0.5))
        let end = inboxGroup.coordinate(withNormalizedOffset: CGVector(dx: 0.48, dy: 0.5))
        start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .slow, thenHoldForDuration: 0.1)
    }

    private func assertInboxClearedOfNotes() {
        let rows = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH %@", "inbox-row-req-note-group-"))
        XCTAssertTrue(rows.firstMatch.waitForNonExistence(timeout: 10))
        XCTAssertTrue(element("inbox-row-req-migration").exists)
    }

    private var reportLanguage: String { ProcessInfo.processInfo.environment["AH_UI_LANG"] ?? "en" }
    private var chineseReports: Bool { reportLanguage == "zh-Hans" }

    private func launchReportScene(_ scene: String) {
        app.launchArguments = [
            "-AHMock", "YES", "-AHScenario", "notesPage", "-AHAwayReportScene", scene,
            "-AHLatency", "0.05", "-AHWebMarkdown", "NO", "-AHAutoAdvance", "NO",
            "-AppleLanguages", "(\(reportLanguage))", "-AppleLocale", chineseReports ? "zh_CN" : "en_US"
        ]
        app.launch()
    }

    private func captureReport(_ name: String) throws {
        if let folder = ProcessInfo.processInfo.environment["AH_UI_SHOTS"] {
            let file = URL(fileURLWithPath: folder).appendingPathComponent("\(name).png")
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: file)
        }
    }

    func testAwayReportHasAMoonChipInTheGroup() throws {
        launchReportScene("group")
        XCTAssertTrue(inboxGroup.waitForExistence(timeout: 10))
        inboxGroup.tap()
        let time = card("card-time", 3)
        XCTAssertTrue(time.waitForExistence(timeout: 5))
        if !time.isHittable { app.scrollViews.firstMatch.swipeUp() }
        let chip = app.staticTexts[chineseReports ? "离开汇报" : "Away report"]
        XCTAssertTrue(chip.isHittable, "The report has its own visible card heading")
        try captureReport("group")
    }

    func testSingleAwayReportLabelsTheRowAndTheMessage() throws {
        launchReportScene("single")
        let row = element("inbox-row-req-note-group-3")
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        let flag = row.label
        row.tap()
        let chip = app.staticTexts[chineseReports ? "离开汇报 · 无需回复" : "Away report · no reply needed"]
        XCTAssertTrue(chip.waitForExistence(timeout: 5), "The single report explains that no reply is needed")
        XCTAssertTrue(flag.contains(chineseReports ? "离开汇报" : "Away report"), flag)
        try captureReport("single")
    }

    /// A question puts both counts above its preview. A row of notes keeps its tags below the preview.
    private func assertReportPrecedesNotes(in row: XCUIElement, abovePreview: Bool) throws {
        let image = try XCTUnwrap(row.screenshot().image.cgImage)
        let bitmap = try XCTUnwrap(CGContext(data: nil, width: image.width, height: image.height, bitsPerComponent: 8,
            bytesPerRow: image.width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.premultipliedLast.rawValue))
        bitmap.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        let bytes = bitmap.data!.assumingMemoryBound(to: UInt8.self)
        for y in 0..<image.height {
            var foundReport = false
            for x in 0..<image.width {
                let offset = y * bitmap.bytesPerRow + x * 4
                let r = Int(bytes[offset]), g = Int(bytes[offset + 1]), b = Int(bytes[offset + 2])
                func near(_ red: Int, _ green: Int, _ blue: Int) -> Bool {
                    abs(r - red) <= 4 && abs(g - green) <= 4 && abs(b - blue) <= 4
                }
                if near(179, 98, 10) || near(247, 194, 122) { foundReport = true }
                if foundReport && (near(20, 99, 117) || near(135, 212, 230)) {
                    XCTAssertEqual(y < image.height / 2, abovePreview, "Report and note at y=\(y) of \(image.height)")
                    return
                }
            }
        }
        XCTFail("Expected an amber report tag to the left of a teal note tag")
    }

    func testAwayReportAndNotesHaveSeparateFoldedRowTags() throws {
        launchReportScene("group")
        XCTAssertTrue(inboxGroup.waitForExistence(timeout: 10))
        let spokenTags = chineseReports ? "离开汇报 留言 ×2:" : "Away report Notes ×2:"
        XCTAssertEqual(inboxGroup.label.components(separatedBy: spokenTags).count, 2, inboxGroup.label)
        try assertReportPrecedesNotes(in: inboxGroup, abovePreview: false)
        try captureReport("folded")
    }

    func testAwayReportAndNotesHaveSeparateMixedRowTags() throws {
        launchReportScene("mixed")
        XCTAssertTrue(inboxGroup.waitForExistence(timeout: 10))
        let spokenTags = chineseReports ? "+1 离开汇报 +2 留言:" : "+1 away report +2 notes:"
        XCTAssertEqual(inboxGroup.label.components(separatedBy: spokenTags).count, 2, inboxGroup.label)
        XCTAssertTrue(inboxGroup.label.contains("Should I apply the retry change?"), inboxGroup.label)
        try assertReportPrecedesNotes(in: inboxGroup, abovePreview: true)
        try captureReport("mixed")
    }

    func testInboxRowShowsTheNewestPreviewUnreadDotAndOpensTheNewestSlot() throws {
        launch(inbox: true)
        XCTAssertTrue(inboxGroup.label.contains("3 notes"))
        XCTAssertFalse(inboxGroup.label.contains("×"))
        XCTAssertTrue(inboxGroup.label.contains("Unread"))
        XCTAssertTrue(inboxGroup.label.contains("Conclusion: this is intended"))
        XCTAssertFalse(element("inbox-row-req-note-group-2").exists)
        XCTAssertFalse(element("inbox-row-req-note-group-3").exists)
        try shot("inbox-group")
        inboxGroup.tap()
        _ = action("All received")
        XCTAssertTrue(card("slot", 1).exists)
        XCTAssertTrue(card("slot", 2).exists)
        XCTAssertFalse(card("slot", 3).exists)
        XCTAssertTrue(field.exists)
        XCTAssertFalse(keyboard.exists)
    }

    func testInboxSwipeAcknowledgesTheWholeRow() throws {
        launch(inbox: true)
        revealInboxActions()
        let receive = element("swipe-receive-req-note-group-1")
        XCTAssertTrue(receive.waitForExistence(timeout: 5))
        XCTAssertEqual(receive.label, "All received")
        try shot("inbox-receive")
        receive.tap()
        assertInboxClearedOfNotes()
    }

    func testAnInboxRowWithADraftKeepsItsReplyAndHasNoReceiveSwipe() throws {
        launch()
        tap(card("slot", 2))
        field.typeText("Leave this reply here")
        done.tap()
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(inboxGroup.waitForExistence(timeout: 5))
        XCTAssertTrue(inboxGroup.label.contains("Draft"))
        try shot("inbox-draft")
        revealInboxActions()
        XCTAssertFalse(element("swipe-receive-req-note-group-1").exists)
        // A row with no action to reveal lets the drag end as a press on it, which opens the page; the reply is where
        // it was left either way.
        if inboxGroup.exists { inboxGroup.tap() }
        XCTAssertTrue(card("bubble", 2).waitForExistence(timeout: 5))
        XCTAssertTrue(card("bubble", 2).label.contains("Leave this reply here"))
    }

    func testInboxArrivalUpdatesTheSameRowsCountAndPreview() throws {
        launch(inbox: true, extra: ["-AHNoteArrivalDelay", "10"])
        XCTAssertTrue(inboxGroup.label.contains("3 notes"))
        let updated = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label CONTAINS %@", "4 notes"), object: inboxGroup)
        XCTAssertEqual(XCTWaiter.wait(for: [updated], timeout: 15), .completed)
        XCTAssertTrue(inboxGroup.label.contains("The timeout review is ready."))
        XCTAssertFalse(element("inbox-row-req-note-group-5").exists)
        try shot("inbox-arrival")
    }

    func testOfflineInboxSwipeRemovesAllRowMembersForNow() throws {
        launch(inbox: true, extra: ["-AHLink", "macOffline"])
        revealInboxActions()
        let remove = element("swipe-remove-req-note-group-1")
        XCTAssertTrue(remove.waitForExistence(timeout: 5))
        XCTAssertEqual(remove.label, "Remove for now")
        XCTAssertFalse(element("swipe-receive-req-note-group-1").exists)
        try shot("inbox-offline")
        remove.tap()
        assertInboxClearedOfNotes()
    }

    func testCardsAndDefaultSlotOpenAtTheTopWithoutAKeyboard() throws {
        launch()
        _ = action("All received")
        let times = (1...3).map { card("card-time", $0) }
        XCTAssertLessThan(times[0].frame.minY, times[1].frame.minY)
        XCTAssertLessThan(times[1].frame.minY, times[2].frame.minY)
        for number in 1...3 { XCTAssertTrue(card("card-received", number).exists) }
        XCTAssertTrue(card("slot", 1).exists)
        XCTAssertTrue(card("slot", 2).exists)
        XCTAssertFalse(card("slot", 3).exists)
        XCTAssertEqual(app.textViews.matching(identifier: "answer-text-0").count, 1)
        XCTAssertFalse(keyboard.exists)
        try shot("open")
    }

    func testDoneStoresOnlyThisReplyAndTheBubbleCanReopenOrClearIt() throws {
        launch()
        tap(card("slot", 2))
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        XCTAssertTrue(card("slot", 3).exists)
        XCTAssertFalse(done.exists)
        field.typeText("Keep retries")
        XCTAssertTrue(done.waitForExistence(timeout: 5))
        XCTAssertFalse(element("note-action").exists)
        XCTAssertEqual(done.label, "Done")
        try shot("typing")
        done.tap()
        XCTAssertTrue(keyboard.waitForNonExistence(timeout: 5))
        _ = action("Interject")
        let bubble = card("bubble", 2)
        XCTAssertTrue(bubble.exists)
        XCTAssertFalse(card("card-received", 2).exists)
        try shot("bubble")
        tap(bubble)
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        field.typeText(" for reads")
        XCTAssertEqual(field.value as? String, "Keep retries for reads")
        done.tap()
        tap(card("bubble-clear", 2))
        _ = action("All received")
        XCTAssertTrue(card("card-received", 2).exists)
        XCTAssertTrue(card("slot", 2).exists)
    }

    func testReceivingOneCardKeepsThePageUntilTheLastCard() {
        launch()
        tap(card("card-received", 1))
        XCTAssertTrue(card("card-time", 1).waitForNonExistence(timeout: 5))
        _ = action("All received")
        XCTAssertTrue(card("card-time", 2).exists)
        tap(card("card-received", 2))
        XCTAssertTrue(app.staticTexts["Note · no reply needed"].waitForExistence(timeout: 5))
        action("Received").tap()
        XCTAssertTrue(element("inbox-row-req-migration").waitForExistence(timeout: 8))
        XCTAssertFalse(element("note-action").exists)
    }

    func testBatchReceivesOldestFirstAndMovesOnAfterTheLastCard() {
        let language = ProcessInfo.processInfo.environment["AH_UI_LANG"] ?? "en"
        func localized(_ en: String, _ zh: String) -> String { language == "en" ? en : zh }
        launch(latency: "2", autoAdvance: true, language: language, extra: ["-AHAdvanceHold", "1.5"])
        let cards = (1...3).map { card("card-time", $0) }
        XCTAssertTrue(cards.allSatisfy { $0.exists })
        XCTAssertLessThan(cards[0].frame.minY, cards[1].frame.minY)
        XCTAssertLessThan(cards[1].frame.minY, cards[2].frame.minY)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "Conclusion: this is intended")).firstMatch.exists)
        action(localized("All received", "全部已收到")).tap()
        let receipt = element("sent-receipt")
        XCTAssertTrue(cards[0].waitForNonExistence(timeout: 6))
        XCTAssertFalse(cards[1].exists)
        XCTAssertFalse(cards[2].exists)
        XCTAssertTrue(receipt.exists)
        let label = receipt.label
        XCTAssertTrue(label.contains(localized("Received", "已收到")))
        XCTAssertFalse(label.contains(localized("Sent", "已发送")))
        let pill = element("sent-pill")
        XCTAssertTrue(pill.waitForExistence(timeout: 8))
        XCTAssertTrue(pill.label.contains(localized("Received · ", "已收到 · ")))
        let next = app.descendants(matching: .any).matching(identifier: "request-title")
            .matching(NSPredicate(format: "label == %@", "Plan the users table migration")).firstMatch
        XCTAssertTrue(next.waitForExistence(timeout: 8))
    }

    private func assertCompositionThroughMembershipChanges(in editor: XCUIElement, todo: Bool) throws {
        let original = "ceshi@5..10/6..9"
        let arm = app.buttons["Arm"]
        arm.tap()
        XCTAssertEqual(arm.value as? String, original, "composition must be armed on the original responder before admission")

        func inspect(_ members: [Int], serial: Int) {
            let ids = members.map { "req-note-group-\($0)" }
            let expected = [ids.joined(separator: ","), original, todo ? "req-note-group-1" : "-", String(serial), ""].joined(separator: ";")
            let sample = app.buttons["Sample"]
            sample.tap()
            let value = sample.value as? String
            XCTContext.runActivity(named: "Native editor sample \(value ?? "missing")") { _ in }
            XCTAssertEqual(value, expected, "the same native responder must keep its mark and both selection endpoints")
            XCTAssertTrue(keyboard.exists)
            XCTAssertEqual(app.textViews.matching(identifier: editor.identifier).count, 1)
            if todo { XCTAssertTrue(element("add-todo-button").exists) }
        }

        inspect([1], serial: todo ? 1 : 0)
        app.buttons["Admit"].tap()
        XCTAssertTrue(card("card-time", 5).waitForExistence(timeout: 5))
        inspect([1, 5], serial: todo ? 1 : 0)
        app.buttons["Finish"].tap()
        XCTAssertTrue(card("card-time", 5).waitForNonExistence(timeout: 5))
        inspect([1], serial: todo ? 1 : 0)
    }

    func testNativeNoteEditorSurvivesMemberCountChanges() throws {
        launch("singleNotePage", extra: ["-AHNoteEditorFixture", "answer-text-0"])
        tap(field)
        app.typeText("Keep ")
        try assertCompositionThroughMembershipChanges(in: field, todo: false)
        app.typeText("!")
        XCTAssertEqual(field.value as? String, "Keep !")
        _ = action("Interject")
    }

    func testActiveProjectAddEditorSurvivesPickerReassignment() throws {
        launch("singleNotePage", extra: ["-AHNoteEditorFixture", "todo-add-field"])
        tap(element("todo-add-row"))
        let todo = element("todo-add-field")
        app.typeText("discard me")
        element("discard-todo-button").tap()
        app.alerts.firstMatch.buttons["Discard todo"].tap()
        XCTAssertEqual(todo.value as? String, "")
        todo.tap()
        app.typeText("Plan ")
        try assertCompositionThroughMembershipChanges(in: todo, todo: true)

        XCTAssertEqual(todo.value as? String, "Plan ceshi")
        element("add-todo-button").tap()
        XCTAssertEqual(todo.value as? String, "", "a real clear from the active writer must empty the live editor")
        let sample = app.buttons["Sample"]
        sample.tap()
        XCTAssertEqual(sample.value as? String, "req-note-group-1;lost responder or composition;req-note-group-1;2;Plan ceshi",
                       "exactly one todo with the final text reaches the mock Mac")
    }

    func testArrivalPreservesTheSingleEditorAndItsKeyboard() {
        launch("singleNotePage", extra: ["-AHNoteArrivalDelay", "10"])
        tap(field)
        field.typeText("First")
        XCTAssertFalse(done.exists)
        XCTAssertTrue(card("card-time", 5).waitForExistence(timeout: 15))
        XCTAssertTrue(card("slot", 5).exists)
        XCTAssertTrue(keyboard.exists)
        field.typeText(" reply")
        XCTAssertEqual(field.value as? String, "First reply")
        XCTAssertTrue(done.exists)
    }

    func testArrivalKeepsTheKeyboardOnAnEmptyFocusedSingleNote() {
        launch("singleNotePage", extra: ["-AHNoteArrivalDelay", "10"])
        tap(field)
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        XCTAssertTrue(card("slot", 5).waitForExistence(timeout: 15))
        XCTAssertFalse(card("slot", 1).exists)
        XCTAssertTrue(keyboard.exists)
        field.typeText("Still on the first card")
        done.tap()
        XCTAssertTrue(card("bubble", 1).exists)
    }

    func testFocusedEditorSurvivesTheTransitionBackToOneCard() {
        launch(extra: ["-AHEndAfter", "13", "-AHEndBy", "Mac"])
        tap(card("card-received", 3))
        tap(card("slot", 2))
        field.typeText("Keep")
        XCTAssertTrue(done.exists)
        // The opener ends elsewhere while the second card has the keyboard.
        XCTAssertTrue(app.staticTexts["Note · no reply needed"].waitForExistence(timeout: 18))
        XCTAssertTrue(keyboard.exists)
        XCTAssertTrue(done.waitForNonExistence(timeout: 3), "The singleton page returns to its ordinary primary action")
        field.typeText(" writing")
        XCTAssertEqual(field.value as? String, "Keep writing")
    }

    func testLateCardLeavesTheChosenReplySlotAndItsTextAlone() {
        launch(extra: ["-AHNoteArrivalDelay", "10"])
        tap(card("slot", 1))
        field.typeText("Hold")
        // The page makes room for the keyboard while it slides in (slowly on some simulators): measure once it is still.
        let readingPosition = settledFrame(field).minY
        XCTAssertTrue(card("card-time", 5).waitForExistence(timeout: 15))
        XCTAssertTrue(card("slot", 5).exists)
        XCTAssertTrue(keyboard.exists)
        XCTAssertEqual(field.frame.minY, readingPosition, accuracy: 3)
        field.typeText(" here")
        XCTAssertEqual(field.value as? String, "Hold here")
    }

    func testMixedPageAsksOnceAndSendsAfterWakeConsent() throws {
        launch("notesPageMixedModes")
        XCTAssertFalse(card("slot", 3).isEnabled)
        tap(card("slot", 2))
        field.typeText("Please check")
        done.tap()
        action("Wake").tap()
        let confirmation = app.alerts["Wake the Agent?"]
        XCTAssertTrue(confirmation.waitForExistence(timeout: 5))
        try shot("wake")
        confirmation.buttons["Wake and send"].tap()
        XCTAssertTrue(element("inbox-row-req-migration").waitForExistence(timeout: 10))
        XCTAssertFalse(app.alerts.firstMatch.exists)
    }

    func testNewWakeRequirementDuringTheSendPromptsForTheRemainingCards() {
        launch(extra: ["-AHFailNote", "req-note-group-2", "-AHFailNoteReason", "needsWake"])
        tap(card("slot", 2))
        field.typeText("Ask once")
        done.tap()
        action("Interject").tap()
        let confirmation = app.alerts["Wake the Agent?"]
        XCTAssertTrue(confirmation.waitForExistence(timeout: 8))
        XCTAssertFalse(card("card-time", 1).exists)
        confirmation.buttons["Wake and send"].tap()
        XCTAssertTrue(element("inbox-row-req-migration").waitForExistence(timeout: 10))
    }

    func testArrivalKeepsTheProjectTodoDraftAndItsKeyboard() {
        launch("singleNotePage", extra: ["-AHNoteArrivalDelay", "10"])
        tap(element("todo-add-row"))
        let todo = element("todo-add-field")
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        todo.typeText("Review")
        XCTAssertTrue(card("card-time", 5).waitForExistence(timeout: 15))
        todo.typeText(" retries")
        XCTAssertEqual(todo.value as? String, "Review retries")
        XCTAssertTrue(element("add-todo-button").exists)
    }

    func testFailureStaysUnderItsCardAndTheNextPressContinues() throws {
        launch(extra: ["-AHFailNote", "req-note-group-2", "-AHFailNoteReason", "timeout"])
        action("All received").tap()
        let notice = app.staticTexts["Your reply was not delivered"]
        XCTAssertTrue(notice.waitForExistence(timeout: 8))
        XCTAssertTrue(card("card-time", 1).waitForNonExistence(timeout: 5))
        XCTAssertFalse(card("card-time", 3).exists)
        XCTAssertTrue(card("card-time", 2).exists)
        XCTAssertTrue(card("slot", 2).exists)
        XCTAssertGreaterThan(notice.frame.midY, card("slot", 2).frame.midY)
        try shot("failure")
        action("All received").tap()
        XCTAssertTrue(element("inbox-row-req-migration").waitForExistence(timeout: 10))
    }

    func testAnnotationsAreListedAndEditedOnTheirOwnCard() throws {
        launch(extra: ["-AHNotes", "1"])
        let button = element("annotations-button")
        XCTAssertEqual(button.label, "Annotations · 3")
        button.tap()
        // The list builds only the rows that are on screen, and on a short phone the third one is below the fold.
        let list = app.collectionViews.firstMatch
        for number in 1...3 {
            XCTAssertTrue(element("annotation-section-req-note-group-\(number)").exists)
            let row = element("annotation-row-req-note-group-\(number)-0")
            for _ in 0..<3 where !row.exists { list.swipeUp(velocity: .slow) }
            XCTAssertTrue(row.exists)
        }
        for _ in 0..<3 where !element("annotation-row-req-note-group-1-0").isHittable { list.swipeDown(velocity: .slow) }
        try shot("annotations")
        let second = element("annotation-row-req-note-group-2-0")
        second.swipeLeft()
        app.buttons["Edit"].tap()
        let editor = element("annotation-field")
        XCTAssertTrue(editor.waitForExistence(timeout: 5))
        editor.tap()
        editor.typeText(" on the second card")
        element("annotation-commit").tap()
        button.tap()
        XCTAssertTrue(second.label.contains("on the second card"))
        XCTAssertFalse(element("annotation-row-req-note-group-1-0").label.contains("on the second card"))
        second.swipeLeft()
        app.buttons["Delete"].tap()
        element("annotation-list-done").tap()
        XCTAssertEqual(button.label, "Annotations · 2")
        XCTAssertTrue(card("card-received", 2).exists)
    }

    func testATapInTheGapAboveTheBarLeavesItsButtonAlone() throws {
        // The floating bar used to send taps in its top padding to the button. Probe down to 1 pt above its frame.
        // The classic bar keeps its padding and can register taps 3 pt above the button on iOS 18.5.
        let gaps: [CGFloat]
        if #available(iOS 26, *) {
            gaps = [9, 5, 1]
        } else {
            gaps = [9, 5]
        }
        for gap in gaps {
            launch()
            let bar = element("note-action")
            let window = app.windows.firstMatch.frame
            let point = CGVector(dx: bar.frame.midX / window.width, dy: (bar.frame.minY - gap) / window.height)
            app.windows.firstMatch.coordinate(withNormalizedOffset: point).tap()
            _ = element("never-exists").waitForExistence(timeout: 1.5)
            XCTAssertTrue(bar.exists, "a tap \(gap) pt above the button pressed it")
            XCTAssertEqual(bar.label, "All received", "a tap \(gap) pt above the button pressed it")
            XCTAssertTrue(card("slot", 1).exists, "a tap \(gap) pt above the button closed the page")
        }
    }

    func testThe375PointBarFitsTheAnnotationsOfEveryCard() throws {
        launch(extra: ["-AHNotes", "2"])
        let window = app.windows.firstMatch.frame
        try XCTSkipUnless(abs(window.width - 375) <= 1, "Requires an iPhone SE in portrait")
        let primary = action("Interject")
        let annotations = element("annotations-button")
        XCTAssertTrue(annotations.exists)
        XCTAssertEqual(annotations.label, "Annotations · 6")
        XCTAssertFalse(element("answered-count").exists)
        XCTAssertEqual(annotations.frame.midY, primary.frame.midY, accuracy: 2)
        XCTAssertLessThanOrEqual(annotations.frame.maxX, primary.frame.minX)
        XCTAssertLessThanOrEqual(primary.frame.maxX, window.maxX)
        XCTAssertGreaterThan(primary.frame.width, 240)
        try shot("narrow-bar")
    }
}

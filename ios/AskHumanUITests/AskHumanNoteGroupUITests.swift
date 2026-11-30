import XCTest

@MainActor
final class AskHumanNoteGroupUITests: XCTestCase {
    private let app = XCUIApplication()
    private var field: XCUIElement { app.textViews["answer-text-0"] }
    private var keyboard: XCUIElement { app.keyboards.firstMatch }
    private var done: XCUIElement { element("note-reply-done") }

    override func setUp() async throws { continueAfterFailure = false }

    private func launch(_ scenario: String = "noteGroup", latency: String = "0.05", extra: [String] = []) {
        app.launchArguments = [
            "-AHMock", "YES", "-AHScenario", scenario, "-AHLatency", latency,
            "-AHNoteGroups", "YES", "-AHOpen", "req-note-group-1", "-AHAutoAdvance", "NO",
            "-AHWebMarkdown", "NO", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"
        ] + extra
        app.launch()
        XCTAssertTrue(element("note-action").waitForExistence(timeout: 10))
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
            let foot = element("note-action").frame.minY
            if control.exists, control.isHittable, control.frame.midY > top, control.frame.midY < foot {
                control.tap()
                return
            }
            if control.exists && control.frame.midY < top { page.swipeDown(velocity: .slow) }
            else { page.swipeUp(velocity: .slow) }
        }
        XCTFail("Could not reach \(control)")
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
        launch(latency: "2", extra: ["-AHAdvanceHold", "1.5"])
        action("All received").tap()
        XCTAssertTrue(card("card-time", 1).waitForNonExistence(timeout: 6))
        XCTAssertTrue(card("card-time", 2).exists)
        XCTAssertTrue(card("card-time", 3).exists)
        XCTAssertFalse(element("sent-receipt").exists)
        XCTAssertTrue(app.staticTexts["Note · no reply needed"].waitForExistence(timeout: 6))
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "Conclusion: this is intended")).firstMatch.exists)
        XCTAssertTrue(element("sent-receipt").waitForExistence(timeout: 6))
        XCTAssertTrue(element("inbox-row-req-migration").waitForExistence(timeout: 8))
    }

    func testArrivalPreservesTheSingleEditorAndItsKeyboard() {
        launch("noteGroupSingle", extra: ["-AHNoteGroupArrival", "10"])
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

    func testFocusedEditorSurvivesTheTransitionBackToOneCard() {
        launch(extra: ["-AHEndAfter", "13", "-AHEndBy", "Mac"])
        tap(card("card-received", 3))
        tap(card("slot", 2))
        field.typeText("Keep")
        XCTAssertTrue(done.exists)
        // The opener ends elsewhere while the second card has the keyboard.
        XCTAssertTrue(app.staticTexts["Note · no reply needed"].waitForExistence(timeout: 18))
        XCTAssertTrue(keyboard.exists)
        XCTAssertFalse(done.exists)
        field.typeText(" writing")
        XCTAssertEqual(field.value as? String, "Keep writing")
    }

    func testLateCardLeavesTheChosenGroupSlotAndItsTextAlone() {
        launch(extra: ["-AHNoteGroupArrival", "10"])
        tap(card("slot", 1))
        field.typeText("Hold")
        let readingPosition = field.frame.minY
        XCTAssertTrue(card("card-time", 5).waitForExistence(timeout: 15))
        XCTAssertTrue(card("slot", 5).exists)
        XCTAssertTrue(keyboard.exists)
        XCTAssertEqual(field.frame.minY, readingPosition, accuracy: 3)
        field.typeText(" here")
        XCTAssertEqual(field.value as? String, "Hold here")
    }

    func testMixedPageAsksOnceAndSendsAfterWakeConsent() throws {
        launch("noteGroupMixed")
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
        launch("noteGroupSingle", extra: ["-AHNoteGroupArrival", "10"])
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
        XCTAssertFalse(card("card-time", 1).exists)
        XCTAssertTrue(card("card-time", 3).exists)
        XCTAssertGreaterThan(notice.frame.midY, card("slot", 2).frame.midY)
        XCTAssertLessThan(notice.frame.midY, card("card-time", 3).frame.midY)
        try shot("failure")
        action("All received").tap()
        XCTAssertTrue(element("inbox-row-req-migration").waitForExistence(timeout: 10))
    }

    func testAnnotationsAreListedAndEditedOnTheirOwnCard() throws {
        launch(extra: ["-AHNotes", "1"])
        let button = element("annotations-button")
        XCTAssertEqual(button.label, "Annotations · 3")
        button.tap()
        for number in 1...3 {
            XCTAssertTrue(element("annotation-section-req-note-group-\(number)").exists)
            XCTAssertTrue(element("annotation-row-req-note-group-\(number)-0").exists)
        }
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
}

import XCTest

/// Run in English and with TEST_RUNNER_AH_UI_LANG=zh-Hans. The narrow-bar case requires a 375 pt simulator.
@MainActor
final class AskHumanNoteUITests: XCTestCase {
    private var app: XCUIApplication!
    private let language = ProcessInfo.processInfo.environment["AH_UI_LANG"] ?? "en"

    override func setUp() async throws { continueAfterFailure = false }

    private func launch(_ scene: String, open: String? = nil, webMarkdown: Bool = false, autoAdvance: Bool = false,
                        environment: [String: String] = [:], extra: [String] = []) {
        app = XCUIApplication()
        app.launchArguments = [
            "-AHMock", "YES", "-AHScenario", scene, "-AHLatency", "0.05", "-AHAutoAdvance", autoAdvance ? "YES" : "NO",
            "-AHWebMarkdown", webMarkdown ? "YES" : "NO", "-AppleLanguages", "(\(language))", "-AppleLocale", language == "en" ? "en_US" : "zh_CN",
        ] + (open.map { ["-AHOpen", $0] } ?? []) + extra
        app.launchEnvironment = environment
        app.launch()
    }

    private func localized(_ en: String, _ zh: String) -> String { language == "en" ? en : zh }

    /// Saves a screenshot into the folder named by `AH_UI_SHOTS` when set, else as an attachment of the test result.
    private func shot(_ name: String) {
        let screenshot = XCUIScreen.main.screenshot()
        if let folder = ProcessInfo.processInfo.environment["AH_UI_SHOTS"], !folder.isEmpty {
            let url = URL(fileURLWithPath: folder).appendingPathComponent("note-\(language)-\(name).png")
            try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? screenshot.pngRepresentation.write(to: url)
            return
        }
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "note-\(language)-\(name)"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    private func element(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    private func action(_ en: String, _ zh: String) -> XCUIElement {
        let button = app.buttons.matching(identifier: "note-action")
            .matching(NSPredicate(format: "label == %@", localized(en, zh))).firstMatch
        XCTAssertTrue(button.waitForExistence(timeout: 10), "Expected \(localized(en, zh))")
        return button
    }

    private func typeReply() {
        let field = app.textViews["answer-text-0"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        if !field.isHittable { app.swipeUp() }
        field.tap()
        field.typeText("Can we retry writes too?")
    }

    func testSingleNoteBaseline() throws {
        launch("singleNotePage", open: "req-note-group-1", webMarkdown: true,
               environment: SingletonPageBaseline.environment, extra: SingletonPageBaseline.arguments + ["-AHWebTimeout", "60"])
        XCTAssertTrue(element("request-title").waitForExistence(timeout: 20))
        XCTAssertTrue(app.staticTexts["PairingClient"].waitForExistence(timeout: 60))
        XCTAssertTrue(app.textViews["answer-text-0"].isHittable)
        XCTAssertTrue(element("todo-add-row").isHittable)
        XCTAssertTrue(action("Received", "已收到").isHittable)
        try SingletonPageBaseline.capture("single-note", in: self)
    }

    func testTheNoteTagSharesTheInboxWithRequests() {
        launch("notes")
        let note = element("inbox-row-req-note-interject")
        XCTAssertTrue(note.waitForExistence(timeout: 10))
        XCTAssertTrue(note.label.contains(localized("Note", "留言")))
        XCTAssertFalse(note.label.contains(localized("Choose only", "仅限选择")))
        let ordinary = element("inbox-row-req-migration")
        XCTAssertTrue(ordinary.exists)
        XCTAssertTrue(ordinary.label.contains(localized("3 questions", "3 个问题")))
        shot("inbox")
        note.tap()
        XCTAssertTrue(app.staticTexts[localized("Note · no reply needed", "留言 · 无需回复")].waitForExistence(timeout: 10))
        XCTAssertFalse(element("answered-count").exists)
        XCTAssertFalse(element("option-0-0").exists)
        XCTAssertTrue(element("todo-add-row").exists)
        shot("received")
        action("Received", "已收到").tap()
        XCTAssertTrue(ordinary.waitForExistence(timeout: 10))
        XCTAssertFalse(note.exists)
    }

    func testWritingChangesReceivedToInterject() {
        launch("noteInterject", open: "req-note-interject")
        _ = action("Received", "已收到")
        XCTAssertEqual(app.textViews["answer-text-0"].label, localized("Reply to this note", "回复这条留言"))
        typeReply()
        shot("interject")
        action("Interject", "插话").tap()
        XCTAssertTrue(app.staticTexts[localized("All caught up", "已全部处理")].waitForExistence(timeout: 10))
        XCTAssertFalse(app.alerts.firstMatch.exists)
    }

    func testTodoDraftOnANoteTakesOverTheBottomBar() {
        launch("noteInterject", open: "req-note-interject")
        let row = element("todo-add-row")
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        if !row.isHittable { app.swipeUp() }
        row.tap()
        let field = element("todo-add-field")
        field.tap()
        field.typeText("Check the timeout")
        let add = element("add-todo-button")
        XCTAssertTrue(add.waitForExistence(timeout: 5))
        XCTAssertFalse(element("note-action").exists)
        element("discard-todo-button").tap()
        app.alerts.buttons[localized("Keep editing", "继续编辑")].tap()
        XCTAssertEqual(field.value as? String, "Check the timeout")
        add.tap()
        let received = action("Received", "已收到")
        XCTAssertFalse(add.exists)
        received.tap()
        XCTAssertTrue(app.staticTexts[localized("All caught up", "已全部处理")].waitForExistence(timeout: 10))
        app.tabBars.buttons[localized("Todos", "待办")].tap()
        let project = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'todo-project-' AND label CONTAINS 'HumanInLoop'")).firstMatch
        // A short screen lists fewer projects; the rows below it are not created until the list is scrolled to them.
        let list = app.collectionViews.firstMatch
        for _ in 0..<4 where !project.exists { list.swipeUp(velocity: .slow) }
        XCTAssertTrue(project.waitForExistence(timeout: 10))
        project.tap()
        XCTAssertTrue(app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'Check the timeout'")).firstMatch.waitForExistence(timeout: 10))
    }

    func testWakeCanBeCancelledAndRequiresConfirmation() {
        launch("noteWake", open: "req-note-wake")
        _ = action("Received", "已收到")
        typeReply()
        action("Wake", "唤醒").tap()
        let alert = app.alerts[localized("Wake the Agent?", "重新唤醒 Agent？")]
        XCTAssertTrue(alert.waitForExistence(timeout: 10))
        XCTAssertTrue(alert.staticTexts[localized("Its turn has ended. Sending starts a new one.", "它这一轮已经结束了。发送后会开启新的一轮。")].exists)
        let cancel = alert.buttons[localized("Cancel", "取消")]
        let confirm = alert.buttons[localized("Wake and send", "唤醒并发送")]
        shot("wake-alert")
        // The system lays the two buttons out (side by side, or one above the other on newer releases).
        XCTAssertTrue(cancel.exists)
        XCTAssertTrue(confirm.exists)
        cancel.tap()
        XCTAssertEqual(app.textViews["answer-text-0"].value as? String, "Can we retry writes too?")
        action("Wake", "唤醒").tap()
        XCTAssertTrue(alert.waitForExistence(timeout: 10))
        confirm.tap()
        XCTAssertTrue(app.staticTexts[localized("All caught up", "已全部处理")].waitForExistence(timeout: 10))
    }

    func testOffDisablesTheReplyAndKeepsReceived() {
        launch("noteOff", open: "req-note-off")
        let received = action("Received", "已收到")
        let field = app.textViews["answer-text-0"]
        XCTAssertTrue(field.exists)
        field.tap()
        XCTAssertFalse(app.keyboards.firstMatch.exists)
        let attachment = element("add-attachment-0")
        XCTAssertTrue(attachment.exists)
        XCTAssertFalse(attachment.isEnabled)
        XCTAssertFalse(element("annotations-button").exists)
        XCTAssertFalse(app.staticTexts[localized("This note cannot receive a reply right now.", "这条留言目前无法接收回复。")].exists)
        XCTAssertTrue(received.isEnabled)
        shot("off")
    }

    func testThe375PointBarFitsWithAnnotations() throws {
        launch("notesOnly", open: "req-note-interject", extra: ["-AHNotes", "2"])
        let window = app.windows.firstMatch.frame
        try XCTSkipUnless(abs(window.width - 375) <= 1, "Requires an iPhone SE in portrait")
        let primary = action("Interject", "插话")
        let annotations = element("annotations-button")
        XCTAssertTrue(annotations.exists)
        XCTAssertTrue(annotations.label.contains("2"))
        XCTAssertFalse(element("answered-count").exists)
        XCTAssertEqual(annotations.frame.midY, primary.frame.midY, accuracy: 2)
        XCTAssertLessThanOrEqual(annotations.frame.maxX, primary.frame.minX)
        XCTAssertLessThanOrEqual(primary.frame.maxX, window.maxX)
        XCTAssertGreaterThan(primary.frame.width, 240)
        annotations.tap()
        XCTAssertTrue(app.navigationBars[localized("Annotations · 2", "附注 · 2 条")].waitForExistence(timeout: 10))
    }

    func testOpenAnnotationEditorStopsAcceptingChangesWhenRepliesTurnOff() {
        launch("noteOffInBackground", open: "req-note-interject", extra: ["-AHNotes", "1"])
        let annotations = element("annotations-button")
        XCTAssertTrue(annotations.waitForExistence(timeout: 10))
        annotations.tap()
        let row = element("annotation-row-0")
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        row.swipeLeft()
        app.buttons[localized("Edit", "编辑")].tap()
        let save = element("annotation-commit")
        XCTAssertTrue(save.waitForExistence(timeout: 5))
        XCTAssertTrue(save.isEnabled)
        element("annotation-field").tap()
        element("annotation-field").typeText(" edited")
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 5))
        app.activate()
        _ = action("Received", "已收到")
        XCTAssertFalse(save.exists)
    }

    func testTheSessionThreadShowsReceivedInterjectedAndWokenNotes() {
        launch("sessionNotes", open: "req-history-notes")
        let menu = element("request-menu")
        XCTAssertTrue(menu.waitForExistence(timeout: 10))
        menu.tap()
        let history = element("request-menu-session-history")
        XCTAssertTrue(history.waitForExistence(timeout: 5))
        history.tap()

        let received = element("session-note-received")
        XCTAssertTrue(received.waitForExistence(timeout: 15))
        XCTAssertEqual(received.label, localized("Received", "已收到"))
        let cards = app.descendants(matching: .any).matching(identifier: "session-exchange")
        XCTAssertEqual(cards.count, 3)
        let heads = app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH %@", localized("Note.", "留言.")))
        XCTAssertEqual(heads.count, 3)
        let replies = app.descendants(matching: .any).matching(identifier: "session-note-reply")
        XCTAssertEqual(replies.count, 2)
        let interject = replies.matching(NSPredicate(format: "label CONTAINS %@", "Keep the timeout.")).firstMatch
        XCTAssertTrue(interject.label.hasPrefix(localized("Reply: ", "回复：")))
        XCTAssertTrue(interject.label.contains(localized("Interjected", "插话")))
        XCTAssertTrue(interject.label.contains(localized("2 attachments", "2 个附件")))
        XCTAssertTrue(interject.label.contains(localized("1 annotation", "1 条附注")))
        let wake = replies.matching(NSPredicate(format: "label CONTAINS %@", "Please run them again.")).firstMatch
        XCTAssertTrue(wake.label.contains(localized("Woke the Agent", "已唤醒 Agent")))
        XCTAssertFalse(app.staticTexts["✓ Received"].exists)
        XCTAssertFalse(app.staticTexts[localized("Not answered", "未回答")].exists)

        // The menu starts at the newest exchange. Bring the oldest into the frame for the screenshot.
        if !received.isHittable { app.scrollViews.firstMatch.swipeDown(velocity: .slow) }
        shot("thread-notes")

        let head = heads.matching(NSPredicate(format: "label CONTAINS %@", "timeout is unchanged")).firstMatch
        XCTAssertEqual(head.value as? String, localized("Collapsed", "已折叠"))
        let foldedHeight = interject.frame.height
        head.tap()
        XCTAssertEqual(head.value as? String, localized("Expanded", "已展开"))
        XCTAssertGreaterThan(interject.frame.height, foldedHeight)
        head.tap()
        XCTAssertEqual(head.value as? String, localized("Collapsed", "已折叠"))
    }

    private func launchReportHistory(open: String? = nil) {
        launch("sessionNotes", open: open, environment: SingletonPageBaseline.environment,
               extra: ["-AHAwayReportScene", "history"] + (open == nil ? ["-AHTab", "history"] : []))
    }

    func testHistoryListNamesTheReportAndOrdinaryNote() {
        launchReportHistory()
        let report = element("history-row-req-note-group-3")
        XCTAssertTrue(report.waitForExistence(timeout: 10))
        XCTAssertTrue(report.label.contains(localized("Away report", "离开汇报")), report.label)
        let note = element("history-row-req-note-group-2")
        XCTAssertTrue(note.label.contains(localized("Note", "留言")), note.label)
        shot("history-list")
    }

    func testHistoryDetailNamesTheAwayReport() {
        launchReportHistory()
        let report = element("history-row-req-note-group-3")
        XCTAssertTrue(report.waitForExistence(timeout: 10))
        report.tap()
        XCTAssertTrue(element("history-note-received").waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts[localized("Away report", "离开汇报")].isHittable)
        shot("history-detail")
    }

    func testSessionThreadNamesTheReportAndOrdinaryNote() {
        launchReportHistory(open: "req-session-question")
        let menu = element("request-menu")
        XCTAssertTrue(menu.waitForExistence(timeout: 10))
        menu.tap()
        element("request-menu-session-history").tap()
        let heads = app.descendants(matching: .any)
        let report = heads.matching(NSPredicate(format: "label CONTAINS %@", "The timeout review is complete.")).firstMatch
        XCTAssertTrue(report.waitForExistence(timeout: 10))
        XCTAssertTrue(report.label.hasPrefix(localized("Away report.", "离开汇报.")), report.label)
        let note = heads.matching(NSPredicate(format: "label BEGINSWITH %@ AND label CONTAINS %@",
                                              localized("Note.", "留言."), "The retry change")).firstMatch
        XCTAssertTrue(note.exists)
        // Bring the earlier notes into view alongside the report for comparison.
        app.scrollViews.firstMatch.swipeDown(velocity: .slow)
        shot("session-thread")
    }

    func testAcknowledgingANoteShowsReceivedReceiptAndPill() {
        launch("noteInterject", open: "req-note-interject", autoAdvance: true,
               extra: ["-AHAdvanceHold", "1.5", "-AHArrival", "Next question", "-AHArrivalDelay", "0"])
        action("Received", "已收到").tap()
        let receipt = element("sent-receipt")
        XCTAssertTrue(receipt.waitForExistence(timeout: 10))
        let label = receipt.label
        XCTAssertTrue(label.contains(localized("Received", "已收到")))
        XCTAssertFalse(label.contains(localized("Sent", "已发送")))
        shot("receipt-received")
        let pill = element("sent-pill")
        XCTAssertTrue(pill.waitForExistence(timeout: 10))
        XCTAssertTrue(pill.label.contains(localized("Received · 1 left", "已收到 · 还剩 1 条")))
        shot("pill-received")
    }

    func testInterjectingOnANoteShowsSentReceipt() {
        launch("noteInterject", open: "req-note-interject", extra: ["-AHAdvanceHold", "1.5"])
        typeReply()
        action("Interject", "插话").tap()
        let receipt = element("sent-receipt")
        XCTAssertTrue(receipt.waitForExistence(timeout: 10))
        let label = receipt.label
        XCTAssertTrue(label.contains(localized("Sent", "已发送")))
        XCTAssertFalse(label.contains(localized("Received", "已收到")))
        shot("receipt-sent")
    }

    func testAcknowledgingANoteShowsReceivedInLocalHistory() {
        launch("notes", open: "req-note-interject")
        action("Received", "已收到").tap()
        XCTAssertTrue(element("inbox-row-req-migration").waitForExistence(timeout: 10))
        let row = openNoteHistory(receivedOnly: true)
        shot("history-row")
        row.tap()

        let received = element("history-note-received")
        XCTAssertTrue(received.waitForExistence(timeout: 10))
        XCTAssertEqual(received.label, localized("Received", "已收到"))
        XCTAssertTrue(app.staticTexts[localized("Note", "留言")].exists)
        let status = element("history-outcome")
        XCTAssertTrue(status.exists)
        XCTAssertEqual(status.label, localized("Received", "已收到"))
        XCTAssertFalse(status.label.contains(localized("Answered", "已回答")))
        // The fallback option card must not be drawn beside the note's Received pill.
        XCTAssertFalse(element("history-question-option-0-0").exists)
        shot("history-detail-received")
    }

    func testReplyingToANoteShowsTheReplyInLocalHistory() {
        launch("noteInterject", open: "req-note-interject")
        _ = action("Received", "已收到")
        typeReply()
        action("Interject", "插话").tap()
        XCTAssertTrue(app.staticTexts[localized("All caught up", "已全部处理")].waitForExistence(timeout: 10))
        openNoteHistory(receivedOnly: false).tap()

        XCTAssertTrue(app.staticTexts[localized("Your reply", "你的回复")].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["Can we retry writes too?"].exists)
        XCTAssertFalse(app.staticTexts["Received"].exists)
        XCTAssertFalse(app.staticTexts[localized("Interjected", "插话")].exists)
        shot("history-detail-reply")
    }

    func testNoteEndedOnTheMacHasNoReceivedPill() {
        launch("notes", open: "req-note-interject", extra: ["-AHEndAfter", "1", "-AHEndHow", "answered", "-AHEndBy", "Popup"])
        XCTAssertTrue(element("finished-notice").waitForExistence(timeout: 10))
        app.tabBars.buttons[localized("History", "历史")].tap()
        let row = element("history-row-req-note-interject")
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        XCTAssertTrue(app.staticTexts[localized("Note", "留言")].waitForExistence(timeout: 5))
        XCTAssertFalse(element("history-note-received").exists)
        XCTAssertFalse(element("history-note-reply").exists)
    }

    private func openNoteHistory(receivedOnly: Bool) -> XCUIElement {
        app.tabBars.buttons[localized("History", "历史")].tap()
        let row = element("history-row-req-note-interject")
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        XCTAssertTrue(row.label.contains(localized("Note", "留言")))
        XCTAssertTrue(row.label.contains("The pairing timeout is reported as a TimeoutError."))
        XCTAssertEqual(row.label.contains(localized("Received", "已收到")), receivedOnly)
        XCTAssertEqual(row.label.contains(localized("Answered", "已回答")), !receivedOnly)
        return row
    }
}

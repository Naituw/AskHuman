import XCTest

@MainActor
final class AskHumanSessionPageUITests: XCTestCase {
    private let app = XCUIApplication()
    private let token = UUID().uuidString
    private var directory: URL { URL(fileURLWithPath: "/tmp/ah-session-page-" + token) }
    private let note = "req-note-group-1"
    private let question = "req-session-question"
    private let mark = "ceshi@5..10/6..9"
    private var sequence = 0
    private var chinese: Bool { ProcessInfo.processInfo.environment["AH_UI_LANG"] == "zh-Hans" }

    override func setUp() async throws {
        continueAfterFailure = false
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        if testRun!.totalFailureCount > 0 {
            let tree = XCTAttachment(string: app.debugDescription)
            tree.lifetime = .keepAlways
            add(tree)
        }
        try FileManager.default.removeItem(at: directory)
    }

    private func launch(_ scenario: String, opener: String, web: Bool = false, timeout: Int = 60, extra: [String] = []) {
        let lang = chinese ? "zh-Hans" : "en"
        app.launchArguments = ["-AHMock", "YES", "-AHScenario", scenario, "-AHOpen", opener, "-AHLatency", "0.05",
                               "-AHSessionPageFixture", token, "-AHAutoAdvance", "NO", "-AHWebMarkdown", web ? "YES" : "NO",
                               "-AHWebTimeout", "\(timeout)", "-AppleLanguages", "(\(lang))", "-AppleLocale", chinese ? "zh_CN" : "en_US"] + extra
        app.launch()
        XCTAssertTrue(element("request-title").waitForExistence(timeout: 15))
    }

    private func element(_ id: String) -> XCUIElement { app.descendants(matching: .any).matching(identifier: id).firstMatch }

    private func wait(_ message: String, timeout: TimeInterval = 12, file: StaticString = #filePath, line: UInt = #line, until condition: () -> Bool) {
        let end = Date().addingTimeInterval(timeout)
        while !condition() {
            if Date() >= end { XCTFail(message, file: file, line: line); return }
            RunLoop.current.run(until: Date().addingTimeInterval(0.04))
        }
    }

    /// Request/response permits an external finish under a sheet or a system text selection without another tap.
    @discardableResult
    private func command(_ action: String) -> [String: Any] {
        sequence += 1
        let stamp = String(sequence)
        try! (stamp + "|" + action).write(to: directory.appendingPathComponent("command"), atomically: true, encoding: .utf8)
        CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(),
            CFNotificationName(("com.naituw.askhuman.session-page." + token) as CFString), nil, nil, true)
        let url = directory.appendingPathComponent(stamp)
        wait("No response to \(action)") { FileManager.default.fileExists(atPath: url.path) }
        return try! JSONSerialization.jsonObject(with: Data(contentsOf: url)) as! [String: Any]
    }

    private func members(_ ids: [String]) {
        wait("Expected cards \(ids)") { self.command("sample")["members"] as? [String] == ids }
    }

    private func bodies(_ words: [String], file: StaticString = #filePath, line: UInt = #line) -> [String: [String]] {
        var bodies: [String: [String]] = [:]
        wait("Expected \(words.count) real WK bodies owned by \(words)", timeout: 35, file: file, line: line) {
            let result = self.command("web")
            bodies = result["bodies"] as! [String: [String]]
            return result["count"] as? Int == words.count && Set(bodies.keys) == Set(words)
        }
        print("WK bodies \(bodies)")
        return bodies
    }

    private func armNote(_ initial: [String]) {
        app.typeText("Keep ")
        let armed = command("arm|" + initial.joined(separator: ","))
        XCTAssertEqual(armed["mark"] as? String, mark, "Arm the original note responder before releasing membership")
    }

    private func checkNote(_ ids: [String]) {
        members(ids)
        let sample = command("sample")
        XCTAssertEqual(sample["mark"] as? String, mark, "Original note responder, marked range and both selection endpoints")
        XCTAssertEqual(sample["expanded"] as? String, note)
        XCTAssertTrue(app.keyboards.firstMatch.exists)
        app.typeText("!")
        wait("The next character must reach the same note without a tap") {
            (self.command("sample")["drafts"] as? [String: String])?[self.note] == "Keep !"
        }
    }

    func testDoneReplacesSendInThePageBarWhileWritingANoteReply() throws {
        launch("sessionPageQuestionFirst", opener: question)
        showQuestionSend()
        tapInPage(element("option-0-0"))
        XCTAssertTrue(element("send-button").isEnabled)
        command("note|1")
        members([note, question])
        tapInPage(element("note-slot-" + note))
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        app.typeText("Keep the timeout check")
        let done = app.buttons["note-reply-done"]
        XCTAssertTrue(done.waitForExistence(timeout: 5))
        let input = command("replyInput")
        XCTAssertEqual(input["text"] as? String, "Keep the timeout check", "The probe must find the focused native reply")
        try recordBoard("reply-finish")
        XCTAssertFalse(element("send-button").exists, "Send must give its place to Done; focused editor has accessory: \(String(describing: input["hasAccessory"]))")
        XCTAssertEqual(input["hasAccessory"] as? Bool, false)
        XCTAssertEqual(done.label, chinese ? "完成" : "Done")
        XCTAssertEqual(command("arm|" + [note, question].joined(separator: ","))["mark"] as? String, "ceshi@22..27/23..26")
        let annotations = element("annotations-button")
        XCTAssertEqual(done.frame.midY, annotations.frame.midY, accuracy: 2, "Done belongs to the page bar, beside annotations")
        done.tap()
        let bubble = element("note-bubble-" + note)
        XCTAssertTrue(bubble.waitForExistence(timeout: 5))
        XCTAssertTrue(bubble.label.contains("Keep the timeout checkceshi"), bubble.label)
        XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 5))
        XCTAssertTrue(element("send-button").exists)
        XCTAssertFalse(done.exists)
        XCTAssertEqual(command("trace")["ids"] as? [String], [])
    }

    func testQuestionArrivesDuringMarkedNoteEditing() throws {
        launch("sessionPageNotesFirst", opener: note)
        app.textViews["answer-text-0"].tap()
        armNote([note])
        command("question")
        checkNote([note, question])
        element("note-reply-done").tap()
        tapInPage(element("note-bubble-" + note))
        // With both editors mounted the question's editor follows its own option.
        let editors = app.textViews.matching(identifier: "answer-text-0").allElementsBoundByIndex
        XCTAssertEqual(editors.count, 2)
        let questionEditor = editors.max(by: { $0.frame.minY < $1.frame.minY })!
        tapInPage(questionEditor)
        app.typeText("Q")
        let sample = command("sample")
        XCTAssertEqual((sample["drafts"] as? [String: String])?[question], "Q")
        XCTAssertEqual(sample["expanded"] as? String, note, "Question focus preserves the chosen note reply")
    }

    func testQuestionWithdrawalPreservesSurvivingNoteEditor() throws {
        launch("sessionPageMixed", opener: question)
        XCTAssertFalse(app.keyboards.firstMatch.exists)
        element("note-slot-" + note).tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        armNote([note, question])
        command("finish|" + question)
        checkNote([note])
        XCTAssertTrue(element("note-action").exists)
    }

    private func tapInPage(_ control: XCUIElement) {
        let window = app.windows.firstMatch
        for _ in 0..<10 {
            let top = (app.navigationBarBottom ?? 0) + 8
            // The floating bar of iOS 26 carries its hint or connection strip above the panel; the page ends above all of it.
            let bar = ["hint-jump", "hint-remove", "request-hint", "request-connection", "directive-panel", "send-button", "next-button", "note-action", "note-reply-done", "add-todo-button"]
                .map(element).filter(\.exists).min { $0.frame.minY < $1.frame.minY }!
            let bottom = bar.frame.minY - 12
            if control.exists, control.isHittable, (top...bottom).contains(control.frame.midY) {
                control.tap()
                return
            }
            let high = window.coordinate(withNormalizedOffset: CGVector(dx: 0.88, dy: (top + 20) / window.frame.height))
            let low = window.coordinate(withNormalizedOffset: CGVector(dx: 0.88, dy: (bottom - 20) / window.frame.height))
            if control.exists && control.frame.midY < top { high.press(forDuration: 0.05, thenDragTo: low) }
            else { low.press(forDuration: 0.05, thenDragTo: high) }
        }
        XCTFail("Unreachable control \(control)")
    }

    func testMixedChromeFollowsTheDisplayedCards() {
        launch("sessionPageQuestionFirst", opener: question, extra: ["-AHFailNote", "req-note-group-2", "-AHFailNoteReason", "timeout"])
        let header = element("question-card-time-" + question)
        XCTAssertFalse(header.exists)
        XCTAssertTrue(element("send-button").exists)
        let singleLabels = Set(app.staticTexts.allElementsBoundByIndex.map(\.label))
        command("note|1")
        members([note, question])
        XCTAssertTrue(header.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts[chinese ? "提问" : "Question"].exists)
        XCTAssertEqual(element("request-title").label, "Review the timeout")
        XCTAssertEqual(app.descendants(matching: .any).matching(identifier: "request-title").count, 1)
        XCTAssertFalse(element("note-card-received-" + question).exists)
        let date = Date(timeIntervalSince1970: 1_796_112_000)
        let locale = Locale(identifier: chinese ? "zh_CN" : "en_US")
        let dated = date.formatted(.dateTime.month().day().hour().minute().locale(locale))
        XCTAssertTrue(singleLabels.contains(dated), "The singleton heading includes the question date: \(dated)")
        XCTAssertFalse(app.staticTexts[dated].exists)
        XCTAssertTrue(element("annotations-button").isEnabled, "The strict question must offer its note's saved annotation")
        command("note|2")
        tapInPage(element("note-card-received-req-note-group-2"))
        let failed = app.staticTexts[chinese ? "你的回复未送达" : "Your reply was not delivered"]
        XCTAssertTrue(failed.waitForExistence(timeout: 6))
        XCTAssertGreaterThan(failed.frame.minY, element("note-card-time-req-note-group-2").frame.minY)
        XCTAssertLessThan(failed.frame.minY, header.frame.minY)
        let escalation = app.staticTexts[chinese ? "离开模式下的升级提问" : "Escalated while you are away"]
        XCTAssertGreaterThan(escalation.frame.minY, header.frame.minY)
        command("finish|" + question)
        XCTAssertTrue(element("note-action").waitForExistence(timeout: 5))
        XCTAssertFalse(header.exists)
        XCTAssertEqual(element("request-title").label, "Refactor pairing timeouts")
        if ProcessInfo.processInfo.environment["AH_UI_REDUCE_MOTION"] == "1" {
            XCTAssertEqual(command("sample")["reduceMotion"] as? Bool, true)
        }
    }

    private func recordBoard(_ name: String) throws {
        let screenshot = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        if let path = ProcessInfo.processInfo.environment["AH_UI_SHOTS"] {
            let directory = URL(fileURLWithPath: path)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try screenshot.pngRepresentation.write(to: directory.appendingPathComponent(name + ".png"))
        }
    }

    func testPureNotesReserveWebViewsOnlyForDrawableBodies() throws {
        launch("sessionPageWebLimit", opener: note, web: true)
        // Only the stack's Back button leaves the page, so that the row opens a fresh visit with all six notes.
        try XCTSkipIf(app.windows.firstMatch.frame.width >= 700, "The tiled layout shows the page beside the inbox.")
        command("note|5")
        command("note|6")
        let notes = (1...6).map { "req-note-group-\($0)" }
        members(notes)
        app.navigationBars.buttons.element(boundBy: 0).tap()
        element("inbox-row-" + note).tap()
        members(notes)
        _ = bodies(["Juniper", "Willow", "Maple", "Birch"])
        app.staticTexts["Juniper"].firstMatch.press(forDuration: 1.2)
        wait("The older note can select a passage in its own web body") {
            (self.command("web")["bodies"] as? [String: [String]])?["Juniper"]?[1] == "Juniper"
        }
        try recordBoard("pure-notes-body-allocation")
    }

    private func inboxRow(_ id: String) -> XCUIElement { element("inbox-row-" + id) }

    private func projected(_ owner: String, _ ids: [String]) {
        wait("Expected projected row \(owner) = \(ids)") {
            (self.command("rows")["members"] as? [String: [String]])?[owner] == ids
        }
    }

    private func captureBoundary(_ state: String) throws {
        guard let path = ProcessInfo.processInfo.environment["AH_UI_SHOTS"] else { return }
        // Fixture acknowledgements precede SwiftUI's membership transition. Export its settled frame.
        var previous = Data()
        wait("The acceptance screen settles: " + state) {
            let frame = XCUIScreen.main.screenshot().pngRepresentation
            defer { previous = frame }
            return frame == previous
        }
        let file = URL(fileURLWithPath: path).appendingPathComponent("r8-" + state + ".png")
        try previous.write(to: file)
    }

    func testDelayedQuestionSplitKeepsTheFocusedSuffixEditor() {
        let third = "req-note-group-3", fourth = "req-note-group-4"
        launch("sessionPageNotesFirst", opener: note)
        command("boundary|summary")
        command("boundaryNote|3")
        command("boundaryNote|4")
        members([note, third, fourth])
        tapInPage(element("note-slot-" + third))
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        app.typeText("Seed")
        wait("The suffix editor contains the committed prefix before composition starts") {
            (self.command("sample")["drafts"] as? [String: String])?[third] == "Seed"
        }
        let armed = command("arm|" + [note, third, fourth].joined(separator: ","))
        let selection = "ceshi@4..9/5..8"
        XCTAssertEqual(armed["mark"] as? String, selection)
        command("boundary|full")
        members([third, fourth])
        projected(note, [note, question])
        let sample = command("sample")
        XCTAssertEqual(sample["mark"] as? String, selection, "The original native responder retains its marked range and both selection endpoints")
        XCTAssertEqual(sample["expanded"] as? String, third)
        app.typeText("!")
        wait("Typing stays with the suffix reply without another tap") {
            (self.command("sample")["drafts"] as? [String: String])?[third] == "Seed!"
        }
    }

    func testOpeningTheReassignedOpenerStartsAFreshSiblingPage() throws {
        let third = "req-note-group-3", fourth = "req-note-group-4"
        let wide = UIDevice.current.userInterfaceIdiom == .pad
        if wide { XCUIDevice.shared.orientation = .landscapeLeft }
        defer { if wide { XCUIDevice.shared.orientation = .portrait } }
        launch("sessionPageNotesFirst", opener: "req-migration")
        command("boundary|summary")
        command("boundaryNote|3")
        command("boundaryNote|4")
        command("notification|" + fourth)
        members([note, third, fourth])
        wait("The opener's scroll view is mounted") { self.command("pageScroll|remember")["original"] as? Bool == true }
        command("boundary|full")
        members([note, question])
        XCTAssertEqual(command("pageScroll")["original"] as? Bool, true, "Hydration preserves the reading frame")
        if wide { XCTAssertTrue(inboxRow(note).isSelected) }
        command("finish|" + note)
        command("finish|" + question)
        members([])
        if wide {
            XCTAssertTrue(inboxRow(third).isHittable)
            XCTAssertFalse(inboxRow(third).isSelected, "No live row owns the ended detail")
        }
        command("notification|" + fourth)
        members([third, fourth])
        wait("Reopening the same request ID now mounts the sibling's fresh scroll view") {
            self.command("pageScroll")["original"] as? Bool == false
        }
        let position = try XCTUnwrap(command("pageScroll")["top"] as? Double)
        XCTAssertEqual(position, 0, accuracy: 2, "R7 applies to the non-anchor notification too")
        if wide { XCTAssertTrue(inboxRow(third).isSelected) }
    }

    func testLegacyMacUsesOneClockOrderForTheWholePage() {
        launch("sessionPageNotesFirst", opener: note)
        command("boundary|legacy")
        command("boundaryNote|3|legacy")
        members([note, "req-note-group-3", question])
        projected(note, [note, "req-note-group-3", question])
    }

    func testLateRowSurvivesQuestionSubmissionAndBecomesTheNextQuestionPage() throws {
        let third = "req-note-group-3", fourth = "req-note-group-4", next = "req-session-second"
        let wide = UIDevice.current.userInterfaceIdiom == .pad
        if wide { XCUIDevice.shared.orientation = .landscapeLeft }
        defer { if wide { XCUIDevice.shared.orientation = .portrait } }
        launch("sessionPageNotesFirst", opener: note)
        command("project")
        command("boundary|full")
        members([note, question])
        command("boundaryNote|3")
        projected(third, [third])
        members([note, question])
        try captureBoundary("late-arrival")
        command("boundaryNote|4")
        projected(third, [third, fourth])
        let selection = command("neighbors")
        XCTAssertEqual(selection["members"] as? [String], [note, question])
        let unread = try XCTUnwrap(command("rows")["unread"] as? [String])
        XCTAssertTrue(Set([third, fourth]).isSubset(of: Set(unread)), "The open question has not read its sibling")
        if !wide { app.navigationBars.buttons.element(boundBy: 0).tap() }
        let qRow = inboxRow(note), lateRow = inboxRow(third)
        XCTAssertTrue(qRow.waitForExistence(timeout: 5))
        XCTAssertTrue(qRow.label.contains(chinese ? "+1 留言" : "+1 note"), qRow.label)
        XCTAssertTrue(lateRow.exists)
        XCTAssertTrue(lateRow.label.contains("Birch"), lateRow.label)
        XCTAssertTrue(lateRow.label.contains(chinese ? "共 2 条留言" : "2 notes"), lateRow.label)
        if wide { XCTAssertTrue(qRow.isSelected) }
        try captureBoundary("two-rows")
        lateRow.tap()
        members([third, fourth])
        if wide { XCTAssertTrue(lateRow.isSelected) }
        command("draft|" + third + "|0|Keep for the next question")
        try captureBoundary("late-row-selected")
        command("notification|" + question)
        members([note, question])
        if wide { XCTAssertTrue(qRow.isSelected) }
        try captureBoundary("question-selected")
        command("draft|" + question + "|0|Proceed")
        showQuestionSend()
        element("send-button").tap()
        _ = trace([note])
        command("ack|" + note)
        _ = trace([note, question])
        command("ack|" + question)
        wait("One local question receipt") { self.command("trace")["outcome"] as? String == "answered" }
        projected(third, [third, fourth])
        command("notification|" + third)
        members([third, fourth])
        try captureBoundary("before-q2")
        command("secondQuestion")
        members([third, fourth, next])
        XCTAssertEqual((command("sample")["drafts"] as? [String: String])?[third], "Keep for the next question")
        try captureBoundary("after-q2")
        _ = trace([note, question])
    }

    func testMixedRowCannotReceiveAll() throws {
        launch("sessionPageNotesFirst", opener: note)
        app.navigationBars.buttons.element(boundBy: 0).tap()
        command("projectQ|ordinary")
        let row = inboxRow(note)
        let single = chinese ? "+1 留言" : "+1 note"
        wait("The folded row announces its question and one note") {
            row.exists && row.label.contains("Cedar") && row.label.contains(single)
        }
        XCTAssertFalse(row.label.contains("+1 notes"), row.label)
        let count = chinese ? "2 个问题" : "2 questions"
        XCTAssertTrue(row.label.contains(count), row.label)
        command("note|2")
        let plural = chinese ? "+2 留言" : "+2 notes"
        wait("The badge counts the notes") { row.label.contains(plural) }
        XCTAssertTrue(row.label.contains("Review the timeout") && row.label.contains("Cedar"), row.label)
        XCTAssertFalse(row.label.contains("Willow"), row.label)
        XCTAssertEqual(row.label.components(separatedBy: count).count - 1, 1, row.label)
        XCTAssertFalse(inboxRow(question).exists)
        let start = row.coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: 0.5))
        let end = row.coordinate(withNormalizedOffset: CGVector(dx: 0.48, dy: 0.5))
        start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .slow, thenHoldForDuration: 0.1)
        XCTAssertFalse(element("swipe-receive-" + note).exists, "A mixed row cannot acknowledge all its members")
        XCTAssertEqual(command("trace")["ids"] as? [String], [])
    }

    func testRequestBoardShowsTheQuestionCountAndTheCompletedNoteReply() throws {
        let second = "req-note-group-2"
        launch("sessionPageMixed", opener: "req-migration")
        command("project")
        command("board")
        app.navigationBars.buttons.element(boundBy: 0).tap()
        let row = inboxRow(note)
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        XCTAssertTrue(row.label.contains(chinese ? "+2 留言" : "+2 notes"))
        XCTAssertTrue(row.label.contains("结论：现在的行为是有意的"), row.label)
        try recordBoard("board-1-inbox")
        row.tap()
        members([note, second, question])
        let header = element("question-card-time-" + question)
        let firstTime = element("note-card-time-" + note), secondTime = element("note-card-time-" + second)
        XCTAssertTrue(firstTime.waitForExistence(timeout: 5))
        XCTAssertLessThan(firstTime.frame.minY, secondTime.frame.minY)
        XCTAssertLessThan(secondTime.frame.minY, header.frame.minY)
        try recordBoard("board-2-stack")
        let option = element("option-0-0")
        showQuestionSend()
        wait("The question was read") { self.element("send-button").exists }
        XCTAssertFalse(element("send-button").isEnabled)
        XCTAssertTrue(element("answered-count").label.contains("0/1"))
        let top = app.navigationBars.firstMatch.frame.maxY, bottom = element("send-button").frame.minY
        position(option, at: top + 150, top: top, bottom: bottom)
        XCTAssertTrue(option.isHittable)
        try recordBoard("board-3-unanswered")
        tapInPage(element("note-slot-" + second))
        app.typeText("Which commit removed retries?")
        element("note-reply-done").tap()
        let bubble = element("note-bubble-" + second)
        XCTAssertTrue(bubble.waitForExistence(timeout: 5))
        tapInPage(option)
        XCTAssertTrue(element("answered-count").label.contains("1/1"))
        XCTAssertTrue(element("send-button").isEnabled)
        XCTAssertTrue(bubble.label.contains("Which commit removed retries?"), bubble.label)
        position(bubble, at: top + 8, top: top, bottom: bottom)
        XCTAssertTrue(bubble.isHittable)
        try recordBoard("board-4-ready")
    }

    func testNonAnchorNotificationKeepsMixedVisitThenSplitsAtSecondQuestion() throws {
        try checkNonAnchorSplit(sidebar: false)
    }

    func testNonAnchorSidebarOpenKeepsMixedSelectionThenSplitsAtSecondQuestion() throws {
        try checkNonAnchorSplit(sidebar: true)
    }

    private func checkNonAnchorSplit(sidebar: Bool) throws {
        let neighbor = "req-migration", opener = "req-note-group-2", second = "req-session-second"
        if sidebar && UIDevice.current.userInterfaceIdiom == .pad { XCUIDevice.shared.orientation = .landscapeLeft }
        defer { if sidebar && UIDevice.current.userInterfaceIdiom == .pad { XCUIDevice.shared.orientation = .portrait } }
        launch("sessionPageMixed", opener: neighbor)
        let tiled = app.windows.firstMatch.frame.width >= 700
        if sidebar { try XCTSkipUnless(tiled, "Requires the selected sidebar row beside the detail.") }
        else { try XCTSkipIf(tiled, "Exercises the phone notification and its arrow queue.") }
        command("note|2")
        command("notification|" + opener)
        func page(_ visit: String, _ cards: [String], left: String?, right: String?) {
            var nav: [String: Any] = [:]
            func request(_ key: String) -> String? { (nav[key] as? String)?.components(separatedBy: "/").last }
            wait("Visit \(visit), cards \(cards)") {
                nav = self.command("neighbors")
                return request("visit") == visit && nav["members"] as? [String] == cards
            }
            XCTAssertEqual(request("left"), left, "Previous from \(visit)")
            XCTAssertEqual(request("right"), right, "Next from \(visit)")
            XCTAssertEqual(element("previous-request").isEnabled, left != nil)
            XCTAssertEqual(element("next-request").isEnabled, right != nil)
            if sidebar {
                let selected = self.inboxRow(cards.contains(self.note) ? self.note : visit)
                wait("The sidebar selects the actual projected row") { selected.isHittable && selected.isSelected }
            }
        }
        page(opener, [note, opener, question], left: neighbor, right: nil)
        command("secondQuestion")
        page(opener, [note, opener, question], left: neighbor, right: second)
        if sidebar {
            XCTAssertTrue(inboxRow(second).isHittable)
            XCTAssertFalse(inboxRow(question).exists, "The first question is still reserved by the open page")
        }
        command("finish|" + opener)
        page(opener, [note, question], left: neighbor, right: second)
        if sidebar { inboxRow(second).tap() } else { element("next-request").tap() }
        page(second, [second], left: sidebar ? nil : note, right: sidebar ? question : nil)
        if sidebar {
            XCTAssertTrue(inboxRow(note).isHittable && inboxRow(question).isHittable)
            element("next-request").tap()
            page(question, [question], left: second, right: neighbor)
        } else {
            element("previous-request").tap()
            page(note, [note], left: neighbor, right: second)
            element("previous-request").tap()
            page(neighbor, [neighbor], left: question, right: note)
            element("previous-request").tap()
            page(question, [question], left: nil, right: neighbor)
        }
        command("finish|" + second)
        page(question, [note, question], left: neighbor, right: nil)
    }

    func testQuestionSharesFourthWebSlot() {
        let original = ["Juniper", "Willow", "Maple", "Birch"]
        launch("sessionPageWebLimit", opener: note, web: true)
        let occupied = bodies(original)
        let word = app.staticTexts["Juniper"].firstMatch
        word.press(forDuration: 1.2)
        wait("Select a passage on the occupied note") { self.bodies(original)["Juniper"]![1] == "Juniper" }
        command("question")
        members((1...6).map { "req-note-group-\($0)" } + [question])
        var surviving = bodies(original)
        for name in original { XCTAssertEqual(surviving[name]![0], occupied[name]![0]) }
        XCTAssertEqual(surviving["Juniper"]![1], "Juniper")
        word.tap()
        element("annotations-button").tap()
        element("annotation-row-" + question + "-0").tap()
        XCTAssertTrue(element("annotation-field").waitForExistence(timeout: 5))
        XCTAssertEqual(element("annotation-field").value as? String, "Saved on the question")
        element("annotation-cancel").tap()

        word.press(forDuration: 1.2)
        wait("Select before releasing the web slot") { self.bodies(original)["Juniper"]![1] == "Juniper" }
        command("finish|req-note-group-4")
        surviving = bodies(["Juniper", "Willow", "Maple", "Cedar"])
        for name in original.prefix(3) { XCTAssertEqual(surviving[name]![0], occupied[name]![0]) }
        XCTAssertEqual(surviving["Juniper"]![1], "Juniper", "Promotion must preserve the occupied note's selection")

        launch("sessionPageWebLimit", opener: note, web: true)
        command("question")
        members((1...6).map { "req-note-group-\($0)" } + [question])
        app.navigationBars.buttons.element(boundBy: 0).tap()
        let row = inboxRow(note)
        XCTAssertTrue(row.waitForExistence(timeout: 6))
        row.tap()
        members((1...6).map { "req-note-group-\($0)" } + [question])
        _ = bodies(["Willow", "Maple", "Birch", "Cedar"])
    }

    func testMixedAnnotationsRouteEqualNumbersToTheirOwners() {
        launch("sessionPageMixed", opener: question, web: true, extra: ["-AHNotes", "1"])
        _ = bodies(["Juniper", "Cedar"])
        let badge = element("annotations-button"), n = element("annotation-row-" + note + "-0"), q = element("annotation-row-" + question + "-0")
        badge.tap()
        XCTAssertTrue(q.waitForExistence(timeout: 5))
        XCTAssertLessThan(n.frame.midY, q.frame.midY)
        XCTAssertTrue(n.label.contains("1") && q.label.contains("1"))
        q.tap()
        wait("The question's own web passage must flash") { self.bodies(["Juniper","Cedar"])["Cedar"]![2] != "0" }
        XCTAssertEqual(bodies(["Juniper","Cedar"])["Juniper"]![2], "0")
        badge.tap()
        q.swipeLeft()
        app.buttons[chinese ? "编辑" : "Edit"].tap()
        let field = element("annotation-field")
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.tap()
        field.typeText(" updated")
        element("annotation-commit").tap()
        badge.tap()
        XCTAssertTrue(q.label.contains("updated"))
        XCTAssertFalse(n.label.contains("updated"))
        n.swipeLeft()
        app.buttons[chinese ? "删除" : "Delete"].tap()
        XCTAssertFalse(n.exists)
        XCTAssertTrue(q.exists)
        q.swipeLeft()
        app.buttons[chinese ? "编辑" : "Edit"].tap()
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        command("finish|" + note)
        members([question])
        XCTAssertTrue(field.isHittable)
        command("finish|" + question)
        XCTAssertTrue(element("finished-notice").waitForExistence(timeout: 6))
        XCTAssertTrue(field.isHittable, "An ended page keeps the annotation being edited, as the singleton page always did")
    }

    func testDirtyAnnotationEditorMakesPageMoreUnhittable() {
        launch("sessionPageMixed", opener: question, extra: ["-AHNotes", "1", "-AHReadingPassage", "YES"])
        let more = element("request-menu")
        wait("The page offers More before the editor opens") { more.exists && more.isHittable }
        element("annotations-button").tap()
        let row = element("annotation-row-" + question + "-0")
        XCTAssertTrue(row.waitForExistence(timeout: 6))
        row.swipeLeft()
        app.buttons[chinese ? "编辑" : "Edit"].tap()
        let field = element("annotation-field")
        XCTAssertTrue(field.waitForExistence(timeout: 6))
        field.tap()
        field.typeText(" unsaved")
        XCTAssertTrue((field.value as? String)?.contains("unsaved") == true)
        XCTAssertFalse(more.exists && more.isHittable, "A dirty annotation editor covers the page's More button")
        element("annotation-cancel").tap()
        // iOS 26 shows the question as a popover without its "Keep editing" button; "Discard" is in both presentations.
        XCTAssertTrue(app.buttons[chinese ? "放弃" : "Discard"].waitForExistence(timeout: 4),
                      "The editor owns the uncommitted text")
    }

    func testTheEditorOfADepartingCardClosesWhileOtherCardsStay() {
        launch("sessionPageMixed", opener: question, web: true, extra: ["-AHNotes", "1"])
        _ = bodies(["Juniper", "Cedar"])
        element("annotations-button").tap()
        let row = element("annotation-row-" + note + "-0")
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        row.swipeLeft()
        app.buttons[chinese ? "编辑" : "Edit"].tap()
        let field = element("annotation-field")
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        command("finish|" + note)
        members([question])
        XCTAssertTrue(field.waitForNonExistence(timeout: 6), "The editor of the card that left closes while the question stays")
        XCTAssertTrue(element("send-button").exists || element("next-button").exists)
    }

    /// The layout above the question is held for good: only the bound of spec ios-web-markdown W13 (the page's watchdog
    /// time plus a second) lets the reader's last question count as seen.
    func testReadingDoesNotWaitForeverForABodyThatNeverSettles() {
        launch("sessionPageReading", opener: note, web: true, timeout: 20)
        wait("Await the held web layout above the question", timeout: 40) { self.command("sample")["held"] as? Bool == true }
        app.scrollViews.firstMatch.swipeUp()
        XCTAssertFalse((command("sample")["seen"] as! [Int]).contains(1), "Nothing counts before the bound")
        wait("The bound of W13 must release the reader", timeout: 30) { (self.command("sample")["seen"] as! [Int]).contains(1) }
        XCTAssertTrue(element("send-button").waitForExistence(timeout: 5))
    }

    func testMixedReadingWaitsForTheLastBodyAboveTheQuestion() {
        launch("sessionPageReading", opener: note, web: true)
        wait("Await the held web layout above the question") { self.command("sample")["held"] as? Bool == true }
        let last = element("option-1-0")
        let page = app.scrollViews.firstMatch
        page.swipeUp()
        let footer = element("next-button")
        XCTAssertGreaterThan(last.frame.minY, app.navigationBarBottom ?? 0)
        XCTAssertLessThan(last.frame.maxY, footer.frame.minY + 1, "The placeholder must make the last question visible")
        XCTAssertFalse((command("sample")["seen"] as! [Int]).contains(1), "Provisional geometry marked the last question seen")
        page.swipeDown()
        command("release")
        wait("The reported body height must push the last question below the visible page") {
            last.frame.minY > self.app.windows.firstMatch.frame.maxY
        }
        XCTAssertFalse((command("sample")["seen"] as! [Int]).contains(1))
        for _ in 0..<12 where !(command("sample")["seen"] as! [Int]).contains(1) { page.swipeUp(velocity: .fast) }
        wait("The question becomes seen in its final layout") { (self.command("sample")["seen"] as! [Int]).contains(1) }
    }
}

extension AskHumanSessionPageUITests {
    private var largeText: [String] { ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityL"] }

    private func position(_ element: XCUIElement, at y: CGFloat, top: CGFloat, bottom: CGFloat) {
        let origin = app.coordinate(withNormalizedOffset: .zero)
        func point(_ y: CGFloat) -> XCUICoordinate { origin.withOffset(CGVector(dx: 18, dy: y)) }
        for _ in 0..<6 {
            let delta = element.frame.minY - y
            if abs(delta) < 15 { break }
            let distance = max(-300, min(300, delta)), center = (top + bottom) / 2
            point(center + distance / 2).press(forDuration: 0.06, thenDragTo: point(center - distance / 2),
                                              withVelocity: .slow, thenHoldForDuration: 0.25)
        }
    }

    func testOrdinaryNoteDeparturePreservesTheNextVisibleNote() throws {
        launch("notesPageMixedModes", opener: "req-note-group-2", extra: largeText + [
            "-AHEndAfter", "24", "-AHEndHow", "answeredElsewhere", "-AHEndBy", "Mac"
        ])
        try checkNoteDeparture(positionedNote: 3, distance: 100) {}
    }

    func testNoteDeparturePreservesTheNextVisibleNoteInTheSessionVisit() throws {
        launch("sessionPageWebLimit", opener: note, extra: largeText)
        command("note|5")
        command("note|6")
        members((1...6).map { "req-note-group-\($0)" })
        try checkNoteDeparture(positionedNote: 2, distance: -30, probing: true) {
            command("finish|req-note-group-2")
            members([1,3,4,5,6].map { "req-note-group-\($0)" })
        }
    }

    private func checkNoteDeparture(positionedNote: Int, distance: CGFloat, probing: Bool = false, finish: () -> Void) throws {
        func header(_ index: Int) -> XCUIElement { element("note-card-time-req-note-group-\(index)") }
        let top = try XCTUnwrap(app.navigationBarBottom), bottom = element("note-action").frame.minY
        position(header(positionedNote), at: top + distance, top: top, bottom: bottom)
        if probing { command("probe|start|req-note-group-3") }
        let before = header(3).frame.minY - top, departed = header(2).frame.minY - top
        XCTAssertLessThan(departed, -4)
        XCTAssertGreaterThan(before, 15)
        XCTAssertLessThan(header(3).frame.maxY, bottom - 10)
        XCTAssertLessThan(header(1).frame.minY - top, -(before - departed), "Restoring note 3 is inside the scroll range")
        finish()
        XCTAssertTrue(header(2).waitForNonExistence(timeout: 32))
        let after = header(3).frame.minY - top
        print("Surviving note 3: \(before) → \(after) pt")
        XCTAssertEqual(after, before, accuracy: 2, "Previously visible surviving note 3 keeps its own screen position")
        if probing { XCTAssertEqual(placesAfterQuiet(of: "req-note-group-3").count, 1, "Not one frame shows note 3 anywhere else") }
    }

    /// The distinct places a card was put on screen, in order, one sample per Core Animation commit.
    private func places(_ tops: [Double]) -> [Double] {
        tops.reduce(into: []) { places, top in if places.last.map({ abs($0 - top) > 1 }) ?? true { places.append(top) } }
    }

    /// Waits out the third of a second in which a leaving card used to fade, then stops following the card.
    private func placesAfterQuiet(of request: String) -> [Double] {
        RunLoop.current.run(until: Date().addingTimeInterval(0.6))
        let places = places(command("probe|stop|" + request)["tops"] as! [Double])
        print("\(request) stood at \(places)")
        return places
    }
}

extension AskHumanSessionPageUITests {
    private func geometry(_ index: Int) -> [String: Double] {
        command("geometry|\(index)") as! [String: Double]
    }

    private func holdNote(_ number: Int) {
        command("heldNote|\(number)")
        wait("The inserted body's real web layout must be held", timeout: 40) {
            self.command("sample")["held"] as? Bool == true
        }
    }

    func testNoteInsertedAboveVisibleQuestionKeepsSelectionAndOffset() throws {
        launch("sessionPageQuestionFirst", opener: question, web: true, extra: largeText + ["-AHReadingPassage", "YES"])
        let field = element("answer-text-0")
        let top = try XCTUnwrap(app.navigationBarBottom), barTop = try XCTUnwrap(app.answerBarTop)
        position(field, at: (top + barTop) / 2, top: top, bottom: barTop)
        XCTAssertTrue(field.isHittable)
        field.tap()
        app.typeText("Keep ")
        XCTAssertEqual(command("arm|" + question)["mark"] as? String, mark)
        let heading = app.staticTexts["Passage 1. Which part of the timeout review needs a change?"].firstMatch
        if heading.frame.minY > top - 4 {
            position(heading, at: top - 22, top: top, bottom: try XCTUnwrap(app.answerBarTop))
        }
        let before = geometry(0)
        XCTAssertGreaterThan(before["distance"]!, 0, "The first sub-question must cross the visible top")
        XCTAssertLessThan(before["distance"]!, before["height"]!)
        XCTAssertGreaterThan(before["maximum"]! - before["top"]!, 40)
        XCTAssertEqual(command("sample")["mark"] as? String, mark)
        holdNote(1)
        members([note, question])
        command("release")
        let restored = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            let now = self.geometry(0)
            return now["top"]! > before["top"]! + 25 && abs(now["distance"]! - before["distance"]!) <= 2
                && abs((now["savedTop"] ?? -1) - now["top"]!) <= 2
        }, object: nil)
        _ = XCTWaiter.wait(for: [restored], timeout: 10)
        let after = geometry(0)
        print("Insertion question-0: \(before) → \(after)")
        XCTAssertEqual(after["distance"]!, before["distance"]!, accuracy: 2, "The visible question's signed distance after insertion")
        XCTAssertGreaterThan(after["top"]!, before["top"]! + 25)
        XCTAssertEqual(command("sample")["mark"] as? String, mark, "Original first responder, marked range and both selection endpoints")
        app.typeText("!")
        XCTAssertEqual((command("sample")["drafts"] as! [String: String])[question], "Keep !")
    }

    func testPendingRestoreYieldsToAQuestionCaretReveal() throws {
        launch("sessionPageNotesFirst", opener: note, web: true, extra: ["-AHReadingPassage", "YES"])
        command("passage")
        members([note, question])
        let top = try XCTUnwrap(app.navigationBarBottom), bottom = try XCTUnwrap(app.answerBarTop)
        let editors = app.textViews.matching(identifier: "answer-text-0").allElementsBoundByIndex
        let field = try XCTUnwrap(editors.max { $0.frame.minY < $1.frame.minY })
        position(field, at: bottom - 185, top: top, bottom: bottom)
        let original = geometry(0)
        holdNote(2)
        print("Question editor before focus: \(field.frame), viewport \(top)...\(bottom), reading \(original)")
        XCTAssertLessThan(field.frame.midY, bottom)
        XCTAssertTrue(field.isHittable)
        field.tap()
        app.typeText("Typing")
        let typing = geometry(0)
        print("Focused question editor: \(field.frame), reading \(typing)")
        XCTAssertGreaterThan(typing["top"]! - original["top"]!, 40, "The keyboard must require an actual caret reveal")
        command("release")
        wait("The settled layout records the position requested by the caret") {
            let now = self.geometry(0)
            return abs((now["savedTop"] ?? -1) - now["top"]!) <= 2
        }
        let after = geometry(0)
        print("Pending correction vs caret: \(original) → \(typing) → \(after)")
        XCTAssertEqual(after["distance"]!, typing["distance"]!, accuracy: 2, "The caret owns the passage after release")
        XCTAssertTrue(app.keyboards.firstMatch.exists)
        XCTAssertEqual((command("sample")["drafts"] as! [String: String])[question], "Typing")
    }

    func testMixedRestoreYieldsToNextAndHistory() throws {
        launch("sessionPageNotesFirst", opener: note, web: true, extra: ["-AHReadingPassage", "YES"])
        let exchanges = app.descendants(matching: .any).matching(identifier: "session-exchange")
        let newest = exchanges.element(boundBy: 7)
        let expanded = chinese ? "已展开" : "Expanded"
        func history() {
            element("request-menu").tap()
            let entry = element("request-menu-session-history")
            XCTAssertTrue(entry.waitForExistence(timeout: 5))
            entry.tap()
        }
        history()
        XCTAssertTrue(newest.waitForExistence(timeout: 10))
        newest.tap()
        let labels = exchanges.allElementsBoundByIndex.map(\.label)
        command("passage")
        members([note, question])
        XCTAssertEqual(exchanges.allElementsBoundByIndex.map(\.label), labels, "The loaded thread belongs to the visit opener")
        XCTAssertEqual(newest.value as? String, expanded)
        let back = element("session-return")
        let page = app.scrollViews.firstMatch
        for _ in 0..<6 where !back.exists { page.swipeDown() }
        XCTAssertTrue(back.isHittable)
        back.tap()
        XCTAssertTrue(back.waitForNonExistence(timeout: 8))
        let top = try XCTUnwrap(app.navigationBarBottom)
        let heading = app.staticTexts["Passage 1. Which part of the timeout review needs a change?"].firstMatch
        position(heading, at: top - 26, top: top, bottom: try XCTUnwrap(app.answerBarTop))
        let original = geometry(0)
        XCTAssertGreaterThan(original["distance"]!, 0)
        holdNote(2)
        let next = element("next-button")
        XCTAssertTrue(next.isHittable)
        next.tap()
        var previous: Double?
        let landed = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            let y = self.geometry(0)["top"]!
            defer { previous = y }
            return abs(y - original["top"]!) > 30 && previous == y
        }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [landed], timeout: 8), .completed, "Next must finish its animated scroll")
        let destination = geometry(0)
        XCTAssertGreaterThan(abs(destination["top"]! - original["top"]!), 30, "Next must move before the web body is released")
        command("release")
        wait("The first inserted body's layout must reach the saved position") {
            let sample = self.geometry(0)
            return abs((sample["savedTop"] ?? -1) - sample["top"]!) <= 2
        }
        let afterNext = geometry(0)
        print("Pending correction vs Next: \(original) → \(destination) → \(afterNext)")
        XCTAssertEqual(afterNext["distance"]!, destination["distance"]!, accuracy: 2, "Next owns the passage after the pending layout settles")

        holdNote(3)
        history()
        let revealed = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            abs(self.geometry(0)["exchangeY"]! - 8) <= 1
        }, object: nil)
        _ = XCTWaiter.wait(for: [revealed], timeout: 8)
        print("History reveal geometry \(geometry(0)), exchange \(newest.frame), nav \(top)")
        XCTAssertEqual(geometry(0)["exchangeY"]!, 8, accuracy: 2, "History scrolls to the expanded newest exchange")
        let historyTop = newest.frame.minY
        command("release")
        wait("The settled request must record that history owns the viewport") { self.geometry(0)["savedTop"] == 0 }
        XCTAssertEqual(newest.value as? String, expanded)
        command("finish|" + note)
        members(["req-note-group-2", "req-note-group-3", question])
        XCTAssertEqual(exchanges.allElementsBoundByIndex.map(\.label), labels)
        XCTAssertEqual(newest.value as? String, expanded)
        print("History exchange: \(historyTop) → \(newest.frame.minY) pt")
        XCTAssertEqual(newest.frame.minY, historyTop, accuracy: 2, "History keeps its destination after release and opener departure")
        let first = exchanges.element(boundBy: 0)
        for _ in 0..<20 where first.frame.minY < top - 4 { page.swipeDown(velocity: .fast) }
        if exchanges.count == 8 {
            let start = page.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.25))
            start.press(forDuration: 0.05, thenDragTo: page.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.85)),
                        withVelocity: .slow, thenHoldForDuration: 0.15)
        }
        wait("The next page uses the original opener's cursor") { self.command("cursors")["values"] as? [String] == ["-", "ex-long-16"] }
    }
}

extension AskHumanSessionPageUITests {
    func testShowAllKeepsTheMarkedAddCaretVisible() throws {
        for opener in ["req-next", "req-stop-ask"] {
            try measureProjectEditor(opener: opener)
            app.terminate()
        }
    }

    private func measureProjectEditor(opener: String) throws {
        launch("todoPick", opener: opener)
        let add = element("todo-add-row"), show = element("todo-show-all")
        XCTAssertTrue(add.waitForExistence(timeout: 12))
        for _ in 0..<6 where !app.isTappable(add) { app.lift(add) }
        XCTAssertTrue(add.isHittable)
        let prefix = "First line\nPlan "
        let expectedMark = "ceshi@\(prefix.utf16.count)..\(prefix.utf16.count+5)/\(prefix.utf16.count+1)..\(prefix.utf16.count+4)"
        var checks: [String] = []
        func measure(_ stage: String) throws -> [String: Any] {
            var sample = command("measureAdd")
            func frame(_ node: XCUIElement) -> [Double] {
                guard node.exists else { return [] }
                let r = node.frame
                return [r.minX, r.minY, r.width, r.height]
            }
            sample["show"] = frame(show)
            sample["add"] = frame(add)
            sample["addArrow"] = frame(element("todo-add-send"))
            sample["footerAdd"] = frame(element("add-todo-button"))
            sample["visibleOption"] = frame(element("option-0-2"))
            sample["reply"] = frame(element("answer-text-0"))
            sample["newRow"] = frame(element("todo-row-7"))
            sample["keyboard"] = frame(app.keyboards.firstMatch)
            sample["device"] = frame(app.windows.firstMatch)
            sample["stage"] = stage
            sample["opener"] = opener
            let data = try JSONSerialization.data(withJSONObject: sample, options: [.sortedKeys])
            print("ADD-PROBE " + String(decoding: data, as: UTF8.self))
            if let dir = ProcessInfo.processInfo.environment["AH_UI_SHOTS"] {
                let dest = URL(fileURLWithPath: dir)
                try FileManager.default.createDirectory(at: dest, withIntermediateDirectories: true)
                try data.write(to: dest.appendingPathComponent(opener + "-" + stage + ".json"))
                try XCUIScreen.main.screenshot().pngRepresentation.write(to: dest.appendingPathComponent(opener + "-" + stage + ".png"))
            }
            return sample
        }
        func checkEdit(_ s: [String: Any], phase: String) {
            if s["count"] as? Int != 1 || s["original"] as? Bool != true || s["first"] as? Bool != true || s["mark"] as? String != expectedMark {
                checks.append(phase + " lost the original marked responder/selection")
            }
            let kb = (s["keyboard"] as! [Double])[1], caret = s["caretBottom"] as! Double
            let visible = s["visibleBottom"] as! Double
            if caret > s["keyboardTop"] as! Double + 1 { checks.append("\(phase) caret bottom \(caret) below keyboard layout guide \(s["keyboardTop"]!)") }
            if caret > kb + 1 { checks.append("\(phase) caret bottom \(caret) behind keyboard top \(kb)") }
            if caret > visible + 1 { checks.append("\(phase) caret bottom \(caret) below visible viewport \(visible)") }
        }
        _ = try measure("inactive")
        add.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 8))
        app.typeText(prefix)
        XCTAssertEqual(command("armAdd")["mark"] as? String, expectedMark, "Arm once before changing the queue")
        checkEdit(try measure("editing"), phase: "editing")
        XCTAssertTrue(show.isHittable, "Show all is reachable before expansion")
        show.tap()
        XCTAssertEqual(show.label, chinese ? "收起" : "Show less")
        _ = try measure("expanded")
        let expanded = try measure("expanded-settled")
        checkEdit(expanded, phase: "expanded")
        let button = show.frame
        let tapTop = max(try XCTUnwrap(app.navigationBarBottom), button.minY)
        let tapBottom = min(expanded["visibleBottom"] as! Double, button.maxY)
        if tapBottom - tapTop > 4 {
            let origin = app.coordinate(withNormalizedOffset: .zero)
            origin.withOffset(CGVector(dx: button.midX, dy: (tapBottom + tapTop) / 2)).tap()
        } else {
            print("ADD-PROBE Show less requires a user scroll after measuring the expanded field")
            for _ in 0..<5 where !app.isTappable(show) { app.lift(show) }
            XCTAssertTrue(show.isHittable)
            show.tap()
        }
        XCTAssertEqual(show.label, chinese ? "显示全部 7 条待办" : "Show all 7 todos")
        _ = try measure("collapsed")
        checkEdit(try measure("collapsed-settled"), phase: "collapsed")
        app.typeText("!")
        let typed = try measure("typed")
        XCTAssertEqual(typed["text"] as? String, prefix + "!")
        XCTAssertEqual(typed["original"] as? Bool, true)
        let footer = element("add-todo-button")
        XCTAssertTrue(footer.isHittable)
        footer.tap()
        wait("One add operation reached the mock Mac") {
            self.command("measureAdd")["writes"] as? [String] == [prefix + "!"]
        }
        XCTAssertTrue(element("todo-row-7").waitForExistence(timeout: 5))
        _ = try measure("added")
        let added = try measure("added-settled")
        XCTAssertTrue(checks.isEmpty, checks.joined(separator: " / "))
        let row = added["newRow"] as! [Double]
        XCTAssertGreaterThanOrEqual(row[1], try XCTUnwrap(app.navigationBarBottom) - 1)
        XCTAssertLessThanOrEqual(row[1] + row[3], added["visibleBottom"] as! Double + 1)
        XCTAssertLessThanOrEqual(added["caretBottom"] as! Double, added["visibleBottom"] as! Double + 1)
    }
}

extension AskHumanSessionPageUITests {
    func testShowAllLeavesAManuallyHiddenAddCaretAlone() throws {
        launch("todoPick", opener: "req-next")
        let add = element("todo-add-row"), show = element("todo-show-all")
        XCTAssertTrue(add.waitForExistence(timeout: 10))
        tapInPage(add)
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 8))
        app.typeText("First line\nPlan ")
        let mark = command("armAdd")["mark"] as! String
        let origin = app.coordinate(withNormalizedOffset: .zero)
        let point = origin.withOffset(CGVector(dx: 20, dy: show.frame.minY - 65))
        point.press(forDuration: 0.10, thenDragTo: point.withOffset(CGVector(dx: 0, dy: 50)), withVelocity: .slow, thenHoldForDuration: 0.25)
        let before = command("measureAdd")
        XCTAssertGreaterThan(before["caretBottom"] as! Double, before["visibleBottom"] as! Double, "The user has scrolled the caret out of the request")
        XCTAssertTrue(show.isHittable)
        origin.withOffset(CGVector(dx: show.frame.midX, dy: min(show.frame.midY, (before["visibleBottom"] as! Double) - 3))).tap()
        XCTAssertEqual(show.label, chinese ? "收起" : "Show less")
        let after = command("measureAdd")
        print("Manual Add scroll before \(before) after \(after)")
        XCTAssertEqual(after["offset"] as! Double, before["offset"] as! Double, accuracy: 1)
        XCTAssertGreaterThan(after["caretBottom"] as! Double, before["caretBottom"] as! Double + 90)
        XCTAssertEqual(after["mark"] as? String, mark)
        XCTAssertEqual(after["original"] as? Bool, true)
    }
}

extension AskHumanSessionPageUITests {
    private func projectPage() {
        launch("sessionPageNotesFirst", opener: note)
        command("project")
    }

    private func checkAddMark(_ phase: String, file: StaticString = #filePath, line: UInt = #line) {
        let sample = command("measureAdd")
        XCTAssertEqual(sample["count"] as? Int, 1, phase, file: file, line: line)
        XCTAssertEqual(sample["original"] as? Bool, true, phase, file: file, line: line)
        XCTAssertEqual(sample["first"] as? Bool, true, phase, file: file, line: line)
        XCTAssertEqual(sample["mark"] as? String, mark, phase, file: file, line: line)
        XCTAssertEqual(sample["selection"] as? [Int], [6, 9], phase, file: file, line: line)
    }

    func testTodoDraftKeepsKeyboardWhenQuestionArrives() {
        for kind in ["ordinary", "next", "strict"] {
            projectPage()
            tapInPage(element("todo-add-row"))
            XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
            app.typeText("Keep ")
            XCTAssertEqual(command("armAdd")["mark"] as? String, mark)
            let holdsList = kind != "strict"
            let original = command("measureAdd")
            command("projectQ|" + kind + (holdsList ? "|hold" : ""))
            members([note, question])
            let arrival = command("measureAdd")
            checkAddMark("Question arrived while its picker had no site")
            func contentY(_ s: [String: Any]) -> Double {
                (s["field"] as! [Double])[1] + (s["offset"] as! Double)
            }
            // A group heading can change height. The retained site precedes the question.
            XCTAssertLessThan((arrival["field"] as! [Double])[1], element("question-card-time-" + question).frame.minY)
            print("Add site before / with \(kind) question: \(contentY(original)) / \(contentY(arrival))")
            XCTAssertEqual(command("writer")["questionSite"] as? Bool, false)
            if holdsList {
                command("listReady")
                wait("The loaded question offers the writer a site") { self.command("writer")["questionSite"] as? Bool == true }
                checkAddMark("Relocated to the \(kind) question")
                XCTAssertGreaterThan((command("measureAdd")["field"] as! [Double])[1], element("question-card-time-" + question).frame.minY)
                command("finish|" + question)
                members([note])
                checkAddMark("Question withdrew")
            } else {
                command("finish|" + note)
                members([question])
                checkAddMark("Completion-only slot after the last note")
                let writer = command("writer")
                XCTAssertEqual(writer["questionSite"] as? Bool, false)
                XCTAssertEqual(writer["addCount"] as? Int, 1)
                command("link|off")
                wait("The completion writer follows the Mac offline") { self.command("writer")["writeable"] as? Bool == false }
                XCTAssertFalse(element("add-todo-button").isEnabled)
                checkAddMark("Offline preserves the unsubmitted composition")
                command("link|on")
                wait("The completion writer can add after reconnect") { self.command("writer")["writeable"] as? Bool == true }
            }
            app.typeText("!")
            XCTAssertEqual(command("measureAdd")["text"] as? String, "Keep !")
            element("add-todo-button").tap()
            wait("One project write, with the final text") { self.command("measureAdd")["writes"] as? [String] == ["Keep !"] }
            XCTAssertEqual(command("trace")["ids"] as? [String], [])
            if kind == "strict" {
                wait("Completing the retained write restores the strict form") { !self.element("todo-add-field").exists }
            } else {
                XCTAssertEqual(command("measureAdd")["text"] as? String, "")
            }
            app.terminate()
        }
    }

    func testSavedProjectDraftResumesInTheSameMarkedEditor() {
        for add in [true, false] {
            projectPage()
            command("splitProject")
            func openRow(_ id: String) {
                app.navigationBars.buttons.element(boundBy: 0).tap()
                let row = element("inbox-row-" + id)
                XCTAssertTrue(row.waitForExistence(timeout: 8))
                row.tap()
                members([id])
            }
            openRow(question)
            tapInPage(element("todo-add-row"))
            app.typeText("Saved first")
            openRow(note)
            tapInPage(element("todo-add-row"))
            app.typeText("Keep ")
            XCTAssertEqual(command("armAdd")["mark"] as? String, mark)
            command("finish|req-project-second")
            members([note, question])
            checkAddMark("The saved question draft meets the active note draft")
            XCTAssertEqual(command("writer")["addCount"] as? Int, 2)
            command("finish|" + note)
            members([question])
            checkAddMark("The note's project draft still owns the responder after its card leaves")
            let firstWrites: [String]
            if add {
                element("add-todo-button").tap()
                firstWrites = ["Keep ceshi"]
            } else {
                element("discard-todo-button").tap()
                app.alerts.firstMatch.buttons[chinese ? "放弃待办" : "Discard todo"].tap()
                firstWrites = []
            }
            print("Folded Add after submit: \(command("measureAdd")), writer \(command("writer"))")
            wait("The saved question text appears in the same editor") { self.command("measureAdd")["text"] as? String == "Saved first" }
            let resumed = command("measureAdd")
            XCTAssertEqual(resumed["count"] as? Int, 1)
            XCTAssertEqual(resumed["original"] as? Bool, true)
            XCTAssertEqual(resumed["first"] as? Bool, true)
            XCTAssertNil(resumed["mark"])
            XCTAssertEqual(resumed["selection"] as? [Int], [11, 11])
            XCTAssertEqual(resumed["writes"] as? [String], firstWrites)
            app.typeText("!")
            element("add-todo-button").tap()
            wait("Only the explicitly added drafts reach the project, in order") {
                self.command("measureAdd")["writes"] as? [String] == firstWrites + ["Saved first!"]
            }
            XCTAssertEqual(command("trace")["ids"] as? [String], [])
            app.terminate()
        }
    }

    private func showQuestionSend() {
        let next = element("next-button"), send = element("send-button")
        for _ in 0..<5 where !send.exists {
            if next.waitForExistence(timeout: 2) { next.tap() }
        }
        XCTAssertTrue(send.waitForExistence(timeout: 4))
    }

    private func trace(_ ids: [String], batches: [[String]] = [], file: StaticString = #filePath, line: UInt = #line) -> [String: Any] {
        var last: [String: Any] = [:]
        wait("Expected submissions \(ids) and batches \(batches)", file: file, line: line) {
            last = self.command("trace")
            return last["ids"] as? [String] == ids && last["batches"] as? [[String]] == batches
        }
        return last
    }

    func testPresetSendsOtherwiseEmptyMixedQuestion() {
        for existing in [false, true] {
            projectPage()
            let second = "req-note-group-2"
            command("note|2")
            command("draft|" + second + "|0|a live note")
            element("note-reply-done").tap()
            command("projectQ|ordinary")
            members([note, second, question])
            showQuestionSend()
            XCTAssertFalse(element("send-button").isEnabled, "Only note content does not answer the question")
            if existing { command("draft|" + question + "|0|already answered") }
            element("quick-reply-menu").tap()
            let preset = element("quick-reply-0")
            XCTAssertTrue(preset.isEnabled, "The preset fills the unanswered question even with an empty primary")
            preset.tap()
            _ = trace([note])
            command("ack|" + note)
            _ = trace([note, second])
            command("ack|" + second)
            let sent = trace([note, second, question])
            XCTAssertEqual(sent["texts"] as? [[String]], [[""], ["a live note"], [existing ? "already answered" : "Proceed as planned", "Proceed as planned"]])
            XCTAssertEqual(sent["choices"] as? [[[Int]]], [[[0]], [[]], [[], []]])
            XCTAssertEqual(sent["wake"] as? [Bool], [false, false, false])
            command("ack|" + question)
            app.terminate()
        }
    }

    func testMixedRetrySendsSuffixThenQuestion() throws {
        projectPage()
        let second = "req-note-group-2", third = "req-note-group-3"
        command("note|2")
        command("projectQ|ordinary")
        members([note, second, question])
        command("draft|" + question + "|0|answer")
        command("draft|" + second + "|0|reply")
        XCTAssertFalse(element("quick-reply-menu").isEnabled)
        element("note-reply-done").tap()
        command("refuse|" + second + "|timeout")
        showQuestionSend()
        element("send-button").tap()
        _ = trace([note])
        command("ack|" + note)
        _ = trace([note, second])
        wait("The failed note releases the page") { self.command("trace")["busy"] as? Bool == false }
        XCTAssertEqual((command("sample")["drafts"] as? [String: String])?[second], "reply")
        command("refuse|" + question + "|timeout")
        let retry = app.buttons[chinese ? "重新发送" : "Send again"].firstMatch
        tapInPage(retry)
        _ = trace([note, second, second])
        XCTAssertEqual(command("trace")["retries"] as? [String], [])
        command("ack|" + second)
        let prefix = [note, second, second, question]
        let failed = trace(prefix)
        wait("Question failure releases the page") { self.command("trace")["busy"] as? Bool == false }
        let envelope = try XCTUnwrap((failed["messages"] as? [String: String])?[question])
        command("note|3")
        members([third, question])
        tapInPage(retry)
        _ = trace(prefix + [third])
        XCTAssertEqual(command("trace")["retries"] as? [String], [])
        command("ack|" + third)
        wait("Retry retransmits the same question envelope") { self.command("trace")["retries"] as? [String] == [envelope] }
        let last = trace(prefix + [third])
        XCTAssertEqual(last["texts"] as? [[String]], [[""], ["reply"], ["reply"], ["answer"], [""]])
        XCTAssertEqual(last["wake"] as? [Bool], Array(repeating: false, count: 5))
        XCTAssertNil(last["receipt"])
        command("ack|" + question)
        wait("Only the question's acknowledgement grants the page receipt") { self.command("trace")["receipt"] != nil }
        XCTAssertEqual(command("trace")["tick"] as? Int, (last["tick"] as! Int) + 1)
    }
}

extension AskHumanSessionPageUITests {
    func testMixedBarChecksStrictArmedAddAndUploadPrecedence() {
        projectPage()
        tapInPage(element("todo-add-row"))
        app.typeText("project work")
        command("projectQ|strict")
        members([note, question])
        XCTAssertTrue(element("add-todo-button").isEnabled)
        element("add-todo-button").tap()
        wait("The Add action writes to the project alone") {
            self.command("measureAdd")["writes"] as? [String] == ["project work"]
        }
        showQuestionSend()
        element("quick-reply-menu").tap()
        element("directive-away").tap()
        XCTAssertTrue(element("directive-panel").exists)
        XCTAssertFalse(element("send-button").isEnabled, "A strict unanswered choice blocks an armed send")
        tapInPage(element("option-0-0"))
        XCTAssertTrue(element("send-button").isEnabled)
        command("draft|" + note + "|0|keep this reply")
        element("note-reply-done").tap()
        command("route|wake")
        XCTAssertTrue(app.staticTexts[chinese ? "发送这条回复会唤醒 Agent。" : "Sending this reply would wake the agent."].waitForExistence(timeout: 5))
        XCTAssertFalse(element("send-button").isEnabled)
        command("route|off")
        XCTAssertTrue(app.staticTexts[chinese ? "这条留言目前无法接收回复。" : "This note cannot receive a reply right now."].waitForExistence(timeout: 5))
        XCTAssertFalse(element("send-button").isEnabled, "A known undeliverable reply blocks the mixed action before the first card")
        XCTAssertEqual(command("trace")["ids"] as? [String], [])
        app.terminate()

        projectPage()
        command("projectQ|ordinary")
        members([note, question])
        command("draft|" + question + "|0|answer")
        command("upload|" + note)
        element("note-reply-done").tap()
        showQuestionSend()
        element("send-button").tap()
        wait("The first note is uploading before its envelope") { self.command("trace")["uploadHeld"] as? Bool == true }
        XCTAssertFalse(element("quick-reply-menu").isEnabled, "No preset can submit over the active upload")
        XCTAssertFalse(element("send-button").isEnabled)
        XCTAssertTrue(app.progressIndicators.firstMatch.exists, "The question footer shows the uploading note's progress")
        XCTAssertEqual(command("trace")["ids"] as? [String], [])
        command("releaseUpload")
        _ = trace([note])
        command("refuse|" + question + "|timeout")
        command("ack|" + note)
        _ = trace([note, question])
        let why = app.staticTexts[chinese ? "电脑未及时响应。" : "The computer did not answer in time."]
        XCTAssertTrue(why.waitForExistence(timeout: 5))
        tapInPage(app.buttons[chinese ? "放弃" : "Discard"].firstMatch)
        wait("Discarding the failed envelope clears its reason from the question card") { !why.exists }
    }
}

extension AskHumanSessionPageUITests {
    private var cancelTitle: String { chinese ? "取消请求" : "Cancel request" }
    private var keepTitle: String { chinese ? "保留" : "Keep it" }
    private var cancelDialog: XCUIElement { app.sheets.firstMatch }

    private func openCancelDialog() {
        element("request-menu").tap()
        let cancel = app.buttons[cancelTitle].firstMatch
        XCTAssertTrue(cancel.waitForExistence(timeout: 4))
        cancel.tap()
        // The destructive button is left out while the page cannot be cancelled, so wait for the dialog itself.
        XCTAssertTrue(cancelDialog.waitForExistence(timeout: 5))
    }

    /// Keeps the request. iOS 18 shows the dialog as an action sheet with a "Keep it" button; iOS 26 anchors it to the
    /// page as a popover that has no cancel button, and a tap outside it keeps the request. The tap lands in the
    /// margin beside the popover, above the keyboard.
    private func keepDialog() {
        let keep = cancelDialog.buttons[keepTitle]
        if keep.exists {
            keep.tap()
        } else {
            app.otherElements["PopoverDismissRegion"].coordinate(withNormalizedOffset: CGVector(dx: 0.04, dy: 0.5)).tap()
        }
        wait("The dialog went away") { !self.cancelDialog.exists }
    }

    private func summaryText() -> String {
        let prefix = chinese ? "将取消" : "question"
        let message = cancelDialog.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", prefix)).firstMatch
        return message.label
    }

    private func recordCancel(_ name: String) throws {
        let shot = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: shot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        if let path = ProcessInfo.processInfo.environment["AH_UI_SHOTS"] {
            let dir = URL(fileURLWithPath: path)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            try shot.pngRepresentation.write(to: dir.appendingPathComponent(name + ".png"))
            let submissions = try JSONSerialization.data(withJSONObject: command("trace"), options: [.prettyPrinted, .sortedKeys])
            try submissions.write(to: dir.appendingPathComponent(name + ".json"))
        }
    }

    func testCancelSummaryFreezesMembersAndKeepPreservesDrafts() throws {
        let second = "req-note-group-2", late = "req-note-group-5"
        launch("sessionPageWebLimit", opener: second)
        command("project")
        command("finish|req-note-group-4")
        command("finish|req-note-group-3")
        command("projectQ|ordinary")
        members([note, second, question])
        tapInPage(element("note-slot-" + second))
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        armNote([note, second, question])
        command("cancelDetails")
        let before = command("cancelDrafts") as NSDictionary
        openCancelDialog()
        XCTAssertEqual(command("sample")["mark"] as? String, mark, "Presenting the dialog preserves the responder and composition")
        let message = summaryText()
        print("Frozen discard summary at \(app.windows.firstMatch.frame.width) pt: \(message)")
        let expected = chinese
            ? "将取消 1 个提问。 将把 2 条留言标为已收到。 同时丢弃留言回复 1 条、已选选项 1 个、文字答案 1 段、图片 1 张、文件 1 个、已保存的附注 2 条、已选待办 1 项、已选指令 1 条、指令附言 1 条和待办草稿 1 份。"
            : "1 question will be cancelled. 2 notes will be marked as received. Also discard 1 note reply, 1 selected option, 1 text answer, 1 image, 1 file, 2 saved annotations, 1 selected todo, 1 armed instruction, 1 instruction note, and 1 todo draft."
        XCTAssertEqual(message, expected)
        XCTAssertTrue(cancelDialog.buttons[cancelTitle].isHittable)
        try recordCancel("filled-discard-summary")
        keepDialog()
        XCTAssertEqual(command("sample")["mark"] as? String, mark, "Keep preserves the original responder, marked range and both selection endpoints")
        XCTAssertEqual(command("cancelDrafts") as NSDictionary, before, "Keep preserves replies, selections, saved annotations and draft save times")
        _ = trace([])
        openCancelDialog()
        command("note|5")
        members([note, second, late, question])
        command("draft|" + late + "|0|outside the confirmation")
        command("draft|" + question + "|0|")
        XCTAssertEqual(summaryText(), message, "An arrival and an edit under the dialog cannot change its summary")
        cancelDialog.buttons[cancelTitle].tap()
        let batches = [[note, second]]
        _ = trace([], batches: batches)
        command("ackBatch|" + note)
        let sent = trace([question], batches: batches)
        XCTAssertEqual(sent["actions"] as? [String], ["cancel"])
        XCTAssertEqual(sent["choices"] as? [[[Int]]], [[]])
        XCTAssertEqual(sent["texts"] as? [[String]], [[]])
        members([late, question])
        command("ack|" + question)
        members([late])
        XCTAssertEqual((command("sample")["drafts"] as? [String: String])?[late], "outside the confirmation")
        XCTAssertNil(command("trace")["receipt"])
        XCTAssertEqual(command("writer")["draft"] as? String, "", "A received or cancelled card leaves no project draft in the live field")
        try recordCancel("late-note-after-confirmation")
    }

    func testCancelRechecksTheConnectionWhileConfirming() {
        launch("sessionPageMixed", opener: note)
        command("project")
        openCancelDialog()
        command("link|off")
        wait("The confirmed members went offline") { self.command("trace")["ready"] as? Bool == false }
        let destructive = cancelDialog.buttons[cancelTitle]
        if destructive.exists && destructive.isEnabled { destructive.tap() } else { keepDialog() }
        _ = trace([])
        element("request-menu").tap()
        XCTAssertTrue(element("request-menu-remove").waitForExistence(timeout: 5), "An offline Mac offers to remove the page for now")
        XCTAssertFalse(app.buttons[cancelTitle].exists, "There is no cancelling an offline Mac, as on the singleton page")
        XCTAssertFalse(element("retry-cancellation").exists, "A blocked confirmation cannot create a new retry")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.72)).tap()
        command("link|on")
        wait("The connection is ready again") { self.command("trace")["ready"] as? Bool == true }
        _ = trace([])
    }

    func testCancelCannotBeConfirmedWhileThePageIsBeingSent() {
        launch("sessionPageMixed", opener: note)
        command("project")
        openCancelDialog()
        cancelDialog.buttons[cancelTitle].tap()
        _ = trace([note])
        openCancelDialog()
        let destructive = cancelDialog.buttons[cancelTitle]
        XCTAssertFalse(destructive.exists && destructive.isEnabled, "A page that is still sending cannot start a second cancellation")
        keepDialog()
        _ = trace([note])
        command("ack|" + note)
        _ = trace([note, question])
        command("ack|" + question)
        wait("The first cancellation ran to its end") { self.command("trace")["outcome"] as? String == "cancelled" }
    }

    func testCancelFromSingletonDialogDoesNotAdoptArrivingNotes() {
        for opener in [question, note] {
            launch(opener == question ? "sessionPageQuestionFirst" : "sessionPageMixed", opener: opener)
            command("project")
            if opener == note { command("finish|" + note) }
            members([question])
            openCancelDialog()
            XCTAssertTrue(cancelDialog.staticTexts[chinese ? "会告知 Agent 你已取消。" : "The Agent is told that you cancelled."].exists)
            let late = "req-note-group-2"
            command("note|2")
            members([late, question])
            cancelDialog.buttons[cancelTitle].tap()
            XCTAssertEqual(trace([question])["actions"] as? [String], ["cancel"], "The singleton dialog authorized only its question")
            command("ack|" + question)
            members([late])
            XCTAssertNil(command("trace")["receipt"])
            app.terminate()
        }
    }

    func testPlainCancelSupersedesAnOutstandingRetry() throws {
        launch("sessionPageMixed", opener: note, extra: ["-AHAdvanceHold", "30"])
        command("project")
        command("refuse|" + note + "|unavailable")
        openCancelDialog()
        XCTAssertEqual(summaryText(), chinese ? "将取消 1 个提问。 将把 1 条留言标为已收到。" : "1 question will be cancelled. 1 note will be marked as received.",
                       "An empty page still asks for confirmation and lists no discarded content")
        cancelDialog.buttons[cancelTitle].tap()
        _ = trace([note, question])
        command("ack|" + question)
        members([note])
        wait("Cancel returned the failed note") { self.command("trace")["busy"] as? Bool == false }
        let unavailable = chinese ? "这条留言目前无法接收回复。" : "This note cannot receive a reply right now."
        XCTAssertEqual(app.staticTexts.matching(identifier: unavailable).count, 1, "The note's refusal appears once on its card")
        element("request-menu").tap()
        XCTAssertTrue(element("retry-cancellation").waitForExistence(timeout: 5))
        try recordCancel("cancel-survivor")
        command("note|2")
        let late = "req-note-group-2"
        projected(late, [late])
        members([note])
        command("draft|" + late + "|0|Only on the sibling")
        app.buttons[cancelTitle].tap()
        XCTAssertEqual(summaryText(), chinese ? "将取消 0 个提问。 将把 1 条留言标为已收到。" : "0 questions will be cancelled. 1 note will be marked as received.",
                       "Plain Cancel counts the survivor on the held page")
        cancelDialog.buttons[cancelTitle].tap()
        _ = trace([note, question, note])
        command("ack|" + note)
        wait("A fresh notes-only confirmation ends with the ordinary note receipt") { self.command("trace")["outcome"] as? String == "answered" }
        _ = trace([note, question, note])
        projected(late, [late])
        XCTAssertTrue((command("rows")["unread"] as? [String])?.contains(late) == true)
        command("notification|" + late)
        members([late])
        XCTAssertEqual((command("sample")["drafts"] as? [String: String])?[late], "Only on the sibling")
        XCTAssertFalse(element("retry-cancellation").exists)
    }

    func testRetryCancellationInMoreHandlesANoteOrQuestionSurvivorWithoutConfirmingAgain() throws {
        for failed in [note, question] {
            launch("sessionPageMixed", opener: note, extra: ["-AHAdvanceHold", "30"])
            command("project")
            command("refuse|" + failed + (failed == note ? "|needsWake" : "|timeout"))
            openCancelDialog()
            cancelDialog.buttons[cancelTitle].tap()
            if failed == question {
                _ = trace([note])
                command("ack|" + note)
            }
            _ = trace([note, question])
            if failed == note { command("ack|" + question) }
            members([failed])
            wait("Cancel returned the failed card") { self.command("trace")["busy"] as? Bool == false }
            let reason = failed == note
                ? (chinese ? "电脑要求唤醒 Agent。" : "The computer asked to wake the agent.")
                : (chinese ? "电脑未及时响应。" : "The computer did not answer in time.")
            XCTAssertTrue(app.staticTexts[reason].exists, "Show the cancellation refusal on its owner")
            element("request-menu").tap()
            let retry = element("retry-cancellation")
            XCTAssertTrue(retry.waitForExistence(timeout: 5))
            XCTAssertEqual(retry.label, chinese ? "重试取消" : "Retry cancellation")
            retry.tap()
            let tried = trace([note, question, failed])
            XCTAssertFalse(cancelDialog.exists, "The original confirmation covers the retry")
            XCTAssertEqual(tried["actions"] as? [String], ["send", "cancel", failed == note ? "send" : "cancel"])
            command("ack|" + failed)
            wait("The original question earns exactly one Cancelled receipt") { self.command("trace")["outcome"] as? String == "cancelled" }
            XCTAssertEqual(command("trace")["tick"] as? Int, 2)
            let receipt = element("sent-receipt")
            XCTAssertTrue(receipt.waitForExistence(timeout: 5))
            XCTAssertTrue(receipt.label.contains(chinese ? "已取消" : "Cancelled"), receipt.label)
            try recordCancel("cancelled-" + failed)
            app.terminate()
        }
    }

    func testFailedNoteCancellationLeavesItsRetryToMore() {
        launch("sessionPageMixed", opener: note, extra: ["-AHAdvanceHold", "30"])
        command("project")
        command("refuse|" + note + "|timeout")
        command("refuse|" + question + "|timeout")
        openCancelDialog()
        cancelDialog.buttons[cancelTitle].tap()
        _ = trace([note, question])
        wait("Cancel returned both cards") { self.command("trace")["busy"] as? Bool == false }
        members([note, question])
        XCTAssertTrue(app.staticTexts[chinese ? "电脑未及时响应。" : "The computer did not answer in time."].firstMatch.exists)
        XCTAssertEqual(
            app.staticTexts.matching(identifier: chinese ? "你的回复未送达" : "Your reply was not delivered").count, 1,
            "Only the question offers its own cancel envelope again: sending the page again would answer it"
        )
        element("request-menu").tap()
        XCTAssertTrue(element("retry-cancellation").waitForExistence(timeout: 5))
    }

    func testReopeningTheSameRouteShowsTheFailedNotesOwnRetry() {
        let late = "req-note-group-3"
        launch("sessionPageNotesFirst", opener: "req-migration")
        command("project")
        command("boundary|summary")
        command("boundaryNote|3")
        command("notification|" + late)
        members([note, late])
        command("boundary|full")
        members([note, question])

        command("refuse|" + note + "|timeout")
        openCancelDialog()
        cancelDialog.buttons[cancelTitle].tap()
        _ = trace([note, question])
        command("ack|" + question)
        members([note])
        let timeout = app.staticTexts[chinese ? "电脑未及时响应。" : "The computer did not answer in time."]
        XCTAssertTrue(timeout.waitForExistence(timeout: 5))

        command("notification|" + late)
        members([note, late])
        XCTAssertTrue(element("note-card-time-" + late).waitForExistence(timeout: 5))
        let retry = app.buttons[chinese ? "重新发送" : "Send again"]
        XCTAssertTrue(retry.waitForExistence(timeout: 5), "The new visit shows the failed note's ordinary retry")
        XCTAssertFalse(timeout.exists, "The previous visit owned the cancellation failure")
        _ = trace([note, question])
    }

    func testCancelStoppedByAnOfflineMacSaysSoInTheAppsLanguage() {
        launch("sessionPageMixed", opener: note, extra: ["-AHAdvanceHold", "30"])
        command("project")
        openCancelDialog()
        cancelDialog.buttons[cancelTitle].tap()
        _ = trace([note])
        command("link|off")
        wait("The Mac went offline") { self.command("trace")["ready"] as? Bool == false }
        command("ack|" + note)
        members([question])
        wait("Cancel returned the question") { self.command("trace")["busy"] as? Bool == false }
        let why = chinese ? "电脑已离线，草稿已保留，请在它恢复后重试。" : "The computer is offline. Your draft is kept. Try again when it is back."
        XCTAssertTrue(app.staticTexts[why].waitForExistence(timeout: 5))
        command("link|on")
    }
}


extension AskHumanSessionPageUITests {
    func testNoteDepartureInsideTheViewportMovesTheCardsAroundItInOneStep() throws {
        launch("sessionPageWebLimit", opener: note, extra: largeText)
        command("note|5")
        command("note|6")
        members((1...6).map { "req-note-group-\($0)" })
        func header(_ index: Int) -> XCUIElement { element("note-card-time-req-note-group-\(index)") }
        let top = try XCTUnwrap(app.navigationBarBottom), bottom = element("note-action").frame.minY
        position(header(3), at: top + 90, top: top, bottom: bottom)
        XCTAssertGreaterThan(header(3).frame.minY - top, 20, "The card that leaves is in view")
        XCTAssertLessThan(header(4).frame.minY - top, bottom - top - 60, "The card after it is in view")
        let around = ["req-note-group-2", "req-note-group-4"]
        for id in around { command("probe|start|" + id) }
        command("finish|req-note-group-3")
        members([1, 2, 4, 5, 6].map { "req-note-group-\($0)" })
        for id in around {
            XCTAssertLessThanOrEqual(placesAfterQuiet(of: id).count, 2, "\(id) moved once, not through the places between")
        }
    }

    func testNoteArrivingAboveTheReaderIsPutInWithoutSlidingTheQuestion() throws {
        launch("sessionPageQuestionFirst", opener: question, extra: largeText + ["-AHReadingPassage", "YES"])
        let top = try XCTUnwrap(app.navigationBarBottom), barTop = try XCTUnwrap(app.answerBarTop)
        position(element("answer-text-0"), at: (top + barTop) / 2, top: top, bottom: barTop)
        command("probe|start|" + question + "|question-0")
        command("note|1")
        members([note, question])
        XCTAssertLessThanOrEqual(placesAfterQuiet(of: question).count, 2, "The question moved once, not through the places between")
    }

    func testNoteWithAWebBodyArrivingAboveTheReaderLeavesTheQuestionWhereItIsWhileItLoads() throws {
        launch("sessionPageQuestionFirst", opener: question, web: true, extra: largeText + ["-AHReadingPassage", "YES"])
        let top = try XCTUnwrap(app.navigationBarBottom), barTop = try XCTUnwrap(app.answerBarTop)
        position(element("answer-text-0"), at: (top + barTop) / 2, top: top, bottom: barTop)
        let heading = app.staticTexts["Passage 1. Which part of the timeout review needs a change?"].firstMatch
        if heading.frame.minY > top - 4 { position(heading, at: top - 22, top: top, bottom: barTop) }
        XCTAssertGreaterThan(geometry(0)["distance"]!, 0, "The first sub-question crosses the visible top: it is the reader's passage")
        command("probe|start|" + question + "|question-0")
        holdNote(1)
        members([note, question])
        RunLoop.current.run(until: Date().addingTimeInterval(0.6))
        command("release")
        XCTAssertEqual(placesAfterQuiet(of: question).count, 1, "The question never leaves its place, while the body is held or after it is laid out")
    }
}

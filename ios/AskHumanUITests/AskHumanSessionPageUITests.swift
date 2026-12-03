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
        XCTAssertEqual(command("arm|" + initial.joined(separator: ","))["mark"] as? String, mark,
                       "Arm the original note responder before releasing membership")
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

    func testQuestionArrivesDuringMarkedNoteEditing() {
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

    func testQuestionWithdrawalPreservesSurvivingNoteEditor() {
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
            let bar = ["send-button", "next-button", "note-action"].map(element).first(where: \.exists)!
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
        let row = element("inbox-row-" + question)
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

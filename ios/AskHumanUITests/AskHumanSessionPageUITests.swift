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
        launch("noteGroupMixed", opener: "req-note-group-2", extra: largeText + [
            "-AHEndAfter", "24", "-AHEndHow", "answeredElsewhere", "-AHEndBy", "Mac"
        ])
        try checkNoteDeparture(positionedNote: 3, distance: 100) {}
    }

    func testNoteDeparturePreservesTheNextVisibleNoteInTheSessionVisit() throws {
        launch("sessionPageWebLimit", opener: note, extra: largeText)
        command("note|5")
        command("note|6")
        members((1...6).map { "req-note-group-\($0)" })
        try checkNoteDeparture(positionedNote: 2, distance: -30) {
            command("finish|req-note-group-2")
            members([1,3,4,5,6].map { "req-note-group-\($0)" })
        }
    }

    private func checkNoteDeparture(positionedNote: Int, distance: CGFloat, finish: () -> Void) throws {
        func header(_ index: Int) -> XCUIElement { element("note-card-time-req-note-group-\(index)") }
        let top = try XCTUnwrap(app.navigationBarBottom), bottom = element("note-action").frame.minY
        position(header(positionedNote), at: top + distance, top: top, bottom: bottom)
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
        XCTAssertEqual(newest.value as? String, "Expanded")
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
        XCTAssertEqual(newest.value as? String, "Expanded")
        command("finish|" + note)
        members(["req-note-group-2", "req-note-group-3", question])
        XCTAssertEqual(exchanges.allElementsBoundByIndex.map(\.label), labels)
        XCTAssertEqual(newest.value as? String, "Expanded")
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

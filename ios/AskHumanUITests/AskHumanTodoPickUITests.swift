import XCTest

/// The project's todos in the answer form (`docs/specs/special-replies.md` D28/D29, `docs/specs/todo-list-actions.md`)
/// through the real UI over the mock Macs, in English or Chinese (`TEST_RUNNER_AH_UI_LANG=zh-Hans`). The `todoPick`
/// scenario gives the Home MacBook Pro's requests a queue of seven todos and Macs that take them with an answer; the plain
/// demo has Macs from before that. `req-stop-ask` is a Stop confirmation of the same project and `req-fresh` an ask of
/// a project that has no todos.
@MainActor
final class AskHumanTodoPickUITests: XCTestCase {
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

    /// `hold` is how long the notes over the list ("Completed … · Undo") stay: long enough for a slow simulator, unless a
    /// test is about them going.
    @discardableResult
    private func launch(_ scenario: String = "todoPick", hold: Double = 30) -> XCUIApplication {
        let app = XCUIApplication()
        let locale = language == "en" ? "en_US" : "zh_CN"
        app.launchArguments = [
            "-AHMock", "YES", "-AHScenario", scenario, "-AHLatency", "0.05", "-AHAutoAdvance", "NO", "-AHWebMarkdown", "NO",
            "-AHTodoNoteHold", "\(hold)",
            "-AppleLanguages", "(\(language))", "-AppleLocale", locale,
        ]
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

    private func localized(_ en: String, _ zh: String) -> String { language == "en" ? en : zh }

    private func shot(_ name: String) {
        let screenshot = XCUIScreen.main.screenshot()
        if let folder = ProcessInfo.processInfo.environment["AH_UI_SHOTS"], !folder.isEmpty {
            let url = URL(fileURLWithPath: folder).appendingPathComponent("\(language)-\(name).png")
            try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? screenshot.pngRepresentation.write(to: url)
            return
        }
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// The inbox is a lazy list: a row below the fold is only made once it is scrolled to.
    private func openRequest(_ id: String) {
        var scrolls = 0
        while !element("inbox-row-\(id)").waitForExistence(timeout: scrolls == 0 ? 20 : 2), scrolls < 4 {
            app.swipeUp()
            scrolls += 1
        }
        requireElement("inbox-row-\(id)").tap()
    }

    /// A finger on a row, sideways: from `from` to `to`, as fractions of the row's width.
    private func drag(_ id: String, from: CGFloat, to: CGFloat) {
        let row = element(id)
        let start = row.coordinate(withNormalizedOffset: CGVector(dx: from, dy: 0.5))
        let end = row.coordinate(withNormalizedOffset: CGVector(dx: to, dy: 0.5))
        start.press(forDuration: 0.05, thenDragTo: end)
    }

    /// Opens the card of an ordinary ask (it is folded at first), with `row` in view.
    private func openTheCard(_ row: String = "todo-row-0") {
        XCTAssertTrue(reveal("todo-pick-header"), "the card under the last question")
        element("todo-pick-header").tap()
        requireElement(row)
    }

    private let texts = [
        "补全 Agents 列表的空态", "实现通知扩展的解密", "整理 Markdown 渲染的快照测试", "把弹窗里的待办面板同步到手机，选中后随回答一起发送",
        "设置页增加离开模式的说明文案", "排查 Windows 下托盘图标偏移", "给 CLI 增加 --escalate 参数的文档",
    ]

    /// Types into the add row's input, the way the keyboard does.
    private func type(_ text: String) {
        let field = requireElement("todo-add-field")
        field.tap()
        field.typeText(text)
    }

    private func writeTodoDraft(_ text: String) {
        launch()
        openRequest("req-migration")
        openTheCard()
        XCTAssertTrue(reveal("todo-add-row"))
        element("todo-add-row").tap()
        type(text)
    }

    /// Scrolls until the element exists (a lazy form only makes the rows near the visible area), then until it sits
    /// clear of the bars. `false` when it never showed up.
    @discardableResult
    private func reveal(_ id: String, maxSwipes: Int = 10) -> Bool {
        var swipes = 0
        while !element(id).exists, swipes < maxSwipes {
            app.swipeUp(velocity: .slow)
            swipes += 1
        }
        guard element(id).exists else { return false }
        let screen = app.windows.firstMatch.frame
        for _ in 0..<8 {
            let frame = element(id).frame
            if frame.minY > 120, frame.maxY < screen.height - 220 { break }
            // A drag as long as the distance still to go (a swipe is about as long as the screen is high, which on a
            // tall phone carries the row past the clear part and back again for ever), held at the end so the page
            // does not coast on.
            let wanted = screen.height * 0.42 - frame.midY
            let travel = max(-screen.height * 0.3, min(screen.height * 0.3, wanted))
            let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: travel < 0 ? 0.62 : 0.38))
            start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: travel)), withVelocity: .slow, thenHoldForDuration: 0.2)
        }
        return true
    }

    /// Scrolls the form without dragging its keyboard away.
    private func scrollAboveKeyboard(towardTop: Bool) {
        let top = app.coordinate(withNormalizedOffset: CGVector(dx: 0.35, dy: 0.14))
        let bottom = app.coordinate(withNormalizedOffset: CGVector(dx: 0.35, dy: 0.42))
        let (start, end) = towardTop ? (top, bottom) : (bottom, top)
        start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .fast, thenHoldForDuration: 0)
    }

    /// Moves the page until a tap in the middle of the field reaches it, clear of the bars over the page (see
    /// `AnswerBarSupport.swift`). A field that cannot be put there fails here, not a minute later in `typeText`.
    private func liftAboveTheBar(_ field: XCUIElement) {
        for _ in 0..<4 where !app.isTappable(field) { app.lift(field) }
        XCTAssertTrue(app.isTappable(field), "a tap in the middle of \(field.identifier) reaches it")
    }

    private func answered(_ n: Int, of total: Int) -> String {
        localized("Answered \(n)/\(total)", "已回答 \(n)/\(total)")
    }

    private func selected(_ n: Int) -> String { localized("\(n) selected", "已选 \(n)") }

    // MARK: an ordinary question

    func testTheTodosCardIsFoldedAndOpensToRowsThatCanBePicked() {
        launch()
        openRequest("req-migration")
        XCTAssertTrue(reveal("todo-pick-header"), "the card under the last question")
        XCTAssertFalse(element("todo-row-0").exists, "folded: a single line")
        XCTAssertFalse(element("todo-pick-count").exists, "nothing is picked yet")
        shot("todo-pick-1-folded")

        element("todo-pick-header").tap()
        requireElement("todo-row-0")
        XCTAssertTrue(element("todo-row-6").exists, "the whole queue of seven")
        XCTAssertTrue(requireElement("todo-pick-footnote").exists)

        reveal("todo-row-1")
        element("todo-row-1").tap()
        reveal("todo-row-3")
        element("todo-row-3").tap()
        XCTAssertTrue(element("todo-row-1").isSelected)
        XCTAssertTrue(element("todo-row-3").isSelected)
        XCTAssertFalse(element("todo-row-0").isSelected, "several can be on together")
        XCTAssertEqual(requireElement("todo-pick-count").label, selected(2))
        shot("todo-pick-2-picked")

        element("todo-row-1").tap()
        XCTAssertFalse(element("todo-row-1").isSelected, "tapping again lets go")
        XCTAssertEqual(requireElement("todo-pick-count").label, selected(1))
    }

    func testATodoAloneIsAnAnswerAndStaysInTheQueueOnceSent() {
        launch()
        openRequest("req-migration")
        XCTAssertTrue(reveal("todo-pick-header"))
        element("todo-pick-header").tap()
        reveal("todo-row-0")
        element("todo-row-0").tap()
        reveal("todo-row-3")
        element("todo-row-3").tap()
        let send = requireElement("send-button")
        XCTAssertTrue(send.isEnabled)
        send.tap()
        XCTAssertTrue(gone("inbox-row-req-migration", timeout: 15))

        // The picks stay available, but the new request has its own selection.
        openRequest("req-next")
        XCTAssertFalse(requireElement("todo-row-0").isSelected)
        XCTAssertFalse(requireElement("todo-row-3").isSelected)
        XCTAssertEqual(requireElement("todo-show-all").label, localized("Show all 7 todos", "显示全部 7 条待办"))
        shot("todo-pick-3-after-send")
    }

    func testASelectOnlyRequestHasNoTodosCard() {
        launch()
        openRequest("req-select")
        requireElement("option-0-0")
        XCTAssertFalse(reveal("todo-pick-header", maxSwipes: 2))
    }

    // MARK: What's next

    func testWhatsNextListsTheFirstFiveAndShowAllOpensTheRest() {
        launch()
        openRequest("req-next")
        requireElement("todo-row-0")
        XCTAssertTrue(element("todo-row-4").exists)
        XCTAssertFalse(element("todo-row-5").exists, "the first five")
        XCTAssertFalse(element("option-0-0").exists, "the queue takes the place of the todos the question carried")
        let counts = requireElement("todo-row-3").label
        XCTAssertTrue(counts.contains(localized("Attachments: 1", "附件：1")), counts)
        XCTAssertTrue(counts.contains(localized("Discussion entries: 1", "讨论：1 条")), counts)
        shot("todo-next-1-first-five")

        let showAll = requireElement("todo-show-all")
        XCTAssertEqual(showAll.label, localized("Show all 7 todos", "显示全部 7 条待办"))
        liftAboveTheBar(showAll)
        showAll.tap()
        reveal("todo-row-6")
        XCTAssertTrue(element("todo-row-6").exists)
        XCTAssertEqual(requireElement("todo-show-all").label, localized("Show less", "收起"))
        shot("todo-next-2-all")

        element("todo-row-6").tap()
        XCTAssertTrue(element("todo-row-6").isSelected)
        XCTAssertEqual(requireElement("answered-count").label, answered(1, of: 1))
    }

    func testWhatsNextTakesOneTodoAtATimeAndSendsIt() {
        launch()
        openRequest("req-next")
        requireElement("todo-row-0").tap()
        element("todo-row-1").tap()
        XCTAssertTrue(element("todo-row-1").isSelected)
        XCTAssertFalse(element("todo-row-0").isSelected, "the next task is one thing")
        let send = requireElement("send-button")
        XCTAssertTrue(send.isEnabled)
        send.tap()
        XCTAssertTrue(gone("inbox-row-req-next", timeout: 15))
    }

    // MARK: a Mac from before it

    func testAMacFromBeforeTheTodoPickerShowsNoCardAndKeepsWhatTheQuestionCarries() {
        launch("demo")
        openRequest("req-migration")
        XCTAssertFalse(reveal("todo-pick-header", maxSwipes: 4), "the Mac would drop the ids")
        app.terminate()

        launch("demo")
        openRequest("req-next")
        requireElement("option-0-0")
        XCTAssertFalse(element("todo-row-0").exists)
        XCTAssertFalse(element("todo-show-all").exists)
        XCTAssertFalse(element("todo-add-row").exists, "nothing to add to: the Mac keeps its own")
    }

    // MARK: completing and deleting in place (docs/specs/todo-list-actions.md D12)

    func testSwipingATodoAllTheWayAcrossCompletesItAndTheNoteTakesItBack() {
        launch()
        openRequest("req-migration")
        openTheCard()
        reveal("todo-row-1")
        drag("todo-row-1", from: 0.08, to: 0.97)
        requireElement("todo-undo")
        XCTAssertTrue(gone("todo-row-6"), "seven are six")
        XCTAssertTrue(element("todo-row-1").label.contains(texts[2]), "the ones below came up")
        shot("todo-actions-1-completed")

        requireElement("todo-undo-button").tap()
        requireElement("todo-row-6")
        XCTAssertTrue(element("todo-row-1").label.contains(texts[1]), "back in the place it had")
        XCTAssertTrue(gone("todo-undo"))
    }

    func testASwipeThatStopsHalfWayLeavesTheButtonToPress() {
        launch()
        openRequest("req-migration")
        openTheCard()
        reveal("todo-row-0")
        drag("todo-row-0", from: 0.08, to: 0.32)
        let complete = requireElement("todo-swipe-complete-0")
        XCTAssertTrue(element("todo-row-6").exists, "a half swipe does nothing by itself")
        shot("todo-actions-2-open")
        complete.tap()
        XCTAssertTrue(gone("todo-row-6"))
        requireElement("todo-undo")
    }

    func testSwipingLeftShowsDeleteAndOnlyPressingItDeletes() {
        launch()
        openRequest("req-migration")
        openTheCard()
        reveal("todo-row-2")
        drag("todo-row-2", from: 0.95, to: 0.05)
        let delete = requireElement("todo-swipe-delete-2")
        XCTAssertTrue(element("todo-row-6").exists, "across the whole row it still only shows the button")
        shot("todo-actions-3-delete")
        delete.tap()
        XCTAssertTrue(gone("todo-row-6"))
        XCTAssertFalse(element("todo-undo").exists, "a deleted todo has no way back")
        XCTAssertTrue(element("todo-row-2").label.contains(texts[3]))
    }

    func testATapOnARowThatIsOpenOnlyClosesIt() {
        launch()
        openRequest("req-migration")
        openTheCard()
        reveal("todo-row-1")
        drag("todo-row-1", from: 0.95, to: 0.55)
        requireElement("todo-swipe-delete-1")
        element("todo-row-1").tap()
        XCTAssertTrue(gone("todo-swipe-delete-1"))
        XCTAssertFalse(element("todo-row-1").isSelected, "the tap closed the row; it did not pick the todo")
    }

    func testAnOpenRowClosesWhenAnotherOneIsSwiped() {
        launch()
        openRequest("req-migration")
        openTheCard()
        reveal("todo-row-1")
        drag("todo-row-0", from: 0.95, to: 0.55)
        requireElement("todo-swipe-delete-0")
        drag("todo-row-1", from: 0.95, to: 0.55)
        requireElement("todo-swipe-delete-1")
        XCTAssertTrue(gone("todo-swipe-delete-0"), "one row is open at a time")
    }

    func testARowThatIsSwipedOpenKeepsItsHeightAndTheRowsUnderIt() {
        launch()
        openRequest("req-migration")
        openTheCard()
        reveal("todo-row-2")
        let before = element("todo-row-2").frame.minY
        let height = element("todo-row-1").frame.height
        drag("todo-row-1", from: 0.95, to: 0.55)
        requireElement("todo-swipe-delete-1")
        XCTAssertEqual(element("todo-row-2").frame.minY, before, accuracy: 1, "the buttons are behind the row, not part of its height")
        XCTAssertEqual(element("todo-row-1").frame.height, height, accuracy: 1)
        XCTAssertEqual(element("todo-swipe-delete-1").frame.height, height, accuracy: 1, "the button is as tall as its row")
    }

    func testAScrollThatStartsOnARowStillScrollsThePage() {
        launch()
        openRequest("req-migration")
        openTheCard()
        reveal("todo-row-5")
        let before = element("todo-row-5").frame.minY
        element("todo-row-4").swipeUp(velocity: .slow)
        var moved = element("todo-row-5").frame.minY != before
        if !moved {
            // The page was already at its end: the way back is the other direction.
            element("todo-row-4").swipeDown(velocity: .slow)
            moved = element("todo-row-5").frame.minY != before
        }
        XCTAssertTrue(moved, "the page moved")
        XCTAssertFalse(element("todo-undo").exists, "and nothing was done to the rows under the finger")
        XCTAssertTrue(element("todo-row-6").exists)
    }

    /// A finger that comes down on a row, stays a moment and then drags the page up or down at a walking pace, the way a
    /// hand does (the synthesized swipe above starts moving at once). On iOS 27 a drag gesture on the row took the page's
    /// scroll away from such a finger. `sideways` makes the movement lean to the side, as a thumb's arc does.
    private func scrollFromARow(_ id: String, linger: TimeInterval, sideways: CGFloat = 0, file: StaticString = #filePath, line: UInt = #line) {
        let row = element(id)
        let before = row.frame.minY
        var moved = false
        for direction: CGFloat in [-1, 1] where !moved {
            let start = row.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            let end = start.withOffset(CGVector(dx: sideways * direction, dy: 150 * direction))
            start.press(forDuration: linger, thenDragTo: end, withVelocity: .slow, thenHoldForDuration: 0.1)
            moved = abs(element(id).frame.minY - before) > 20
        }
        XCTAssertTrue(moved, "the page moved under a finger that started on \(id)", file: file, line: line)
        XCTAssertFalse(element("todo-undo").exists, "and nothing was done to the row", file: file, line: line)
        XCTAssertFalse(element("todo-swipe-complete-3").exists, "and it was not swiped open", file: file, line: line)
        XCTAssertFalse(element("todo-swipe-delete-3").exists, "and it was not swiped open", file: file, line: line)
    }

    func testAFingerThatLingersOnARowBeforeScrollingStillScrollsThePage() {
        launch()
        openRequest("req-migration")
        openTheCard()
        reveal("todo-row-3")
        scrollFromARow("todo-row-3", linger: 0.3)
        XCTAssertTrue(element("todo-row-6").exists)
    }

    func testAScrollThatLeansToTheSideStillScrollsThePage() {
        launch()
        openRequest("req-migration")
        openTheCard()
        reveal("todo-row-3")
        // About 14 degrees off the vertical: still the page's, not a swipe of the row.
        scrollFromARow("todo-row-3", linger: 0.1, sideways: 36)
        XCTAssertTrue(element("todo-row-6").exists)
    }

    func testPressingAndHoldingARowOffersCompleteCopyAndDelete() {
        launch()
        openRequest("req-migration")
        openTheCard()
        reveal("todo-row-1")
        element("todo-row-1").press(forDuration: 1.2)
        let complete = app.buttons[localized("Complete", "完成")].firstMatch
        XCTAssertTrue(complete.waitForExistence(timeout: 5), "the menu")
        XCTAssertTrue(app.buttons[localized("Copy", "复制")].firstMatch.exists)
        let delete = app.buttons[localized("Delete", "删除")].firstMatch
        XCTAssertTrue(delete.exists)
        shot("todo-actions-4-menu")
        delete.tap()
        XCTAssertTrue(gone("todo-row-6"))
        XCTAssertFalse(element("todo-undo").exists, "the menu's Delete is the choice: nothing is asked again")
    }

    func testTheNoteOfACompletionGoesByItself() {
        launch(hold: 2)
        openRequest("req-migration")
        openTheCard()
        reveal("todo-row-0")
        drag("todo-row-0", from: 0.08, to: 0.97)
        requireElement("todo-undo")
        XCTAssertTrue(gone("todo-undo", timeout: 10))
        XCTAssertFalse(element("todo-row-6").exists, "and the todo stays done")
    }

    // MARK: adding in place (D6/D7)

    func testWritingATodoMakesTheBarAddItInsteadOfSendingTheAnswer() {
        let text = "Write the migration notes"
        writeTodoDraft(text)
        let add = requireElement("add-todo-button")
        XCTAssertEqual(add.label, localized("Add todo", "添加待办"))
        requireElement("discard-todo-button")
        XCTAssertFalse(element("answered-count").exists)
        XCTAssertFalse(element("send-button").exists)
        XCTAssertFalse(element("next-button").exists)
        shot("todo-draft-1-bar")

        add.tap()
        XCTAssertTrue(requireElement("todo-row-7").label.contains(text))
        XCTAssertEqual(requireElement("todo-add-field").value as? String, "")
        XCTAssertTrue(gone("add-todo-button"))
        XCTAssertTrue(gone("discard-todo-button"))
        requireElement("answered-count")
        XCTAssertTrue(element("send-button").exists || element("next-button").exists)
        XCTAssertTrue(requireElement("request-title").exists)
        shot("todo-draft-2-added")
    }

    func testDiscardingADraftRequiresConfirmationAndRestoresTheBar() {
        let text = "A todo to discard"
        writeTodoDraft(text)
        let discard = requireElement("discard-todo-button")
        let discardLabel = localized("Discard todo", "放弃待办")
        XCTAssertEqual(discard.label, discardLabel)
        XCTAssertFalse(element("todo-add-clear").exists)
        XCTAssertFalse(element("answered-count").exists)

        discard.tap()
        let dialog = app.alerts.firstMatch
        let title = dialog.staticTexts[localized("Discard this todo?", "放弃这条待办？")]
        XCTAssertTrue(title.waitForExistence(timeout: 5))
        shot("todo-draft-3-discard-dialog")
        dialog.buttons[localized("Keep editing", "继续编辑")].tap()

        XCTAssertEqual(requireElement("todo-add-field").value as? String, text)
        requireElement("add-todo-button")
        XCTAssertFalse(element("answered-count").exists)

        discard.tap()
        let confirm = dialog.buttons[discardLabel]
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.tap()

        XCTAssertEqual(requireElement("todo-add-field").value as? String, "")
        XCTAssertTrue(gone("discard-todo-button"))
        XCTAssertTrue(gone("add-todo-button"))
        requireElement("answered-count")
        XCTAssertTrue(element("send-button").exists || element("next-button").exists)
        XCTAssertFalse(element("todo-row-7").exists)
    }

    func testADraftStillHoldsTheBarAfterTheKeyboardIsGone() {
        let text = "A todo to keep"
        writeTodoDraft(text)
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 5))
        let scroll = app.scrollViews.containing(.textView, identifier: "todo-add-field").firstMatch
        let origin = scroll.coordinate(withNormalizedOffset: .zero)
        let x = scroll.frame.width * 0.4
        let top = keyboard.frame.minY - scroll.frame.minY
        let bottom = app.windows.firstMatch.frame.maxY - scroll.frame.minY - 10
        origin.withOffset(CGVector(dx: x, dy: top * 0.2))
            .press(forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: x, dy: bottom)))
        let dismissed = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: keyboard)
        XCTAssertEqual(XCTWaiter().wait(for: [dismissed], timeout: 15), .completed)

        XCTAssertTrue(reveal("todo-add-field"))
        XCTAssertEqual(requireElement("todo-add-field").value as? String, text)
        requireElement("add-todo-button")
        requireElement("discard-todo-button")
    }

    func testAddingATodoLeavesWhatIsWrittenInAnAnswerBoxAlone() {
        for buttonID in ["todo-add-send", "add-todo-button"] {
            let text = "A separate todo"
            writeTodoDraft(text)
            let answer = requireElement("answer-text-0")
            for _ in 0..<8 where !answer.isHittable { scrollAboveKeyboard(towardTop: true) }
            XCTAssertTrue(answer.isHittable)
            liftAboveTheBar(answer)
            answer.tap()
            answer.typeText("keep me")
            XCTAssertEqual(answer.value as? String, "keep me")

            if buttonID == "todo-add-send" {
                for _ in 0..<8 where !element(buttonID).isHittable { scrollAboveKeyboard(towardTop: false) }
                XCTAssertTrue(reveal(buttonID))
            }
            XCTAssertTrue(app.keyboards.firstMatch.exists, "the answer still has the keyboard")
            requireElement(buttonID).tap()
            XCTAssertTrue(requireElement("todo-row-7").label.contains(text))
            XCTAssertEqual(answer.value as? String, "keep me", "adding the todo preserves the focused answer (\(buttonID))")
        }
    }

    func testTheAddRowTakesOneTodoAfterAnotherAndNeverPicksThem() {
        launch()
        openRequest("req-migration")
        openTheCard()
        XCTAssertTrue(reveal("todo-add-row"))
        element("todo-add-row").tap()
        requireElement("todo-add-field")
        type("Write the migration notes")
        element("todo-add-send").tap()
        requireElement("todo-row-7")
        XCTAssertTrue(element("todo-row-7").label.contains("Write the migration notes"), "last in the queue")
        XCTAssertFalse(element("todo-row-7").isSelected, "adding is not answering")
        XCTAssertFalse(element("todo-pick-count").exists)
        XCTAssertEqual(element("todo-add-field").value as? String ?? "", "", "the input is empty for the next one")

        type("And the rollback plan")
        element("todo-add-send").tap()
        requireElement("todo-row-8")
        XCTAssertTrue(element("todo-row-8").label.contains("And the rollback plan"))
        shot("todo-actions-5-added")
    }

    func testAProjectWithoutTodosHasOneLineThatBecomesTheCard() {
        launch()
        openRequest("req-fresh")
        XCTAssertTrue(reveal("todo-empty-entry"))
        XCTAssertFalse(element("todo-pick-header").exists, "no card for nothing")
        shot("todo-actions-6-empty")
        element("todo-empty-entry").tap()
        requireElement("todo-add-field")
        type("Scaffold the project")
        element("todo-add-send").tap()
        requireElement("todo-row-0")
        XCTAssertTrue(element("todo-row-0").label.contains("Scaffold the project"))
        XCTAssertTrue(element("todo-pick-header").exists, "the line has become the card")
    }

    func testWhatsNextHasTheAddRowAfterShowAllAndAddingOpensTheList() {
        launch()
        openRequest("req-next")
        requireElement("todo-show-all")
        XCTAssertTrue(reveal("todo-add-row"))
        XCTAssertGreaterThan(element("todo-add-row").frame.minY, element("todo-show-all").frame.minY, "after \"Show all\"")
        element("todo-add-row").tap()
        type("A task for later")
        element("todo-add-send").tap()
        requireElement("todo-row-7")
        XCTAssertEqual(requireElement("todo-show-all").label, localized("Show less", "收起"), "the folded list was opened to show it")
        XCTAssertFalse(element("todo-row-7").isSelected)
    }

    // MARK: the Stop confirmation (D10)

    func testTheStopConfirmationListsTheQueueWithTheAddRowBeforeTheFixedChoices() {
        launch()
        openRequest("req-stop-ask")
        requireElement("todo-row-0")
        XCTAssertFalse(element("option-0-0").exists, "the queue stands where the todo the question carried was")
        XCTAssertTrue(reveal("option-0-1"), "\"continue\" follows the queue")
        XCTAssertTrue(element("todo-add-row").exists)
        XCTAssertLessThan(element("todo-add-row").frame.minY, element("option-0-1").frame.minY, "the add row is before the fixed choices")
        XCTAssertLessThan(element("option-0-1").frame.minY, element("option-0-2").frame.minY)
        shot("todo-stop-1")

        element("todo-row-1").tap()
        reveal("todo-row-3")
        element("todo-row-3").tap()
        XCTAssertTrue(element("todo-row-3").isSelected)
        XCTAssertFalse(element("todo-row-1").isSelected, "what comes next is one thing")
        element("option-0-2").tap()
        XCTAssertFalse(element("todo-row-3").isSelected, "ending the conversation takes the todo's place")
        XCTAssertTrue(element("option-0-2").isSelected)
    }

    func testTheStopConfirmationCompletesAndAddsToo() {
        launch()
        openRequest("req-stop-ask")
        requireElement("todo-row-0")
        drag("todo-row-0", from: 0.08, to: 0.97)
        requireElement("todo-undo")
        XCTAssertEqual(requireElement("todo-show-all").label, localized("Show all 6 todos", "显示全部 6 条待办"), "seven less the one that was done")
        XCTAssertTrue(element("todo-row-0").label.contains(texts[1]))
        XCTAssertTrue(reveal("todo-add-row"))
        element("todo-add-row").tap()
        type("Check the Stop card")
        element("todo-add-send").tap()
        XCTAssertEqual(requireElement("todo-show-all").label, localized("Show less", "收起"), "adding opened the list")
        XCTAssertTrue(reveal("todo-row-6"))
        XCTAssertTrue(element("todo-row-6").label.contains("Check the Stop card"))
    }
}

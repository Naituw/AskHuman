import XCTest

extension XCUIApplication {
    // The vertical rail on Duo exposes its named buttons without a TabBar ancestor.
    var namedTabButtons: XCUIElementQuery {
        tabBars.firstMatch.exists ? tabBars.buttons : buttons
    }
}

/// End-to-end flows through the real UI over the mock backend (`-AHMock YES`), in English or Chinese
/// (`TEST_RUNNER_AH_UI_LANG=zh-Hans`). The screenshots taken on the way are attached to the result.
@MainActor
final class AskHumanUITests: XCTestCase {
    private var app: XCUIApplication!
    private var language: String { ProcessInfo.processInfo.environment["AH_UI_LANG"] ?? "en" }

    private let homeMac = "mockhomemacmacmacmacmacmac"
    private let officeMac = "mockofficemacmacmacmacmac"

    private let workingAgent = "claude:cc-flaky"
    private let waitingAgent = "cursor:cur-migrate"
    private let idleAgent = "codex:cdx-notes"
    private let endedAgent = "cursor:cur-readme"
    private let officeAgent = "claude:cc-users"
    private let unsupportedAgent = "codex:cdx-leak"

    override func setUp() async throws {
        continueAfterFailure = false
    }

    // MARK: helpers

    @discardableResult
    private func launch(
        _ scenario: String = "demo", latency: Double = 0.05, autoAdvance: Bool = false, extra: [String] = []
    ) -> XCUIApplication {
        let app = XCUIApplication()
        let locale = language == "en" ? "en_US" : "zh_CN"
        app.launchArguments = [
            "-AHMock", "YES", "-AHScenario", scenario, "-AHLatency", "\(latency)", "-AHAutoAdvance", autoAdvance ? "YES" : "NO",
            // These tests are about the flows, which need a layout that stays put: the native renderer draws
            // Markdown at once, while a web page takes its time (seconds on a cold simulator) and then moves
            // everything below it. The page has its own tests (`AskHumanWebUITests`).
            "-AHWebMarkdown", "NO",
            "-AppleLanguages", "(\(language))", "-AppleLocale", locale,
        ] + extra
        app.launch()
        self.app = app
        return app
    }

    private func element(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    private func requireElement(_ id: String, timeout: TimeInterval = 20, file: StaticString = #filePath, line: UInt = #line) -> XCUIElement {
        let found = element(id)
        XCTAssertTrue(found.waitForExistence(timeout: timeout), "\(id) did not appear", file: file, line: line)
        return found
    }

    /// Saves a screenshot: into the folder named by `AH_UI_SHOTS` when set (cheap, easy to browse),
    /// else as an attachment of the test result.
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

    private func openRequest(_ id: String) {
        requireElement("inbox-row-\(id)").tap()
    }

    private func gone(_ id: String, timeout: TimeInterval = 10) -> Bool {
        let predicate = NSPredicate(format: "exists == false")
        let expectation = XCTNSPredicateExpectation(predicate: predicate, object: element(id))
        return XCTWaiter().wait(for: [expectation], timeout: timeout) == .completed
    }

    /// Scrolls the form until the element sits in the visible area, clear of the bars at either end.
    private func reveal(_ id: String) {
        // A lazy form only creates the rows near the visible area: scroll until the element exists.
        var tries = 0
        while !element(id).exists, tries < 8 {
            app.swipeUp(velocity: .slow)
            tries += 1
        }
        let target = requireElement(id)
        let screen = app.windows.firstMatch.frame
        for _ in 0..<10 {
            let frame = target.frame
            if frame.minY > 120, frame.maxY < screen.height - 220 { return }
            if frame.minY <= 120 {
                app.swipeDown(velocity: .slow)
            } else {
                app.swipeUp(velocity: .slow)
            }
        }
    }

    /// Opens the filter menu of the tab and picks the entry with this title. Menu entries are found by
    /// their title, as the system gives them no identifiers.
    private func chooseFilter(_ title: String) {
        requireElement("filter-menu").tap()
        let entry = app.buttons.matching(NSPredicate(format: "label == %@", title)).firstMatch
        XCTAssertTrue(entry.waitForExistence(timeout: 5), "the filter menu has no entry \(title)")
        entry.tap()
    }

    private func tapOption(_ id: String) {
        reveal(id)
        requireElement(id).tap()
    }

    private func type(_ text: String, into id: String) {
        reveal(id)
        let field = requireElement(id)
        field.tap()
        field.typeText(text)
    }

    /// Waits until the element's accessibility label equals `label`.
    private func waitForLabel(_ id: String, _ label: String, timeout: TimeInterval = 10) -> Bool {
        let predicate = NSPredicate(format: "label == %@", label)
        let expectation = XCTNSPredicateExpectation(predicate: predicate, object: element(id))
        return XCTWaiter().wait(for: [expectation], timeout: timeout) == .completed
    }

    private func localized(_ en: String, _ zh: String) -> String { language == "en" ? en : zh }

    private func answeredCount() -> String {
        requireElement("answered-count").label
    }

    private func tab(_ label: String) {
        let button = app.namedTabButtons[label]
        XCTAssertTrue(button.waitForExistence(timeout: 10))
        button.tap()
    }

    // MARK: inbox

    func testInboxListsEveryPendingRequestAndFilters() {
        launch()
        for id in ["req-permission", "req-migration", "req-select", "req-next", "req-stop"] {
            _ = requireElement("inbox-row-\(id)")
        }
        XCTAssertFalse(element("filter-note").exists, "an unfiltered list gives the filter no room")
        shot("01-inbox")

        chooseFilter(localized("Confirmations", "确认"))
        XCTAssertTrue(gone("inbox-row-req-migration"))
        XCTAssertTrue(element("inbox-row-req-permission").exists)
        XCTAssertTrue(element("inbox-row-req-stop").exists)
        _ = requireElement("filter-note")
        shot("02-inbox-filtered")

        chooseFilter("Office iMac")
        XCTAssertTrue(gone("inbox-row-req-permission"))
        XCTAssertTrue(element("inbox-row-req-stop").exists)
        XCTAssertTrue(element("inbox-row-req-select").exists)

        requireElement("filter-clear").tap()
        _ = requireElement("inbox-row-req-migration")
        XCTAssertTrue(gone("filter-note"), "clearing the filter gives its room back")
    }

    /// A row says what the request is: a confirmation, how many questions, a choice only, how many files.
    /// That an Agent recommended an option belongs to that option, which the page of the request marks beside
    /// it. Agents mark one in nearly every question they ask, so on the row it told nothing about the request.
    func testTheInboxRowSaysWhatTheRequestIsAndNotThatAnOptionIsRecommended() {
        launch()
        let row = requireElement("inbox-row-req-migration")
        XCTAssertTrue(row.label.contains(localized("3 questions", "3 个问题")), "the row says how many questions: \(row.label)")
        XCTAssertTrue(row.label.contains(localized("3 files", "3 个文件")), "and how many files: \(row.label)")
        XCTAssertFalse(row.label.contains(localized("Recommended", "推荐")), "but not that an option is recommended: \(row.label)")
    }

    func testTheHeaderOfTheListsIsAnOrdinaryNavigationBar() {
        launch()
        _ = requireElement("inbox-row-req-migration")
        // The title bar of iOS 26 is 54 pt high; the old pinned filter strip made it three times that.
        let bar = app.navigationBars.firstMatch
        XCTAssertLessThan(bar.frame.height, 70, "bar is \(bar.frame)")
        let first = requireElement("inbox-row-req-permission")
        XCTAssertLessThan(first.frame.minY, bar.frame.maxY + 60, "the list starts right under the bar")
        tab("Agents")
        _ = requireElement("agent-row-\(workingAgent)")
        XCTAssertLessThan(app.navigationBars.firstMatch.frame.height, 70)
    }

    // MARK: questions

    func testAnsweringAMultiQuestionRequestSendsItAndLeavesTheInbox() {
        launch()
        openRequest("req-migration")
        // Several questions: the bar leads through them first; Send comes with the last one.
        _ = requireElement("next-button")
        XCTAssertFalse(element("send-button").exists, "nothing was read, nothing can be sent")
        XCTAssertTrue(answeredCount().contains("0/3"))
        shot("10-answer-top")

        tapOption("option-0-0")
        XCTAssertTrue(answeredCount().contains("1/3"))
        tapOption("option-1-0")
        tapOption("option-1-2")
        XCTAssertTrue(answeredCount().contains("2/3"))
        type("Keep the rollout behind a flag.", into: "answer-text-2")
        XCTAssertTrue(answeredCount().contains("3/3"))
        shot("11-answer-filled")

        let send = requireElement("send-button")
        XCTAssertTrue(send.isEnabled, "a request that is not select-only may be sent as it is")
        send.tap()
        XCTAssertTrue(gone("inbox-row-req-migration", timeout: 15), "the answered request should leave the inbox")
        _ = requireElement("inbox-row-req-select")
        shot("12-after-send")
    }

    func testSendingWaitsUntilTheLastQuestionWasSeen() {
        launch()
        openRequest("req-migration")
        var taps = 0
        // Nothing is answered: only looking at the questions brings Send up.
        while !element("send-button").exists, taps < 5 {
            let next = requireElement("next-button")
            XCTAssertTrue(next.isHittable)
            if taps == 0 { shot("16-next") }
            next.tap()
            taps += 1
            Thread.sleep(forTimeInterval: 0.7)
        }
        XCTAssertTrue(element("send-button").waitForExistence(timeout: 5), "Send should show once the last question was seen")
        XCTAssertTrue((2...3).contains(taps), "three questions need two or three taps, took \(taps)")
        XCTAssertFalse(element("next-button").exists)
        shot("17-send-after-next")
        XCTAssertTrue(requireElement("send-button").isEnabled)
        XCTAssertTrue(answeredCount().contains("0/3"), "looking is not answering")
    }

    func testScrollingToTheLastQuestionBringsSendUp() {
        launch()
        openRequest("req-migration")
        _ = requireElement("next-button")
        reveal("answer-text-2")
        XCTAssertTrue(element("send-button").waitForExistence(timeout: 5), "Send should show once the last question is on screen")
        XCTAssertFalse(element("next-button").exists)
    }

    func testAnAnsweredLastQuestionBringsSendUpAtOnce() {
        launch()
        openRequest("req-migration")
        _ = requireElement("next-button")
        type("Straight to the last one.", into: "answer-text-2")
        XCTAssertTrue(element("send-button").waitForExistence(timeout: 5))
    }

    // MARK: "Next" follows the position, "Send" waits for the end

    /// Whether the element lies between the navigation bar and the bottom bar, all of it.
    private func isBetweenTheBars(_ id: String) -> Bool {
        let target = element(id)
        guard target.exists else { return false }
        let barTop = requireElement("answered-count").frame.minY - 10
        let navigationBottom = app.navigationBars.firstMatch.frame.maxY
        let frame = target.frame
        return frame.minY >= navigationBottom - 1 && frame.maxY <= barTop + 1
    }

    private func scrollToTop() {
        for _ in 0..<10 { app.swipeDown(velocity: .fast) }
        Thread.sleep(forTimeInterval: 0.5)
    }

    /// Taps "Next" and waits for the scroll and the flash to be over.
    private func tapNext() {
        let next = requireElement("next-button")
        XCTAssertTrue(next.isHittable)
        next.tap()
        Thread.sleep(forTimeInterval: 1.0)
    }

    /// Taps "Next" until the last question is on screen and no "Next" button remains, returning the
    /// order in which the questions appeared between the bars.
    private func questionsReachedByNext(limit: Int = 4, shotPrefix: String? = nil) -> [Int] {
        var order: [Int] = []
        for tap in 1...limit {
            guard element("next-button").exists else { break }
            tapNext()
            if let shotPrefix { shot("\(shotPrefix)-\(tap)") }
            for index in 0..<3 where isBetweenTheBars("answer-text-\(index)") && !order.contains(index) {
                order.append(index)
            }
            if order.contains(2), !element("next-button").exists { break }
        }
        return order
    }

    /// The form the person scrolled back over: the first two questions were on screen but not answered, and
    /// "Next" used to jump to the first one not seen yet (the third), skipping them.
    func testNextDoesNotSkipQuestionsThatWereOnlySeenAfterScrollingBack() {
        launch()
        openRequest("req-migration")
        _ = requireElement("next-button")
        // Walk to the second question with "Next": the first two were on screen, nothing was answered.
        var taps = 0
        while !isBetweenTheBars("answer-text-1"), taps < 3 {
            tapNext()
            taps += 1
        }
        XCTAssertTrue(isBetweenTheBars("answer-text-1"), "the second question is on screen")
        XCTAssertFalse(element("send-button").exists, "the last question was not reached")
        XCTAssertTrue(answeredCount().contains("0/3"))

        scrollToTop()
        shot("26-scrolled-back")
        let order = questionsReachedByNext(shotPrefix: "27-next-after-scrolling-back")
        XCTAssertEqual(order, [0, 1, 2], "from the top, Next leads on one question at a time, none is jumped over")
    }

    func testNextStaysBesideSendWhileQuestionsAreLeftBelow() {
        launch()
        openRequest("req-migration")
        _ = requireElement("next-button")
        reveal("answer-text-2")
        XCTAssertTrue(element("send-button").waitForExistence(timeout: 5))
        XCTAssertFalse(element("next-button").exists, "at the end, only Send is shown")

        // Option 2 (spec ios-answer-flow.md F5/F6): scrolling back up reverts the single primary
        // button from Send back to Next so tapping it can never accidentally submit.
        scrollToTop()
        _ = requireElement("next-button")
        XCTAssertFalse(element("send-button").exists, "scrolling back up reverts Send back to Next")
        shot("24-send-reverted-to-next")
        XCTAssertEqual(questionsReachedByNext(), [0, 1, 2])
        XCTAssertTrue(gone("next-button"), "the last question is reached: primary button is Send again")
        XCTAssertTrue(element("send-button").exists)
    }

    /// Regression: after walking all the way to the last question by tapping "Next" (which switches
    /// the primary button to Send), scrolling back up must clear the anchor so the primary button
    /// reverts to Next and walks through the earlier questions again without accidentally sending.
    func testScrollingBackAfterWalkingWithNextRestoresNextAndRevisitsQuestions() {
        launch()
        openRequest("req-migration")
        _ = requireElement("next-button")
        // Walk all the way to the end using "Next" itself (setting the navigation anchor on each step).
        XCTAssertEqual(questionsReachedByNext(), [0, 1, 2])
        XCTAssertTrue(gone("next-button"), "reached the end via Next")
        XCTAssertTrue(element("send-button").exists)

        // Scroll back to the top: the drag must reset the anchor so the primary button reverts to Next.
        scrollToTop()
        _ = requireElement("next-button")
        XCTAssertFalse(element("send-button").exists, "primary button reverted to Next after scrolling up")
        XCTAssertEqual(questionsReachedByNext(), [0, 1, 2], "Next walks back through every question again")
        XCTAssertTrue(gone("next-button"))
        XCTAssertTrue(element("send-button").exists)
    }

    // MARK: "Next" while typing (spec ios-answer-flow.md F12–F14)

    /// Polls until the condition holds, for up to `timeout` seconds.
    private func waitUntil(timeout: TimeInterval = 4, _ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.1)
        }
        return condition()
    }

    /// Whether the bottom bar is back at the foot of the screen, so that no band of empty screen is left
    /// under it: what a keyboard that went in the middle of a layout pass used to leave behind.
    private func barIsAtTheFootOfTheScreen() -> Bool {
        let screen = app.windows.firstMatch.frame
        return requireElement("answered-count").frame.maxY > screen.height - 120
    }

    private func keyboardIsUp() -> Bool { app.keyboards.firstMatch.exists }

    /// The text typed in a question's field (an empty field answers with its placeholder, which has no
    /// text of its own in it).
    private func typedText(_ id: String) -> String { (requireElement(id).value as? String) ?? "" }

    /// Typing in a question that has options and tapping "Next" used to lead back to the same question:
    /// the keyboard was still on its way down, and the screen not yet laid out again, when the next
    /// question was worked out. Answers short and long (a long one grows the card), several times in one run.
    func testNextAfterTypingLeadsOnToTheNextQuestion() {
        launch()
        openRequest("req-migration")
        _ = requireElement("next-button")
        let answers = [
            "Yes, go online.",
            "First line.\nSecond line.\nThird line.\nFourth line.\nFifth line.\nSixth line.\nSeventh line.",
            "Once more.",
        ]
        for (round, answer) in answers.enumerated() {
            type(answer, into: "answer-text-0")
            XCTAssertTrue(keyboardIsUp(), "round \(round): the person is typing")
            if round == 0 { shot("40-typing-in-the-first") }
            requireElement("next-button").tap()
            XCTAssertTrue(
                waitUntil { isBetweenTheBars("answer-text-1") && barIsAtTheFootOfTheScreen() },
                "round \(round): Next after typing in the first question leads to the second, with the screen laid out again"
            )
            if round == 0 { shot("41-led-to-the-second") }
            XCTAssertTrue(waitUntil { !keyboardIsUp() }, "round \(round): a question with options has no use for the keyboard")
        }
        XCTAssertTrue(answeredCount().contains("1/3"), "the typed text is an answer of its own")
    }

    /// The question after the one typed in takes the keyboard along when it is a plain input: the caret goes
    /// there and the keyboard neither leaves nor comes again.
    func testNextCarriesTheKeyboardToAPlainTextQuestion() {
        launch()
        openRequest("req-migration")
        _ = requireElement("next-button")
        type("Keep it behind a flag.", into: "answer-text-1")
        XCTAssertTrue(keyboardIsUp())
        shot("42-typing-in-the-second")
        requireElement("next-button").tap()
        // The keyboard is on screen the whole time: a hide and a show in a row would be seen as a flicker.
        for _ in 0..<8 {
            XCTAssertTrue(keyboardIsUp(), "the keyboard stays up while the caret moves on")
            Thread.sleep(forTimeInterval: 0.1)
        }
        // Whatever is typed now lands in the third question: nothing has keyboard focus otherwise.
        app.typeText("Then a rollback plan.")
        XCTAssertTrue(typedText("answer-text-2").contains("rollback"), "the third question took the typing")
        XCTAssertFalse(typedText("answer-text-1").contains("rollback"), "and the second did not")
        XCTAssertTrue(isBetweenTheBars("answer-text-2"), "the question the caret is in shows above the keyboard")
        XCTAssertTrue(element("send-button").waitForExistence(timeout: 5), "the last question is on screen: Send is next")
        shot("43-carried-to-the-third")
    }

    /// The same, one step further: from the first question the way leads over a question with options (the
    /// keyboard goes), and from there to the plain one, where typing is carried on without it.
    func testNextAfterTypingCanWalkThroughAllThreeQuestions() {
        launch()
        openRequest("req-migration")
        _ = requireElement("next-button")
        type("Question one.", into: "answer-text-0")
        requireElement("next-button").tap()
        XCTAssertTrue(waitUntil { isBetweenTheBars("answer-text-1") && barIsAtTheFootOfTheScreen() })
        type("Question two.", into: "answer-text-1")
        requireElement("next-button").tap()
        XCTAssertTrue(waitUntil { isBetweenTheBars("answer-text-2") })
        XCTAssertTrue(keyboardIsUp())
        app.typeText("Question three.")
        XCTAssertTrue(typedText("answer-text-2").contains("three"))
        XCTAssertTrue(answeredCount().contains("3/3"))
    }

    /// Tapping an option on a question whose bottom (e.g. optional note field) is slightly below the
    /// bottom bar used to make "Next" re-highlight that same question instead of advancing.
    func testNextAfterTappingOptionAdvancesDirectlyToNextQuestion() {
        launch()
        openRequest("req-migration")
        _ = requireElement("next-button")
        // Bring Q0's first option into view without opening the keyboard, then tap it and press Next.
        tapOption("option-0-0")
        XCTAssertFalse(keyboardIsUp())
        requireElement("next-button").tap()
        XCTAssertTrue(
            waitUntil { self.isBetweenTheBars("option-1-0") && self.isBetweenTheBars("answer-text-1") },
            "tapping Next after choosing an option on Q0 advances cleanly to Q1"
        )
        tapOption("option-1-0")
        if element("next-button").exists {
            requireElement("next-button").tap()
        }
        XCTAssertTrue(
            waitUntil { self.isBetweenTheBars("answer-text-2") && self.element("send-button").exists },
            "continuing after choosing on Q1 reaches Q2 and unlocks Send"
        )
    }

    /// Answering out of order: "Next" skips already-answered questions and switches straight to
    /// "Send" once no unanswered question remains ahead (including when scrolled back up).
    func testNextSkipsAlreadyAnsweredQuestionsAndShowsSendWhenDone() {
        launch()
        openRequest("req-migration")
        _ = requireElement("next-button")
        // Answer Q1 first, then scroll back to Q0 and answer Q0.
        tapOption("option-1-0")
        scrollToTop()
        tapOption("option-0-0")
        // Q1 is already answered: tapping Next from Q0 must skip Q1 and land directly on Q2.
        requireElement("next-button").tap()
        XCTAssertTrue(
            waitUntil { self.isBetweenTheBars("answer-text-2") && self.element("send-button").exists },
            "tapping Next from Q0 skips already-answered Q1 and lands on Q2 with Send"
        )
        // Answer Q2 so all three questions are answered, then scroll back to the top.
        type("Final answer.", into: "answer-text-2")
        XCTAssertTrue(answeredCount().contains("3/3"))
        scrollToTop()
        XCTAssertTrue(
            element("send-button").waitForExistence(timeout: 3),
            "scrolling back up when all questions are answered keeps Send instead of reverting to Next"
        )
        XCTAssertFalse(element("next-button").exists)
    }

    /// Typing in Q0 when Q1 is already answered and Q2 is plain text hands the keyboard straight to Q2.
    func testNextCarriesKeyboardAcrossAnsweredMiddleQuestion() {
        launch()
        openRequest("req-migration")
        _ = requireElement("next-button")
        tapOption("option-1-0")
        scrollToTop()
        type("Question one.", into: "answer-text-0")
        XCTAssertTrue(keyboardIsUp())
        requireElement("next-button").tap()
        XCTAssertTrue(
            waitUntil { self.isBetweenTheBars("answer-text-2") && self.element("send-button").exists },
            "Next carries focus from Q0 past answered Q1 straight to plain-text Q2"
        )
        XCTAssertTrue(keyboardIsUp(), "keyboard stays up for plain-text Q2")
        app.typeText("Skipped middle.")
        XCTAssertTrue(typedText("answer-text-2").contains("Skipped middle"))
        XCTAssertTrue(answeredCount().contains("3/3"))
    }

    func testTheHintOfAnIncompleteSelectOnlyFormLeadsToTheFirstOpenQuestion() {
        launch("strict")
        openRequest("req-strict")
        _ = requireElement("next-button")
        // Answering the last question counts as having read it: Send is there, held back by the other two.
        tapOption("option-2-0")
        let send = requireElement("send-button")
        XCTAssertFalse(send.isEnabled)
        let hint = requireElement("hint-jump")
        shot("25-select-only-hint")
        hint.tap()
        Thread.sleep(forTimeInterval: 1.0)
        XCTAssertTrue(isBetweenTheBars("option-0-0"), "the hint leads to the first question without a choice")
        requireElement("option-0-0").tap()
        requireElement("hint-jump").tap()
        Thread.sleep(forTimeInterval: 1.0)
        XCTAssertTrue(isBetweenTheBars("option-1-0"), "then to the next one that is open")
        requireElement("option-1-0").tap()
        XCTAssertTrue(gone("hint-jump"), "nothing is open any more")
        if element("next-button").exists {
            tapNext()
        }
        XCTAssertTrue(requireElement("send-button").isEnabled)
    }

    func testAnOptionTurnsOnAtOnceAndAChoiceOfOneMovesWithTheTap() {
        launch()
        openRequest("req-select")
        let first = requireElement("option-0-0")
        let second = requireElement("option-0-1")
        XCTAssertFalse(first.isSelected)
        shot("26-options-before")
        first.tap()
        XCTAssertTrue(first.isSelected, "the tap chose it")
        XCTAssertFalse(second.isSelected)
        shot("27-option-chosen")
        second.tap()
        XCTAssertTrue(second.isSelected)
        XCTAssertFalse(first.isSelected, "a single choice moves")
        second.tap()
        XCTAssertFalse(second.isSelected, "tapping the chosen one clears it")
        XCTAssertFalse(first.isSelected)
    }

    func testSeveralChoicesCanBeOnTogether() {
        launch()
        openRequest("req-migration")
        tapOption("option-1-0")
        tapOption("option-1-2")
        XCTAssertTrue(element("option-1-0").isSelected)
        XCTAssertFalse(element("option-1-1").isSelected)
        XCTAssertTrue(element("option-1-2").isSelected)
        shot("28-multiple-chosen")
    }

    func testChoosingNothingElseIsEnoughForASelectOnlyQuestion() {
        launch()
        openRequest("req-select")
        let send = requireElement("send-button")
        XCTAssertFalse(send.isEnabled)
        XCTAssertFalse(element("answer-text-0").exists, "a select-only question has no free text")
        requireElement("option-0-0").tap()
        XCTAssertTrue(send.isEnabled)
        shot("13-select-only")
        send.tap()
        XCTAssertTrue(gone("inbox-row-req-select", timeout: 15))
    }

    func testWhatsNextQuestionOffersTodoOptions() {
        launch()
        openRequest("req-next")
        let send = requireElement("send-button")
        requireElement("option-0-1").tap()
        XCTAssertTrue(send.isEnabled)
        shot("14-whats-next")
        send.tap()
        XCTAssertTrue(gone("inbox-row-req-next", timeout: 15))
    }

    func testRequestCanBeCancelledFromTheMenu() {
        launch()
        openRequest("req-select")
        requireElement("request-menu").tap()
        let cancel = app.buttons.matching(NSPredicate(format: "label == %@", language == "en" ? "Cancel request" : "取消请求")).firstMatch
        XCTAssertTrue(cancel.waitForExistence(timeout: 5))
        cancel.tap()
        shot("15-cancel-dialog")
        let confirm = app.buttons.matching(NSPredicate(format: "label == %@", language == "en" ? "Cancel request" : "取消请求")).element(boundBy: 0)
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.tap()
        XCTAssertTrue(gone("inbox-row-req-select", timeout: 15))
    }

    // MARK: pictures that came with a request

    /// The pictures of the mock's `gallery` request, in order: wide, tall, square and panoramic.
    private let pictures = ["wide-1.png", "tall-2.png", "square-3.png", "panorama-4.png"]

    private func thumbnail(_ name: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label == %@", name)).firstMatch
    }

    private func assertSquare(_ name: String, file: StaticString = #filePath, line: UInt = #line) {
        let button = thumbnail(name)
        XCTAssertTrue(button.waitForExistence(timeout: 10), "\(name) has a thumbnail", file: file, line: line)
        let frame = button.frame
        XCTAssertEqual(frame.width, frame.height, accuracy: 1, "the thumbnail of \(name) is a square", file: file, line: line)
        XCTAssertTrue((90...145).contains(frame.width), "\(name) has a thumbnail of the size of a grid cell, not \(frame.width)", file: file, line: line)
    }

    /// Wide, tall, square and panoramic pictures all come as squares that stay in their own cell.
    func testPictureThumbnailsAreSquaresThatStayInTheirCells() {
        launch("gallery")
        openRequest("req-gallery")
        _ = requireElement("request-title")
        for name in pictures { assertSquare(name) }
        shot("40-thumbnails")
        let frames = pictures.map { thumbnail($0).frame }
        for first in frames.indices {
            for second in frames.indices where second > first {
                XCTAssertFalse(frames[first].intersects(frames[second]), "\(pictures[first]) and \(pictures[second]) overlap")
            }
        }
        let screenWidth = app.windows.firstMatch.frame.width
        for (name, frame) in zip(pictures, frames) {
            XCTAssertGreaterThanOrEqual(frame.minX, 16, "\(name) stays inside the padding of the screen")
            XCTAssertLessThanOrEqual(frame.maxX, screenWidth - 16, "\(name) stays inside the padding of the screen")
        }
    }

    /// The one wide picture of the demo, as it came with the first reports of the overflow.
    func testASingleWidePictureIsASquareToo() {
        launch()
        openRequest("req-migration")
        assertSquare("latency.png")
        thumbnail("latency.png").tap()
        XCTAssertTrue(requireElement("gallery-name").exists)
        XCTAssertEqual(requireElement("gallery-name").label, "latency.png")
        XCTAssertFalse(element("gallery-position").exists, "there is no other picture to count")
    }

    /// The viewer holds all the pictures of the message: a swipe leads to the next one, and the heading
    /// says which one is on show. It does not wrap around at either end.
    func testThePictureViewerPagesFromOnePictureToTheNext() {
        launch("gallery")
        openRequest("req-gallery")
        let tall = thumbnail("tall-2.png")
        XCTAssertTrue(tall.waitForExistence(timeout: 10))
        tall.tap()
        _ = requireElement("image-gallery")
        XCTAssertTrue(waitForLabel("gallery-position", "Image 2 of 4"), "it opens on the picture that was tapped")
        XCTAssertEqual(requireElement("gallery-name").label, "tall-2.png")
        shot("41-viewer-tall")

        let page = app.windows.firstMatch
        page.swipeLeft()
        XCTAssertTrue(waitForLabel("gallery-position", "Image 3 of 4"), "a swipe to the left leads on")
        XCTAssertEqual(requireElement("gallery-name").label, "square-3.png")
        page.swipeLeft()
        XCTAssertTrue(waitForLabel("gallery-position", "Image 4 of 4"))
        XCTAssertEqual(requireElement("gallery-name").label, "panorama-4.png")
        shot("42-viewer-panorama")
        page.swipeLeft()
        XCTAssertTrue(waitForLabel("gallery-position", "Image 4 of 4"), "the last picture has none after it")

        for expected in stride(from: 3, through: 1, by: -1) {
            page.swipeRight()
            XCTAssertTrue(waitForLabel("gallery-position", "Image \(expected) of 4"), "a swipe to the right leads back")
        }
        XCTAssertEqual(requireElement("gallery-name").label, "wide-1.png")
        page.swipeRight()
        XCTAssertTrue(waitForLabel("gallery-position", "Image 1 of 4"), "the first picture has none before it")

        requireElement("gallery-close").tap()
        XCTAssertTrue(gone("image-gallery"), "the viewer closes")
        thumbnail("square-3.png").tap()
        XCTAssertTrue(waitForLabel("gallery-position", "Image 3 of 4"), "and opens on whichever picture is tapped next")
    }

    /// A file that is not a picture opens on its own, as before: no counter, no paging.
    func testAFileOpensOnItsOwnNextToThePictures() {
        launch("gallery")
        openRequest("req-gallery")
        let note = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "migration-plan.md")).firstMatch
        XCTAssertTrue(note.waitForExistence(timeout: 10))
        note.tap()
        XCTAssertTrue(app.navigationBars["migration-plan.md"].waitForExistence(timeout: 10), "the file is named in the title")
        XCTAssertFalse(element("gallery-position").exists)
        XCTAssertFalse(element("image-gallery").exists)
    }

    // MARK: confirmations

    func testAllowingAConfirmationNeedsAChoiceFirst() {
        launch()
        openRequest("req-permission")
        let submit = requireElement("submit-button")
        XCTAssertFalse(submit.isEnabled)
        shot("20-confirm")
        requireElement("choice-0").tap()
        XCTAssertTrue(submit.isEnabled)
        XCTAssertFalse(element("confirm-input").exists, "the reason only applies to a refusal")
        submit.tap()
        XCTAssertTrue(gone("inbox-row-req-permission", timeout: 15))
    }

    func testRefusingAConfirmationShowsTheOptionalReason() {
        launch()
        openRequest("req-permission")
        requireElement("choice-2").tap()
        _ = requireElement("confirm-input")
        shot("21-confirm-deny")
        type("Run the tests first.", into: "confirm-input")
        requireElement("submit-button").tap()
        XCTAssertTrue(gone("inbox-row-req-permission", timeout: 15))
    }

    func testContinuingWorkRequiresAnExplanation() {
        launch()
        openRequest("req-stop")
        let submit = requireElement("submit-button")
        requireElement("choice-1").tap()
        XCTAssertFalse(submit.isEnabled, "the explanation is required for this choice")
        type("Also run the Windows build.", into: "confirm-input")
        XCTAssertTrue(submit.isEnabled)
        shot("22-confirm-required-input")
        submit.tap()
        XCTAssertTrue(gone("inbox-row-req-stop", timeout: 15))
    }

    // MARK: history

    func testHistoryListsFinishedRequestsAndOpensThem() {
        launch(extra: ["-AHTab", "history"])
        let row = requireElement("history-row-req-old-1")
        _ = requireElement("history-row-req-old-2")
        shot("30-history")
        row.tap()
        XCTAssertTrue(app.navigationBars.firstMatch.waitForExistence(timeout: 5))
        shot("31-history-detail")
    }

    func testAnsweredRequestsAppearInTheHistory() {
        launch()
        openRequest("req-select")
        requireElement("option-0-0").tap()
        requireElement("send-button").tap()
        XCTAssertTrue(gone("inbox-row-req-select", timeout: 15))
        tab(localized("History", "历史"))
        _ = requireElement("history-row-req-select")
    }

    // MARK: Macs and pairing

    func testMacsTabListsTheMacsAndOpensOne() {
        launch()
        tab(localized("Connect", "互联"))
        let home = requireElement("mac-row-\(homeMac)")
        _ = requireElement("mac-row-\(officeMac)")
        shot("40-macs")
        home.tap()
        XCTAssertTrue(app.navigationBars.firstMatch.waitForExistence(timeout: 5))
        shot("41-mac-detail")
    }

    func testFirstLaunchOffersPairingAndWalksThroughIt() {
        launch("empty", latency: 2)
        let start = requireElement("pair-a-mac")
        shot("50-onboarding")
        start.tap()
        let code = requireElement("pairing-code")
        code.tap()
        code.typeText("ahpair1.example")
        shot("51-pairing-code")
        requireElement("pair-button").tap()
        _ = requireElement("pairing-sas", timeout: 15)
        shot("52-pairing-sas")

        // The mock Mac confirms by itself; the sheet's one button then turns from Cancel into Done, and closes it.
        XCTAssertTrue(waitForLabel("pairing-close", localized("Done", "完成"), timeout: 40), "the pairing finishes")
        shot("54-pairing-done")
        requireElement("pairing-close").tap()
        XCTAssertTrue(gone("pairing-close"), "Done closes the sheet")
    }

    func testAMalformedPairingCodeIsRefused() {
        launch("empty")
        requireElement("pair-a-mac").tap()
        let code = requireElement("pairing-code")
        code.tap()
        code.typeText("not-a-code")
        requireElement("pair-button").tap()
        _ = requireElement("pairing-retry", timeout: 15)
        shot("53-pairing-invalid")
    }

    // MARK: connection states

    func testAnEmptyInboxSaysSo() {
        launch()
        // Answer everything, one after the other, until nothing is left.
        for id in ["req-permission", "req-stop"] {
            openRequest(id)
            requireElement("choice-0").tap()
            requireElement("submit-button").tap()
            XCTAssertTrue(gone("inbox-row-\(id)", timeout: 15))
        }
        for id in ["req-select", "req-next"] {
            openRequest(id)
            tapOption("option-0-0")
            requireElement("send-button").tap()
            XCTAssertTrue(gone("inbox-row-\(id)", timeout: 15))
        }
        openRequest("req-migration")
        tapOption("option-0-0")
        tapOption("option-1-1")
        type("ok", into: "answer-text-2")
        requireElement("send-button").tap()
        XCTAssertTrue(gone("inbox-row-req-migration", timeout: 15))
        shot("60-inbox-empty")
    }

    func testAnOfflineMacKeepsRequestsReadableButNotAnswerable() {
        launch("offline")
        _ = requireElement("inbox-row-req-select")
        shot("61-inbox-offline")
        openRequest("req-select")
        let send = requireElement("send-button")
        requireElement("option-0-0").tap()
        XCTAssertFalse(send.isEnabled, "nothing can be sent while the Mac is offline")
        shot("62-answer-offline")
    }

    func testTheInboxSaysPlainlyThatTheMonthIsCloseToAGigabyte() {
        launch("quota")
        _ = requireElement("inbox-row-req-select")
        let notice = requireElement("notice-traffic")
        XCTAssertTrue(notice.label.contains(localized("close to 1 GB", "快到 1 GB")), notice.label)
        // It only counts: what the broker's plan does at the end of the allowance is not its business.
        XCTAssertFalse(notice.label.contains(localized("allowance", "额度")), notice.label)
        XCTAssertFalse(notice.label.contains(localized("pauses", "暂停")), notice.label)
        shot("63-inbox-quota")
    }

    func testAClosedDataUseNoticeComesBackAtTheNextGigabyte() {
        let gate = "/tmp/ah-traffic-gate"
        try? FileManager.default.removeItem(atPath: gate)
        addTeardownBlock { try? FileManager.default.removeItem(atPath: gate) }
        launch("quota", extra: ["-AHTrafficGate", gate])
        _ = requireElement("inbox-row-req-select")
        _ = requireElement("notice-traffic")
        let close = requireElement("notice-traffic-close")
        XCTAssertGreaterThanOrEqual(close.frame.width, 43.9, "the ✕ is a small mark with a finger-sized target")
        XCTAssertGreaterThanOrEqual(close.frame.height, 43.9)
        close.tap()
        XCTAssertTrue(gone("notice-traffic"), "closing the notice takes it away")
        XCTAssertTrue(element("inbox-row-req-select").exists, "the requests stay")
        shot("63-inbox-quota-closed")
        // The month's use grows to close to the second GB (the mock does it when the file is there): a new reminder.
        FileManager.default.createFile(atPath: gate, contents: Data())
        let next = requireElement("notice-traffic", timeout: 30)
        XCTAssertTrue(next.label.contains(localized("close to 2 GB", "快到 2 GB")), next.label)
        shot("63-inbox-quota-next")
    }

    func testTheDataUseReminderIsSetOnTheMacsPage() {
        launch("quota", extra: ["-AHTab", "macs"])
        func choose(_ title: String) {
            reveal("traffic-reminder-step")
            requireElement("traffic-reminder-step").tap()
            let entry = app.buttons.matching(NSPredicate(format: "label == %@", title)).firstMatch
            XCTAssertTrue(entry.waitForExistence(timeout: 5), "the reminder menu has no entry \(title)")
            entry.tap()
        }
        reveal("traffic-reminder-step")
        shot("63-macs-reminder")
        // The month is at 0.9 GB: a step of 2 GB has nothing to say yet, and neither has a step that is off.
        choose(localized("Every 2 GB", "每 2 GB"))
        tab(localized("Inbox", "收件箱"))
        _ = requireElement("inbox-row-req-select")
        XCTAssertTrue(gone("notice-traffic", timeout: 5), "close to 2 GB it is not")
        tab(localized("Connect", "互联"))
        choose(localized("Off", "已关闭"))
        tab(localized("Inbox", "收件箱"))
        _ = requireElement("inbox-row-req-select")
        XCTAssertTrue(gone("notice-traffic", timeout: 5), "off means off")
        tab(localized("Connect", "互联"))
        choose(localized("Every 1 GB", "每 1 GB"))
        tab(localized("Inbox", "收件箱"))
        _ = requireElement("notice-traffic")
    }

    /// How long the mocked first sync takes in the tests below. The title only says "Updating…" while
    /// it lasts, and every query of the UI test costs about a second after a launch that takes several
    /// more: half a minute was gone before a test looked once the machine was busy with a build, so the
    /// waits for the end of the sync outlast it by a good margin.
    private static let syncDelay = "20"
    private static let syncWait: TimeInterval = 35

    func testTheInboxWaitsForTheMacsInsteadOfClaimingToBeEmpty() {
        launch("syncing", extra: ["-AHSyncDelay", Self.syncDelay])
        _ = requireElement("loading-placeholder")
        shot("64-inbox-loading")
        XCTAssertFalse(app.staticTexts[localized("All caught up", "已全部处理")].exists, "nothing is known yet, so nothing is 'caught up'")
        XCTAssertFalse(element("inbox-row-req-select").exists)
        // The title says so, but only after a short delay.
        _ = requireElement("sync-status")
        // The rows replace the placeholders once the Macs answered, and the title is itself again.
        _ = requireElement("inbox-row-req-select", timeout: Self.syncWait)
        XCTAssertTrue(gone("loading-placeholder"))
        XCTAssertTrue(gone("sync-status"))
        shot("65-inbox-synced")
    }

    func testRequestsKeptFromTheLastRunShowWhileTheTitleSaysUpdating() {
        launch("syncing", extra: ["-AHCached", "YES", "-AHSyncDelay", Self.syncDelay])
        _ = requireElement("inbox-row-req-select")
        XCTAssertFalse(element("loading-placeholder").exists, "there is something to show, so no placeholders")
        _ = requireElement("sync-status")
        shot("66-inbox-updating")
        XCTAssertTrue(gone("sync-status", timeout: Self.syncWait))
        XCTAssertTrue(element("inbox-row-req-select").exists, "the rows stay as they are")
    }

    func testAnUnreachableBrokerIsQuietAtFirstAndSaysSoLater() {
        launch("offline")
        // Asked first: the notice only follows after about ten seconds of reconnecting.
        XCTAssertFalse(element("notice-broker").exists, "nothing pops in while it is only reconnecting")
        _ = requireElement("inbox-row-req-select")
        _ = requireElement("sync-status")
        shot("67-inbox-reconnecting")
        let notice = requireElement("notice-broker", timeout: 25)
        XCTAssertTrue(notice.exists)
        shot("68-inbox-broker-notice")
    }

    func testTheAgentsTabWaitsForTheMacsToo() {
        launch("syncing", extra: ["-AHTab", "agents", "-AHSyncDelay", Self.syncDelay])
        _ = requireElement("loading-placeholder")
        shot("85-agents-loading")
        XCTAssertFalse(app.staticTexts[localized("No Agent sessions", "没有 Agent 会话")].exists)
        XCTAssertFalse(app.staticTexts[localized("Your devices are not reachable", "连不上你的设备")].exists, "still connecting is not unreachable")
        _ = requireElement("agent-row-\(workingAgent)", timeout: Self.syncWait)
        XCTAssertTrue(gone("loading-placeholder"))
    }

    // MARK: a tapped notification

    private var unavailableTitle: String { localized("Request unavailable", "请求不可用") }

    func testATappedNotificationShowsItsTextWhileTheRequestIsOnItsWay() {
        launch("syncing", extra: ["-AHSyncDelay", Self.syncDelay, "-AHNotify", "req-migration"])
        // The page opens at once from what the notification said; the request itself is not here yet.
        let hint = requireElement("request-placeholder-hint")
        // The made-up notification has the layout of one from a session with a title.
        XCTAssertTrue(hint.label.contains("Plan the users table migration"), hint.label)
        XCTAssertTrue(hint.label.contains("Cursor · HumanInLoop · Home MacBook Pro"), hint.label)
        XCTAssertTrue(hint.label.contains("Which database should the migration target?"), hint.label)
        XCTAssertFalse(app.staticTexts[unavailableTitle].exists, "it is on its way, not unavailable")
        shot("90-request-on-its-way")
        // The form takes its place once the Macs have answered.
        _ = requireElement("next-button", timeout: Self.syncWait)
        XCTAssertTrue(gone("request-placeholder"))
        shot("91-request-arrived")
    }

    func testARequestTheMacDoesNotHaveIsUnavailableOnlyOnceTheMacHasAnswered() {
        launch("syncing", extra: ["-AHSyncDelay", Self.syncDelay, "-AHNotify", "req-answered-elsewhere"])
        _ = requireElement("request-placeholder")
        XCTAssertFalse(app.staticTexts[unavailableTitle].exists, "the Macs have not answered yet")
        XCTAssertTrue(app.staticTexts[unavailableTitle].waitForExistence(timeout: Self.syncWait))
        XCTAssertTrue(gone("request-placeholder"))
        shot("92-request-gone")
    }

    func testARequestOfAMacOutOfReachSaysSoInsteadOfBeingUnavailable() {
        launch("offline", extra: ["-AHNotify", "req-late"])
        _ = requireElement("request-placeholder-hint")
        XCTAssertTrue(app.staticTexts[localized("The origin device is not reachable", "连不上来源设备")].exists)
        XCTAssertFalse(app.staticTexts[unavailableTitle].exists)
        shot("93-request-unreachable")
    }

    // MARK: the title of the session

    private let migrationTitle = "Plan the users table migration"

    func testTheInboxNamesARequestByItsSessionAndFallsBackToTheAgent() {
        launch()
        let titled = requireElement("inbox-row-req-migration")
        XCTAssertTrue(titled.label.contains(migrationTitle), titled.label)
        XCTAssertTrue(titled.label.contains("Cursor"), "the title took the Agent's place on the screen, VoiceOver still names it: \(titled.label)")
        let plain = requireElement("inbox-row-req-select")
        XCTAssertTrue(plain.label.contains("Claude Code"), plain.label)
        XCTAssertFalse(plain.label.contains(migrationTitle))
        shot("94-inbox-session-titles")
    }

    func testARequestPageLeadsWithTheTitleOfItsSession() {
        launch(extra: ["-AHOpen", "req-migration"])
        XCTAssertEqual(requireElement("request-title").label, migrationTitle)
        XCTAssertEqual(requireElement("request-origin").label, "Cursor · HumanInLoop · Home MacBook Pro")
        shot("95-request-session-title")
    }

    func testARequestPageWithoutATitleKeepsItsAgentHeader() {
        launch(extra: ["-AHOpen", "req-select"])
        _ = requireElement("option-0-0")
        XCTAssertFalse(element("request-title").exists)
        XCTAssertTrue(app.staticTexts["Claude Code"].exists)
        shot("96-request-no-session-title")
    }

    func testHistoryNamesFinishedRequestsBySessionAndSearchesTheTitles() {
        launch(extra: ["-AHTab", "history"])
        let titled = requireElement("history-row-req-old-1")
        XCTAssertTrue(titled.label.contains("Cache the APNs token"), titled.label)
        XCTAssertTrue(titled.label.contains("Claude Code"), "VoiceOver still names the Agent: \(titled.label)")
        let plain = requireElement("history-row-req-old-2")
        XCTAssertTrue(plain.label.contains("Cursor"), plain.label)
        shot("97-history-session-titles")

        // The title is one of the things the search looks through ("Cache" is in no other row).
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        search.tap()
        search.typeText("Cache")
        XCTAssertTrue(gone("history-row-req-old-2"))
        XCTAssertTrue(element("history-row-req-old-1").exists)
    }

    func testAFinishedRequestOpensWithItsSessionTitle() {
        launch(extra: ["-AHTab", "history"])
        requireElement("history-row-req-old-1").tap()
        XCTAssertEqual(requireElement("history-title").label, "Cache the APNs token")
        shot("98-history-detail-session-title")
    }

    func testANewRequestKeepsItsSessionTitleWhileTheAnimationReplacesItsBanner() {
        launch(extra: ["-AHArrival", "Review the release notes", "-AHArrivalMotionSlowdown", "10"])
        let row = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH %@", "inbox-row-req-live-")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 15))
        XCTAssertTrue(row.label.contains("Review the release notes"), row.label)
        XCTAssertFalse(element("banner").exists)
        shot("99-arrival-session-title")
    }

    func testANewRequestWithoutATitleKeepsItsInboxFallbackName() {
        launch(extra: ["-AHArrival", "none", "-AHArrivalMotionSlowdown", "10"])
        let row = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH %@", "inbox-row-req-live-")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 15))
        XCTAssertTrue(row.label.contains("Cursor"), row.label)
        XCTAssertFalse(element("banner").exists)
    }

    // MARK: moving on after sending

    func testAfterSendingThePageShowsAReceiptThenTheNextRequestSlidesIn() {
        launch(autoAdvance: true, extra: ["-AHAdvanceHold", "2", "-AHAdvanceSettle", "1.2"])
        openRequest("req-select")
        requireElement("option-0-0").tap()
        requireElement("send-button").tap()
        _ = requireElement("sent-receipt", timeout: 10)
        shot("18-sent-receipt")
        // (The form is hidden from accessibility while the receipt is up: asking the hittability of a
        // button in the middle of that hiding can fail outright on a busy machine.)
        XCTAssertTrue(gone("send-button", timeout: 10), "the receipt takes the form's place")
        // The next request slides in over the receipt, with a pill saying how many are left.
        _ = requireElement("sent-pill", timeout: 10)
        shot("19-sent-pill")
        _ = requireElement("submit-button", timeout: 10)
        XCTAssertTrue(gone("sent-receipt", timeout: 10))
        // Back leads to the list, not to the page that was sent.
        app.navigationBars.buttons.firstMatch.tap()
        _ = requireElement("inbox-row-req-migration")
        XCTAssertFalse(element("inbox-row-req-select").exists)
    }

    /// The page that follows a long form read to its end is a page of its own: it starts at its top and
    /// has not been read, however far the one before it went. (It used to take over the scroll position
    /// and the reading state of the page it replaced: it showed its end, with "Send" at the bottom.)
    func testTheNextRequestStartsAtItsTopAndIsNotReadYet() {
        launch("longs", autoAdvance: true, extra: ["-AHAdvanceHold", "2"])
        openRequest("req-migration")
        tapOption("option-0-0")
        tapOption("option-1-0")
        reveal("answer-text-2")
        XCTAssertTrue(answeredCount().contains("2/3"))
        requireElement("send-button").tap()
        _ = requireElement("sent-receipt", timeout: 10)
        XCTAssertTrue(gone("sent-receipt", timeout: 20))

        XCTAssertTrue(answeredCount().contains("0/3"), "it is the other request, nothing is answered yet")
        let title = requireElement("request-title")
        let navigationBar = app.navigationBars.firstMatch
        XCTAssertGreaterThanOrEqual(title.frame.minY, navigationBar.frame.maxY, "the page starts at its top: \(title.frame)")
        _ = requireElement("next-button")
        XCTAssertFalse(element("send-button").exists, "the end of this form has not been seen")
        shot("20-next-request-at-top")

        // The page of a request that was sent is not kept below it.
        app.navigationBars.buttons.firstMatch.tap()
        _ = requireElement("inbox-row-req-migration-2")
        XCTAssertFalse(element("inbox-row-req-migration").exists)
    }

    func testWithoutAutoAdvanceTheReceiptLeadsBackToTheList() {
        launch(extra: ["-AHAdvanceHold", "1.5"])
        openRequest("req-select")
        requireElement("option-0-0").tap()
        requireElement("send-button").tap()
        _ = requireElement("sent-receipt", timeout: 10)
        XCTAssertTrue(gone("sent-receipt", timeout: 10))
        _ = requireElement("inbox-row-req-migration")
        XCTAssertFalse(element("sent-pill").exists, "there is no next request to point at")
    }

    // MARK: agents

    func testAgentsTabListsSessionsByStateAndFilters() {
        launch(extra: ["-AHTab", "agents"])
        for key in [workingAgent, waitingAgent, idleAgent, endedAgent, officeAgent, unsupportedAgent] {
            _ = requireElement("agent-row-\(key)")
        }
        _ = requireElement("new-task")
        XCTAssertFalse(element("filter-note").exists)
        shot("70-agents")

        chooseFilter("Office iMac")
        XCTAssertTrue(gone("agent-row-\(workingAgent)"))
        XCTAssertTrue(element("agent-row-\(officeAgent)").exists)
        XCTAssertTrue(element("agent-row-\(unsupportedAgent)").exists)

        requireElement("filter-clear").tap()
        _ = requireElement("agent-row-\(waitingAgent)")
    }

    func testThereIsNoWayToFollowAnAgentButTheOnesTheMacNotifiesAboutAreMarked() {
        launch(extra: ["-AHTab", "agents"])
        let notifies = localized("Will notify you", "会通知你")
        // The demo Macs follow the working, the idle and the office Agent; the one that waits is not followed.
        for key in [workingAgent, idleAgent, officeAgent] {
            XCTAssertTrue(requireElement("agent-row-\(key)").label.contains(notifies), "\(key) is not marked as notifying")
        }
        for key in [waitingAgent, endedAgent, unsupportedAgent] {
            XCTAssertFalse(requireElement("agent-row-\(key)").label.contains(notifies), "\(key) is marked as notifying")
        }
        shot("71-agents-notifying")
        // The filter only offers the Macs: nothing is left of "Following".
        requireElement("filter-menu").tap()
        XCTAssertTrue(app.buttons["Office iMac"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons[localized("Following", "已关注")].exists)
        app.buttons["Office iMac"].tap()
        requireElement("filter-clear").tap()

        // The page of a followed Agent says so in a line; there is no button to follow or unfollow.
        requireElement("agent-row-\(workingAgent)").tap()
        _ = requireElement("watch-card")
        let note = requireElement("follow-note")
        XCTAssertTrue(note.label.contains(localized("finishes or fails", "完成或出错")), note.label)
        XCTAssertFalse(element("follow-button").exists)
        shot("72-agent-notifying")
    }

    func testTheNotificationLineIsOnlyOnTheAgentsTheMacNotifiesAbout() {
        launch(extra: ["-AHTab", "agents", "-AHOpenAgent", waitingAgent])
        _ = requireElement("watch-card")
        XCTAssertFalse(element("follow-note").exists, "that Agent is not followed")
        XCTAssertFalse(element("follow-button").exists)
        shot("85-agent-not-notifying")
    }

    func testALongCurrentToolDoesNotWidenTheAgentRow() {
        launch(extra: ["-AHTab", "agents"])
        // The office Agent is running "Shell: cargo test --manifest-path …", far wider than a phone.
        let row = requireElement("agent-row-\(officeAgent)")
        let screen = app.windows.firstMatch.frame
        XCTAssertGreaterThanOrEqual(row.frame.minX, 0)
        XCTAssertLessThanOrEqual(row.frame.maxX, screen.maxX + 0.5, "the row grew past the screen: \(row.frame)")
        shot("84-agent-long-tool")
    }

    func testAWorkingAgentShowsALiveView() {
        launch(extra: ["-AHTab", "agents"])
        requireElement("agent-row-\(workingAgent)").tap()
        _ = requireElement("watch-card")
        _ = requireElement("watch-live")
        shot("72-agent-working")
    }

    func testAMessageToAWorkingAgentIsQueuedAndCanBeWithdrawn() {
        launch(extra: ["-AHTab", "agents", "-AHOpenAgent", workingAgent, "-AHHoldInterjects", "YES"])
        let field = requireElement("interject-field")
        let send = requireElement("interject-send")
        XCTAssertFalse(send.isEnabled, "nothing to send yet")
        field.tap()
        field.typeText("Also run the Windows build.")
        XCTAssertTrue(send.isEnabled)
        shot("73-interject-typed")
        send.tap()
        _ = requireElement("interject-pending")
        XCTAssertTrue(send.waitForExistence(timeout: 2))
        XCTAssertFalse(send.isEnabled, "the form is empty again")
        shot("74-interject-pending")
        requireElement("interject-withdraw").tap()
        XCTAssertTrue(gone("interject-pending"))
    }

    func testEditingQueuedMessagesPutsTheirTextBack() {
        launch(extra: ["-AHTab", "agents", "-AHOpenAgent", workingAgent, "-AHHoldInterjects", "YES"])
        let field = requireElement("interject-field")
        field.tap()
        field.typeText("Check the Linux build too.")
        requireElement("interject-send").tap()
        requireElement("interject-edit").tap()
        XCTAssertTrue(gone("interject-pending"))
        XCTAssertEqual(requireElement("interject-field").value as? String, "Check the Linux build too.")
    }

    func testTheAgentPickingUpAMessageIsAnnounced() {
        launch(extra: ["-AHTab", "agents", "-AHOpenAgent", workingAgent])
        let field = requireElement("interject-field")
        field.tap()
        field.typeText("Please keep going.")
        requireElement("interject-send").tap()
        XCTAssertTrue(waitForLabel("interject-notice", localized("The Agent read your message.", "Agent 已读取你的消息。"), timeout: 15))
        shot("75-interject-read")
        XCTAssertTrue(gone("interject-pending"))
    }

    func testAnAgentThatCannotReceiveMessagesSaysWhy() {
        launch(extra: ["-AHTab", "agents", "-AHOpenAgent", unsupportedAgent])
        _ = requireElement("interject-unavailable")
        XCTAssertFalse(element("interject-field").exists)
        shot("76-agent-unsupported")
    }

    func testAnAgentWaitingForAnAnswerLinksToItsQuestion() {
        launch(extra: ["-AHTab", "agents", "-AHOpenAgent", waitingAgent])
        shot("77-agent-waiting")
        requireElement("answer-waiting").tap()
        _ = requireElement("answered-count")
    }

    func testAFollowedAgentFinishingShowsABannerThatOpensIt() {
        launch(extra: ["-AHTab", "agents", "-AHFollowEvent", "done"])
        let banner = requireElement("banner", timeout: 15)
        shot("78-follow-banner")
        XCTAssertTrue(banner.label.contains(localized("Agent finished", "Agent 已完成")))
        banner.tap()
        _ = requireElement("watch-card")
    }

    func testCreatingATaskWalksThroughTheFormAndOpensTheNewAgent() {
        launch(extra: ["-AHTab", "agents"])
        requireElement("new-task").tap()
        // iOS 18 also gives a toolbar wrapper this identifier; its enabled flag is not the button's.
        let start = app.buttons["task-start"]
        XCTAssertTrue(start.waitForExistence(timeout: 20))
        XCTAssertFalse(start.isEnabled)
        shot("79-task-form")
        // The Mac asks every time: nothing is preselected, so the choice comes first.
        tapOption("task-permission-default")
        XCTAssertFalse(start.isEnabled, "still no text")
        type("Add a dark mode toggle to the settings page.", into: "task-text")
        XCTAssertTrue(start.isEnabled)
        shot("80-task-filled")
        start.tap()
        _ = requireElement("task-progress")
        shot("81-task-progress")
        let open = requireElement("task-open-agent", timeout: 30)
        XCTAssertTrue(requireElement("task-launch-stage").label.contains(localized("in a terminal", "在终端中")))
        // The new Agent is one the Mac notifies about: the page says what to expect.
        let promise = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", localized("when it finishes or fails", "完成或出错时"))).firstMatch
        XCTAssertTrue(promise.waitForExistence(timeout: 5), "the progress page does not say that the Agent will notify")
        shot("82-task-notifying")
        open.tap()
        _ = requireElement("watch-card")
        _ = requireElement("follow-note")
    }

    func testLeavingAFilledTaskFormAsksBeforeDiscarding() {
        launch(extra: ["-AHTab", "agents", "-AHNewTask", "YES"])
        type("A task I may not send.", into: "task-text")
        requireElement("task-cancel").tap()
        let discard = app.buttons.matching(NSPredicate(format: "label == %@", localized("Discard", "放弃"))).firstMatch
        XCTAssertTrue(discard.waitForExistence(timeout: 5))
        shot("82-task-discard")
        discard.tap()
        XCTAssertTrue(gone("task-start"))
    }

    func testAMacCanBeToldToSendQuestionsToThisPhone() {
        launch(extra: ["-AHTab", "macs"])
        requireElement("mac-row-\(homeMac)").tap()
        reveal("take-slot")
        shot("83-take-slot")
        requireElement("take-slot").tap()
        XCTAssertTrue(gone("take-slot", timeout: 15))
    }
}

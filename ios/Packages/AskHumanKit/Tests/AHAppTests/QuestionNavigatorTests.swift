import CoreGraphics
import XCTest
@testable import AHCore

/// Tests for the unified iOS "Next" navigation state machine (spec `ios-answer-flow.md` F1–F7, F12–F13).
final class QuestionNavigatorTests: XCTestCase {
    typealias Viewport = QuestionNavigator.Viewport
    typealias Target = QuestionNavigator.Target

    /// A phone screen: the visible area runs from 100 to 700 (600 high).
    private func viewport(_ cards: [CGRect], top: CGFloat = 100, bottom: CGFloat = 700) -> Viewport {
        var map: [Int: CGRect] = [:]
        for (index, frame) in cards.enumerated() { map[index] = frame }
        return Viewport(cards: map, top: top, bottom: bottom)
    }

    private func card(_ minY: CGFloat, _ height: CGFloat) -> CGRect {
        CGRect(x: 16, y: minY, width: 358, height: height)
    }

    /// Three cards of 330 with 16 between them, scrolled so that the first one starts at `first`.
    private func three(first: CGFloat) -> Viewport {
        viewport([card(first, 330), card(first + 346, 330), card(first + 692, 330)])
    }

    // MARK: viewport-based navigation (no active anchor)

    func testNextTopAlignsFirstQuestionBelowTheCurrentOne() {
        // Q1 is at the top (110–440), Q2 sticks out at the bottom (456–786), Q3 is below.
        XCTAssertEqual(QuestionNavigator.next(in: three(first: 110), count: 3), Target(question: 1, anchor: .top))
    }

    func testAQuestionSeenButNotAnsweredIsNotSkippedAfterScrollingBack() {
        // The person scrolled back to the top: Q1 is at 110–440, Q2 at 456–786, Q3 below.
        XCTAssertEqual(QuestionNavigator.next(in: three(first: 110), count: 3), Target(question: 1, anchor: .top))
        // After Q2 is top-aligned (Q1 at -236, Q2 at 110–440, Q3 at 456–786): next is Q3.
        XCTAssertEqual(QuestionNavigator.next(in: three(first: -236), count: 3), Target(question: 2, anchor: .top))
    }

    func testALongMessageThatHidesTheFirstQuestionLeadsToTheFirstQuestionTopAligned() {
        XCTAssertEqual(QuestionNavigator.next(in: three(first: 900), count: 3), Target(question: 0, anchor: .top))
    }

    func testAQuestionAlreadyAtTopIsNeverRetargetedEvenWhenSlightlyPastBottomBar() {
        // Q0 sits at top (112) and its optional note box extends 25 pt below bottom (725 > 700).
        // Old bottom-edge logic re-highlighted Q0; top-edge logic moves straight to Q1.
        let screen = viewport([card(112, 613), card(741, 300), card(1057, 300)])
        XCTAssertEqual(QuestionNavigator.next(in: screen, count: 3), Target(question: 1, anchor: .top))
    }

    func testSmallBottomSlackDoesNotRetargetAComfortablyVisibleCard() {
        // Q0 ends 12 pt below bottom (within 16 pt bottomTolerance): treated as visible, moves on.
        let screen = viewport([card(380, 332), card(728, 300)])
        XCTAssertEqual(QuestionNavigator.next(in: screen, count: 2), Target(question: 1, anchor: .top))
    }

    func testNothingIsLeftOnceTheLastQuestionIsOnScreen() {
        XCTAssertNil(QuestionNavigator.next(in: three(first: -500), count: 3))
        XCTAssertNil(QuestionNavigator.next(in: viewport([card(110, 100), card(226, 200)]), count: 2), "a form that fits")
    }

    func testTallNonLastQuestionAdvancesInOneTapWithoutTwoStepScrolling() {
        // Q1 is 900 high (taller than the 600 viewport). Q0 and Q2 are 200 high, 16 apart.
        func form(scrolledTo q1Top: CGFloat) -> Viewport {
            viewport([card(q1Top - 216, 200), card(q1Top, 900), card(q1Top + 916, 200)])
        }
        // Before reaching Q1: leads to Q1 top-aligned.
        XCTAssertEqual(QuestionNavigator.next(in: form(scrolledTo: 326), count: 3), Target(question: 1, anchor: .top))
        // Once Q1's top is at the top (112, within topLeadIn): one tap moves straight to Q2, never re-flashes Q1.
        XCTAssertEqual(QuestionNavigator.next(in: form(scrolledTo: 112), count: 3), Target(question: 2, anchor: .top))
        // Halfway down tall Q1: still moves straight to Q2.
        XCTAssertEqual(QuestionNavigator.next(in: form(scrolledTo: -100), count: 3), Target(question: 2, anchor: .top))
    }

    func testTallUnansweredLastQuestionRevealsItsBottomWithoutFlashingToUnlockSend() {
        // Q1 is the last question and 900 high, currently top-aligned at 112 so its bottom (1012) is off screen.
        let screen = viewport([card(-234, 330), card(112, 900)])
        // Before reaching end ("Next" is still the main button): scrolls to bottom without re-flashing.
        XCTAssertEqual(
            QuestionNavigator.next(in: screen, count: 2, hasReachedEnd: false),
            Target(question: 1, anchor: .bottom, flash: false)
        )
        XCTAssertEqual(
            QuestionNavigator.next(after: 1, in: screen, count: 2, hasReachedEnd: false),
            Target(question: 1, anchor: .bottom, flash: false)
        )
        // Once end was reached (e.g. user already answered Q1 so "Send" is shown): returns nil.
        XCTAssertNil(QuestionNavigator.next(in: screen, count: 2, hasReachedEnd: true))
        XCTAssertNil(QuestionNavigator.next(after: 1, in: screen, count: 2, hasReachedEnd: true))
    }

    func testMissingFramesAreLeftOut() {
        var screen = three(first: 110)
        screen.cards[1] = nil
        XCTAssertEqual(QuestionNavigator.next(in: screen, count: 3), Target(question: 2, anchor: .top), "an unmeasured card cannot be the target")
        XCTAssertNil(QuestionNavigator.next(in: Viewport(cards: [:], top: 100, bottom: 700), count: 3), "nothing is laid out yet")
    }

    func testASingleQuestionHasNoNext() {
        XCTAssertNil(QuestionNavigator.next(in: viewport([card(110, 250)]), count: 1))
    }

    // MARK: anchored navigation (after toggling option, typing, dismissing keyboard, or prior Next)

    func testAnchoredQuestionNeverBouncesBackToItselfEvenWhenPartiallyBelowBar() {
        // Q0 starts at 380 and extends 40 pt below bottom bar (740 > 700), e.g. user tapped an option
        // on Q0 without scrolling Q0 to the top first, or dismissed the keyboard right after typing.
        let screen = viewport([card(380, 360), card(756, 300), card(1072, 300)])
        XCTAssertEqual(QuestionNavigator.next(in: screen, count: 3), Target(question: 0, anchor: .top), "without anchor, brings Q0 up")
        XCTAssertEqual(QuestionNavigator.next(after: 0, in: screen, count: 3), Target(question: 1, anchor: .top), "with anchor on Q0, advances to Q1")
    }

    func testAnchoredShortFormBringsNextVisibleQuestionToTopInsteadOfSkippingIt() {
        // Q0 and Q1 both sit on screen while Q2 is below. Answering Q0 and tapping Next leads to Q1,
        // scrolling Q1 cleanly to the top rather than skipping Q1 to Q2.
        let screen = viewport([card(112, 200), card(328, 200), card(544, 300)])
        XCTAssertEqual(QuestionNavigator.next(after: 0, in: screen, count: 3), Target(question: 1, anchor: .top))
        XCTAssertEqual(QuestionNavigator.next(after: 1, in: screen, count: 3), Target(question: 2, anchor: .top))
    }

    func testAnchoredNextStaysOnlyWhenTargetIsAlreadyTopAlignedAndFullyVisible() {
        // Q1 is already positioned at viewport.top + topPadding (112) and ends above viewport.bottom.
        let screen = viewport([card(-234, 330), card(112, 300), card(428, 300)])
        XCTAssertEqual(QuestionNavigator.next(after: 0, in: screen, count: 3), Target(question: 1, anchor: .stay))
    }

    func testAnchoredNextOnLastQuestionLeadsNowhereOnceEndIsReached() {
        // Even if the last question extends slightly below the bottom bar, an anchor on the last
        // question never falls back to re-highlighting it once Send is available.
        let screen = viewport([card(-600, 330), card(-254, 330), card(380, 350)])
        XCTAssertNil(QuestionNavigator.next(after: 2, in: screen, count: 3, hasReachedEnd: true))
        XCTAssertNil(QuestionNavigator.next(after: 0, in: viewport([card(110, 250)]), count: 1))
    }

    func testAnchoredUnmeasuredNextQuestionHasNoTarget() {
        var screen = three(first: 110)
        screen.cards[1] = nil
        XCTAssertNil(QuestionNavigator.next(after: 0, in: screen, count: 3))
        XCTAssertNil(QuestionNavigator.next(after: 7, in: three(first: 110), count: 3))
    }

    // MARK: dynamic "Send" vs "Next" primary button (Option 2)

    func testShowsSendStaysFalseBeforeLastQuestionEvenWhenLastQuestionPeeksIntoView() {
        // 4 questions: user landed on Q2 (index 2, top-aligned at 112), and short Q3 (index 3, 348...508)
        // also fits on screen right below Q2. Because anchor is 2 < 3, the primary button must stay
        // "Next" so the user does not accidentally send before reaching Q3.
        let screen = viewport([card(-600, 330), card(-254, 330), card(112, 220), card(348, 160)])
        XCTAssertFalse(QuestionNavigator.showsSend(in: screen, count: 4, anchor: 2, lastReady: false))
        // Once the user advances to Q3 (anchor == 3), the primary button becomes "Send".
        XCTAssertTrue(QuestionNavigator.showsSend(in: screen, count: 4, anchor: 3, lastReady: false))
    }

    func testShowsSendRevertsToNextAfterScrollingBackUp() {
        // After reaching Q3, scrolling back up clears the anchor (`anchor == nil`) with Q1/Q2/Q3 below:
        // primary button reverts immediately to "Next" so tapping it never accidentally sends.
        XCTAssertFalse(QuestionNavigator.showsSend(in: three(first: 110), count: 3, anchor: nil, lastReady: true))
        // Manually scrolling all the way to the bottom shows "Send" again.
        XCTAssertTrue(QuestionNavigator.showsSend(in: three(first: -500), count: 3, anchor: nil, lastReady: false))
        // Single question always shows "Send".
        XCTAssertTrue(QuestionNavigator.showsSend(in: viewport([card(110, 250)]), count: 1, anchor: nil, lastReady: false))
    }

    func testShowsSendHandlesTallLastQuestionByReadinessAndBottomVisibility() {
        // Q1 is the last question, 900 high, top-aligned at 112 so its bottom (1012) is below 700.
        let screen = viewport([card(-234, 330), card(112, 900)])
        XCTAssertFalse(QuestionNavigator.showsSend(in: screen, count: 2, anchor: 1, lastReady: false))
        // Answering or focusing the tall last question unlocks "Send" immediately.
        XCTAssertTrue(QuestionNavigator.showsSend(in: screen, count: 2, anchor: 1, lastReady: true))
    }

    // MARK: revealing a given question (select-only hint)

    func testRevealLeavesAQuestionThatIsAllOnScreenAlone() {
        let screen = viewport([card(110, 250), card(376, 250)])
        XCTAssertNil(QuestionNavigator.reveal(1, in: screen))
    }

    func testRevealAlwaysTopAlignsOffScreenQuestions() {
        let above = viewport([card(-300, 250), card(-34, 250), card(232, 250)])
        XCTAssertEqual(QuestionNavigator.reveal(0, in: above), Target(question: 0, anchor: .top))
        XCTAssertEqual(QuestionNavigator.reveal(1, in: above), Target(question: 1, anchor: .top))

        let below = viewport([card(110, 250), card(900, 250)])
        XCTAssertEqual(QuestionNavigator.reveal(1, in: below), Target(question: 1, anchor: .top))

        let tall = viewport([card(110, 250), card(900, 800)])
        XCTAssertEqual(QuestionNavigator.reveal(1, in: tall), Target(question: 1, anchor: .top))
        XCTAssertNil(QuestionNavigator.reveal(5, in: below))
    }
}

import CoreGraphics

/// Where the "Next" button of a multi-question form leads (spec `ios-answer-flow.md` F1–F7, F12–F13).
///
/// The model keeps one unified rule:
/// - **Only unanswered questions are targeted**: already-answered questions are skipped, matching the
///   Mac popup's forward `Cmd+Return` search (`nextUnansweredAfter`).
/// - **When the user has a current question anchor** (from toggling an option, typing or focusing a
///   text field—even after dismissing the keyboard—adding/removing an attachment, picking a todo,
///   or landing via a prior "Next" tap), "Next" strictly advances to the first unanswered question
///   after `anchor` and aligns its top below the navigation bar. It never bounces back to the
///   question just worked on.
/// - **When there is no anchor** (fresh open, or after the user deliberately scrolled away), "Next"
///   skips answered cards, cards whose top is already at/above the reading zone
///   (`minY <= top + topLeadIn`), and cards whose bottom is already comfortably on screen
///   (`maxY <= bottom + bottomTolerance`), and leads to the first remaining card, top-aligned.
/// - **One tap, one question**: tall cards are no longer split into a two-step top-then-bottom
///   scroll that flashes the same card twice. The sole bottom-scroll exception is an unanswered
///   tall *last* question whose bottom has not been seen yet (`!hasReachedEnd`): tapping "Next"
///   scrolls to its bottom without re-flashing it so "Send" unlocks instead of leaving a dead
///   button.
public enum QuestionNavigator {
    /// Which edge of the visible area the question is lined up with.
    public enum Anchor: Equatable, Sendable {
        case top
        case bottom
        /// The question is already cleanly positioned at the top and fully visible: only flash it.
        case stay
    }

    public struct Target: Equatable, Sendable {
        public let question: Int
        public let anchor: Anchor
        /// Whether the landing card should flash. `false` only when revealing the bottom of a tall
        /// last question that the user is already reading (to unlock "Send").
        public let flash: Bool

        public init(question: Int, anchor: Anchor, flash: Bool = true) {
            self.question = question
            self.anchor = anchor
            self.flash = flash
        }
    }

    /// What the screen shows of the form, all in one coordinate space.
    public struct Viewport: Equatable, Sendable {
        /// The frame of every question card.
        public var cards: [Int: CGRect]
        /// Where the visible area starts (below the navigation bar).
        public var top: CGFloat
        /// Where the visible area ends (above the bottom bar / keyboard).
        public var bottom: CGFloat

        public init(cards: [Int: CGRect], top: CGFloat, bottom: CGFloat) {
            self.cards = cards
            self.top = top
            self.bottom = bottom
        }

        public var height: CGFloat { bottom - top }
    }

    /// Breathing gap below the navigation bar when aligning a question card to the top.
    public static let topPadding: CGFloat = 12
    /// Slack for layout rounding, bottom card padding, and the floating glass bar's soft edge.
    /// Shared with `ReadingTracker.markSeen` so "seen" and "more below" never disagree by a few points.
    public static let bottomTolerance: CGFloat = 16
    /// A card whose top is already at or above `viewport.top + topLeadIn` is already the active
    /// reading card, so "Next" moves past it even when the card is taller than the screen.
    private static let topLeadIn: CGFloat = 24
    /// Tolerance around `viewport.top + topPadding` to treat a card as already top-aligned.
    private static let alignedTolerance: CGFloat = 8

    /// The first unanswered question strictly after `question`, or `nil` when every subsequent
    /// question is already answered (or `question` is the last question).
    public static func nextUnanswered(
        after question: Int,
        count: Int,
        answered: Set<Int>
    ) -> Int? {
        guard count > 1, (0..<count).contains(question), question + 1 < count else { return nil }
        return ((question + 1)..<count).first { !answered.contains($0) }
    }

    /// The target of "Next" when no interaction anchor is active (fresh open or after manual scroll).
    /// Skips questions already in `answered`.
    public static func next(
        in viewport: Viewport,
        count: Int,
        answered: Set<Int> = [],
        hasReachedEnd: Bool = true
    ) -> Target? {
        guard count > 1 else { return nil }
        for question in 0..<count {
            if answered.contains(question) { continue }
            guard let frame = viewport.cards[question] else { continue }
            if frame.minY <= viewport.top + topLeadIn { continue }
            if frame.maxY <= viewport.bottom + bottomTolerance { continue }
            return Target(question: question, anchor: .top)
        }
        if !hasReachedEnd,
           !answered.contains(count - 1),
           let last = viewport.cards[count - 1],
           last.maxY > viewport.bottom + bottomTolerance {
            return Target(question: count - 1, anchor: .bottom, flash: false)
        }
        return nil
    }

    /// The target of "Next" when the user's current question anchor is known (e.g. option tapped,
    /// text typed or focused, attachment changed, or previous "Next" landing).
    ///
    /// Always advances strictly past `question` to the next unanswered question (never bouncing back
    /// to `question` or landing on an already-answered question), except when `question` is an
    /// unanswered tall last question whose bottom still blocks "Send".
    public static func next(
        after question: Int,
        in viewport: Viewport,
        count: Int,
        answered: Set<Int> = [],
        hasReachedEnd: Bool = true
    ) -> Target? {
        guard count > 1, (0..<count).contains(question) else { return nil }
        if let target = nextUnanswered(after: question, count: count, answered: answered) {
            guard let frame = viewport.cards[target] else { return nil }
            let alreadyTopAligned = abs(frame.minY - (viewport.top + topPadding)) <= alignedTolerance
            let bottomVisible = frame.maxY <= viewport.bottom + bottomTolerance
            return Target(question: target, anchor: alreadyTopAligned && bottomVisible ? .stay : .top)
        }
        if question == count - 1,
           !hasReachedEnd,
           !answered.contains(question),
           let last = viewport.cards[question],
           last.maxY > viewport.bottom + bottomTolerance {
            return Target(question: question, anchor: .bottom, flash: false)
        }
        return nil
    }

    /// Whether the single bottom-right primary button should show "Send" instead of "Next"
    /// (spec `ios-answer-flow.md` F5/F6, revised 2026-12-05).
    ///
    /// Unlike the old one-way latch, this dynamically follows where the user actually is so tapping
    /// the bottom-right button while reading or editing an earlier question can never accidentally
    /// submit an incomplete form, while never forcing the user to step through already-answered
    /// questions:
    /// - Single question (`count <= 1`): always `true`.
    /// - Active anchor with an unanswered question after it: `false` ("Next"), even if that
    ///   question happens to peek into view on a tall screen.
    /// - Active anchor before the last question with every subsequent question already answered:
    ///   `true` ("Send"), matching Mac popup's `cmdEnterWillSubmit`.
    /// - Active anchor on the last question (`anchor == count - 1`): `true` ("Send") when the last
    ///   question is ready (`lastReady`: answered or focused) or its bottom is within
    ///   `bottomTolerance` of `viewport.bottom`.
    /// - No anchor (`anchor == nil`, fresh open or after scrolling back): `true` iff no unreached
    ///   unanswered question remains below (`next(in:count:answered:hasReachedEnd: lastReady) == nil`).
    public static func showsSend(
        in viewport: Viewport,
        count: Int,
        anchor: Int?,
        answered: Set<Int> = [],
        lastReady: Bool
    ) -> Bool {
        guard count > 1 else { return true }
        if let anchor {
            guard (0..<count).contains(anchor) else {
                return next(in: viewport, count: count, answered: answered, hasReachedEnd: lastReady) == nil
            }
            if nextUnanswered(after: anchor, count: count, answered: answered) != nil {
                return false
            }
            if anchor < count - 1 {
                // Every subsequent question (including the last) is already answered.
                return true
            }
            if lastReady || answered.contains(count - 1) { return true }
            guard let last = viewport.cards[count - 1] else { return false }
            return last.maxY <= viewport.bottom + bottomTolerance
        }
        return next(in: viewport, count: count, answered: answered, hasReachedEnd: lastReady) == nil
    }

    /// How to bring a given question into view (e.g. the select-only "Every question needs a
    /// selection" hint), or `nil` when all of it is already visible on screen.
    public static func reveal(_ question: Int, in viewport: Viewport) -> Target? {
        guard let frame = viewport.cards[question] else { return nil }
        let onScreen = frame.minY >= viewport.top - 1 && frame.maxY <= viewport.bottom + bottomTolerance
        if onScreen { return nil }
        return Target(question: question, anchor: .top)
    }
}

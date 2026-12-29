import SwiftUI
import UIKit
import AHCore

/// Public UIKit geometry markers; no scroll delegate is replaced and no editor is focused.
struct RequestReadingAnchor: UIViewRepresentable {
    var owner: String? = nil
    let name: String
    func makeUIView(context: Context) -> RequestReadingAnchorView { RequestReadingAnchorView(anchor: self) }
    func updateUIView(_ view: RequestReadingAnchorView, context: Context) {
        view.anchor = self
        view.commands = context.environment.requestScrollCommands
    }
}

final class RequestReadingAnchorView: UIView {
    var anchor: RequestReadingAnchor
    var name: String { anchor.name }
    weak var commands: RequestScrollCommands?
    override func didMoveToWindow() { super.didMoveToWindow(); commands?.coordinator?.enqueue() }
    override func layoutSubviews() { super.layoutSubviews(); commands?.coordinator?.enqueue() }
    init(anchor: RequestReadingAnchor) { self.anchor = anchor; super.init(frame: .zero); isUserInteractionEnabled = false }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
}

/// A reader's explicit navigation takes the scroll view even if the new bodies have not settled yet.
@MainActor
final class RequestScrollCommands {
    fileprivate weak var coordinator: RequestScrollPosition.Coordinator?
    func go(to target: QuestionNavigator.Target, owner: String) {
        coordinator?.go(to: target, owner: owner)
    }

    func centerTodo(_ key: String) {
        coordinator?.centerTodo(key)
    }

    func revealNote(_ id: String, isFirstCard: Bool, animated: Bool) {
        coordinator?.revealNote(id, isFirstCard: isFirstCard, animated: animated)
    }

    func refreshVisibility() {
        coordinator?.enqueue()
    }

    func userMoved() {
        coordinator?.relinquish()
        coordinator?.cancelUserDragTracking()
        // A focused caret may already be visible. It will produce no offset notification to record its new passage.
        coordinator?.enqueue()
    }
}

extension EnvironmentValues {
    @Entry var requestScrollCommands: RequestScrollCommands?
}

struct RequestScrollPosition: UIViewRepresentable {
    @Environment(\.requestScrollCommands) private var commands
    let id: String
    let store: AppStore
    var ready = true
    var pendingWebIDs: Set<String> = []
    /// Changes whenever the person asks for something that moves the page by itself (the session history from
    /// the menu): a position still waiting to be restored is then given up, like it is on a drag.
    var intent = 0
    var members: [String] = []
    /// Called once a user-initiated scroll (finger drag, including its subsequent deceleration)
    /// moves at least 60 pt away from where the drag began, so navigation anchors reset cleanly.
    var onUserScrollAway: (() -> Void)?

    func makeCoordinator() -> Coordinator { Coordinator(id: id, store: store, intent: intent) }
    func makeUIView(context: Context) -> RequestScrollAttachment {
        let view = RequestScrollAttachment(frame: .zero)
        view.changed = { [weak coordinator = context.coordinator] view in coordinator?.attach(view) }
        // A change in the cards' layout is answered in the layout pass that made it. A later pass would put one
        // frame of it on screen before the reader's position is back.
        view.laidOut = { [weak coordinator = context.coordinator] in coordinator?.update() }
        return view
    }
    func updateUIView(_ view: RequestScrollAttachment, context: Context) {
        commands?.coordinator = context.coordinator
        context.coordinator.members = members
        context.coordinator.pendingWebIDs = pendingWebIDs
        context.coordinator.onUserScrollAway = onUserScrollAway
        context.coordinator.setIntent(intent)
        context.coordinator.setReady(ready)
        context.coordinator.attach(view)
    }
    static func dismantleUIView(_ view: RequestScrollAttachment, coordinator: Coordinator) {
        view.changed = nil
        coordinator.detach()
    }

    @MainActor
    final class Coordinator {
        let id: String
        let store: AppStore
        private weak var scroll: UIScrollView?
        private var observations: [NSKeyValueObservation] = []
        private var restoring: RequestReadTarget?
        private var lastLayout: RequestReadLayout?
        private var ready = false
        private var readyAt = 0.0
        private let barsSettledAt = CACurrentMediaTime() + 0.15
        private var expectedOffset: CGFloat?
        private var restoredSize = CGSize.zero
        private var queued = false
        private var intent: Int
        private var todoToCenter: String?
        private var dragOriginY: CGFloat?
        private var previousOffsetY: CGFloat?
        private var programmaticScrollDepth = 0
        var members: [String] = []
        var pendingWebIDs: Set<String> = []
        var onUserScrollAway: (() -> Void)?

        init(id: String, store: AppStore, intent: Int) {
            self.id = id
            self.store = store
            self.intent = intent
            restoring = store.requestReadPosition(for: id).map(RequestReadTarget.marker)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.16) { [weak self] in self?.update() }
        }

        func centerTodo(_ key: String) {
            relinquish()
            todoToCenter = key
            enqueue()
        }

        func relinquish() {
            todoToCenter = nil
            restoring = nil
            lastLayout = nil
            expectedOffset = nil
        }

        func cancelUserDragTracking() {
            dragOriginY = nil
        }

        func setIntent(_ value: Int) {
            guard intent != value else { return }
            intent = value
            relinquish()
        }

        func setReady(_ value: Bool) {
            guard ready != value else { return }
            ready = value
            readyAt = CACurrentMediaTime() + 0.15
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.16) { [weak self] in self?.update() }
        }

        func attach(_ view: UIView) {
            var ancestor = view.superview
            while let parent = ancestor, !(parent is UIScrollView) { ancestor = parent.superview }
            guard let found = ancestor as? UIScrollView else { return }
            if scroll !== found {
                detach()
                scroll = found
                // Both properties are main-thread UIKit values; delivery is coalesced onto the actor.
                observations.append(found.observe(\.contentOffset) { [weak self] _, _ in
                    Task { @MainActor in self?.enqueue() }
                })
                observations.append(found.observe(\.contentSize) { [weak self] _, _ in
                    Task { @MainActor in self?.enqueue() }
                })
            }
            enqueue()
        }

        func detach() {
            observations.removeAll()
            scroll = nil
        }

        fileprivate func enqueue() {
            guard !queued else { return }
            queued = true
            DispatchQueue.main.async { [weak self] in
                self?.queued = false
                self?.update()
            }
        }

        private func anchors(in scroll: UIScrollView) -> [RequestReadLayout.Marker] {
            var result: [RequestReadLayout.Marker] = []
            func visit(_ view: UIView) {
                if let marker = view as? RequestReadingAnchorView {
                    let frame = marker.convert(marker.bounds, to: scroll)
                    result.append(.init(owner: marker.anchor.owner, name: marker.name, top: frame.minY, bottom: frame.maxY))
                }
                for child in view.subviews { visit(child) }
            }
            visit(scroll)
            return result
        }

        /// A named ScrollViewReader destination can keep following the question after history takes over.
        /// Move the page's own scroll view to the target question frame (top-aligned with breathing room,
        /// or bottom-aligned when revealing the foot of a tall last question).
        func go(to target: QuestionNavigator.Target, owner: String) {
            dragOriginY = nil
            let name = QuestionRequestCard.cardID(target.question)
            guard let scroll, let mark = anchors(in: scroll).first(where: { $0.owner == owner && $0.name == name }) else { return }
            let inset = scroll.adjustedContentInset
            let minY = -inset.top
            let maxY = max(minY, scroll.contentSize.height - scroll.bounds.height + inset.bottom)
            let edge = target.anchor == .bottom
                ? mark.bottom - scroll.bounds.height + inset.bottom
                : mark.top - inset.top - QuestionNavigator.topPadding
            let y = max(minY, min(maxY, edge))
            programmaticScrollDepth += 1
            UIView.animate(
                withDuration: 0.35,
                delay: 0,
                options: [.curveEaseInOut, .beginFromCurrentState, .allowUserInteraction],
                animations: {
                    scroll.contentOffset = CGPoint(x: scroll.contentOffset.x, y: y)
                },
                completion: { [weak self] _ in
                    Task { @MainActor in
                        guard let self else { return }
                        self.programmaticScrollDepth = max(0, self.programmaticScrollDepth - 1)
                    }
                }
            )
        }

        /// Smoothly reveals an unseen note card above the viewport (or `request-top` when it is
        /// the first card so `RequestHeader` stays cleanly framed without jumping into history).
        func revealNote(_ noteID: String, isFirstCard: Bool, animated: Bool) {
            relinquish()
            dragOriginY = nil
            guard let scroll else { return }
            let marks = anchors(in: scroll)
            let inset = scroll.adjustedContentInset
            let minY = -inset.top
            let maxY = max(minY, scroll.contentSize.height - scroll.bounds.height + inset.bottom)
            let targetContentY: CGFloat
            if isFirstCard,
               let requestTop = marks.first(where: { $0.name == "request-top" }),
               let mark = marks.first(where: { $0.isCard && $0.owner == noteID }) {
                let visibleHeight = max(0, scroll.bounds.height - inset.top - inset.bottom)
                let cardHeight = mark.bottom - mark.top
                let required = min(cardHeight * RequestReadLayout.noteVisibilityFraction,
                                   min(RequestReadLayout.noteVisibilityThreshold, visibleHeight * 0.5))
                let overlapFromRequestTop = min(mark.bottom, requestTop.top + visibleHeight) - max(mark.top, requestTop.top)
                targetContentY = overlapFromRequestTop >= required
                    ? requestTop.top - inset.top
                    : mark.top - inset.top - QuestionNavigator.topPadding
            } else if let mark = marks.first(where: { $0.isCard && $0.owner == noteID }) {
                targetContentY = mark.top - inset.top - QuestionNavigator.topPadding
            } else {
                return
            }
            let y = max(minY, min(maxY, targetContentY))
            guard animated else {
                scroll.setContentOffset(CGPoint(x: scroll.contentOffset.x, y: y), animated: false)
                enqueue()
                return
            }
            programmaticScrollDepth += 1
            UIView.animate(
                withDuration: 0.35,
                delay: 0,
                options: [.curveEaseInOut, .beginFromCurrentState, .allowUserInteraction],
                animations: {
                    scroll.contentOffset = CGPoint(x: scroll.contentOffset.x, y: y)
                },
                completion: { [weak self] _ in
                    Task { @MainActor in
                        guard let self else { return }
                        self.programmaticScrollDepth = max(0, self.programmaticScrollDepth - 1)
                        self.enqueue()
                    }
                }
            )
        }

        private func todoFrame(_ key: String, in view: UIView, scroll: UIScrollView) -> CGRect? {
            if let site = view as? RequestScrollAttachment, site.todo == key, !site.bounds.isEmpty {
                return site.convert(site.bounds, to: scroll)
            }
            for child in view.subviews {
                if let frame = todoFrame(key, in: child, scroll: scroll) { return frame }
            }
            return nil
        }

        fileprivate func update() {
            guard let scroll else { return }
            let offsetY = scroll.contentOffset.y
            let topY = -scroll.adjustedContentInset.top
            let dragging = scroll.isTracking || scroll.isDragging || scroll.isDecelerating
            if dragging { relinquish() }
            // Only genuine user pan (never taps where `isTracking` alone is true, nor programmatic
            // `UIView.animate` scrolls) starts tracking drag distance; keep it across deceleration
            // so a quick flick still resets the navigation anchor once it moves >= 36 pt.
            if scroll.isDragging {
                if dragOriginY == nil { dragOriginY = offsetY }
            }
            if let origin = dragOriginY, abs(offsetY - origin) >= 36 {
                onUserScrollAway?()
                dragOriginY = offsetY
            }
            if !scroll.isDragging && !scroll.isDecelerating {
                dragOriginY = nil
                // Status-bar tap scroll-to-top moves to the very top without setting `isDragging`.
                if programmaticScrollDepth == 0,
                   let prev = previousOffsetY,
                   prev > topY + 60,
                   offsetY <= topY + 4 {
                    onUserScrollAway?()
                }
            }
            previousOffsetY = offsetY
            guard store.inboxPath.last == id else { return }
            if let key = todoToCenter, let frame = todoFrame(key, in: scroll, scroll: scroll) {
                todoToCenter = nil
                let inset = scroll.adjustedContentInset
                let center = frame.midY - (scroll.bounds.height + inset.top - inset.bottom) / 2
                let y = max(-inset.top, min(scroll.contentSize.height - scroll.bounds.height + inset.bottom, center))
                UIView.animate(withDuration: 0.3, delay: 0, options: [.curveEaseInOut, .beginFromCurrentState, .allowUserInteraction]) {
                    scroll.contentOffset = CGPoint(x: scroll.contentOffset.x, y: y)
                }
                return
            }
            let marks = anchors(in: scroll)
            let laidOut = marks.filter { $0.isCard && $0.bottom > $0.top }.map(\.name)
            // SwiftUI may publish membership before it has placed the new marker or taken the old one away.
            guard Set(laidOut) == Set(members), let requestTop = marks.first(where: { $0.name == "request-top" }) else { return }
            let inset = scroll.adjustedContentInset
            func layout() -> RequestReadLayout {
                let top = scroll.contentOffset.y + inset.top
                return RequestReadLayout(members: members, markers: marks, requestTop: requestTop.top, top: top,
                                         bottom: scroll.contentOffset.y + scroll.bounds.height - inset.bottom)
            }
            let sceneVisible = scroll.window != nil && PageEditing.isVisible
                && scroll.window?.rootViewController?.presentedViewController == nil
            // A position saved for this page waits until its bodies have settled. Once the page has been measured, a
            // change in it is answered at once: the reader's passage must not move while a body loads.
            guard (ready && CACurrentMediaTime() >= readyAt) || lastLayout != nil else {
                // Even while a trailing web body (e.g. Q) is still loading, already-settled notes above it
                // can register visibility once initial bar sizing settles, provided no restore is pending.
                if restoring == nil {
                    let canMarkPrefix = sceneVisible && CACurrentMediaTime() >= barsSettledAt
                    store.updateVisitNoteVisibility(for: id, layout: layout(), canMarkSeen: canMarkPrefix, pendingWebIDs: pendingWebIDs)
                }
                return
            }
            let current = layout()
            if let expectedOffset, restoredSize == scroll.contentSize, abs(scroll.contentOffset.y - expectedOffset) > 2 {
                // Accessibility scrolling and UIKit moves after an applied restore take ownership too.
                relinquish()
            }
            if let correction = lastLayout?.correction(to: current) { restoring = correction }
            if let restoring {
                let maximum = max(0, scroll.contentSize.height - scroll.bounds.height + inset.top + inset.bottom)
                guard let top = restoring.top(in: current, maximum: maximum) else { return }
                let target = top - inset.top
                expectedOffset = target
                restoredSize = scroll.contentSize
                if abs(scroll.contentOffset.y - target) > 0.5 {
                    scroll.setContentOffset(CGPoint(x: scroll.contentOffset.x, y: target), animated: false)
                }
            }
            let measured = layout()
            lastLayout = measured
            store.saveRequestReadPosition(measured.position, for: id)
            let settledEnough = CACurrentMediaTime() >= barsSettledAt && (ready ? CACurrentMediaTime() >= readyAt : true)
            store.updateVisitNoteVisibility(
                for: id, layout: measured, canMarkSeen: sceneVisible && settledEnough, pendingWebIDs: pendingWebIDs
            )
        }
    }
}

/// A project write reveals its newly placed row. This destination is outside the reading-marker inventory.
struct TodoScrollTarget: UIViewRepresentable {
    let key: String
    func makeUIView(context: Context) -> RequestScrollAttachment { RequestScrollAttachment(frame: .zero) }
    func updateUIView(_ view: RequestScrollAttachment, context: Context) {
        view.todo = key
        let commands = context.environment.requestScrollCommands
        view.changed = { [weak commands] _ in commands?.coordinator?.enqueue() }
    }
    func sizeThatFits(_ proposal: ProposedViewSize, uiView: RequestScrollAttachment, context: Context) -> CGSize? {
        proposal.replacingUnspecifiedDimensions(by: .zero)
    }
}

final class RequestScrollAttachment: UIView {
    var todo: String?
    var changed: ((UIView) -> Void)?
    /// Runs inside the layout pass that resized this view, before that pass is committed.
    var laidOut: (() -> Void)?
    override init(frame: CGRect) { super.init(frame: frame); isUserInteractionEnabled = false }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override func didMoveToWindow() { super.didMoveToWindow(); changed?(self) }
    override func layoutSubviews() { super.layoutSubviews(); changed?(self); laidOut?() }
}

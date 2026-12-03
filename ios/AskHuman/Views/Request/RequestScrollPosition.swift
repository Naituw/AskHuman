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

    func userMoved() {
        coordinator?.relinquish()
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
    /// Changes whenever the person asks for something that moves the page by itself (the session history from
    /// the menu): a position still waiting to be restored is then given up, like it is on a drag.
    var intent = 0
    var members: [String] = []

    func makeCoordinator() -> Coordinator { Coordinator(id: id, store: store, intent: intent) }
    func makeUIView(context: Context) -> RequestScrollAttachment {
        let view = RequestScrollAttachment(frame: .zero)
        view.changed = { [weak coordinator = context.coordinator] view in coordinator?.attach(view) }
        return view
    }
    func updateUIView(_ view: RequestScrollAttachment, context: Context) {
        commands?.coordinator = context.coordinator
        context.coordinator.members = members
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
        private var expectedOffset: CGFloat?
        private var restoredSize = CGSize.zero
        private var queued = false
        private var intent: Int
        var members: [String] = []

        init(id: String, store: AppStore, intent: Int) {
            self.id = id
            self.store = store
            self.intent = intent
            restoring = store.requestReadPosition(for: id).map(RequestReadTarget.marker)
        }

        func relinquish() {
            restoring = nil
            lastLayout = nil
            expectedOffset = nil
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
        /// Move the page's own scroll view to the same padded sub-question frame that Next measures.
        func go(to target: QuestionNavigator.Target, owner: String) {
            let name = QuestionRequestCard.cardID(target.question)
            guard let scroll, let mark = anchors(in: scroll).first(where: { $0.owner == owner && $0.name == name }) else { return }
            let inset = scroll.adjustedContentInset
            let edge = target.anchor == .bottom ? mark.bottom - scroll.bounds.height + inset.bottom : mark.top - inset.top
            let y = max(-inset.top, min(scroll.contentSize.height - scroll.bounds.height + inset.bottom, edge))
            UIView.animate(withDuration: 0.4, delay: 0, options: [.curveEaseInOut, .beginFromCurrentState, .allowUserInteraction]) {
                scroll.contentOffset = CGPoint(x: scroll.contentOffset.x, y: y)
            }
        }

        private func update() {
            guard let scroll, store.inboxPath.last == id else { return }
            let dragging = scroll.isTracking || scroll.isDragging || scroll.isDecelerating
            if dragging { relinquish() }
            guard ready, CACurrentMediaTime() >= readyAt else { return }
            let marks = anchors(in: scroll)
            let laidOut = marks.filter { $0.isCard && $0.bottom > $0.top }.map(\.name)
            // SwiftUI may publish membership before placing the new marker or while the outgoing card is fading.
            guard Set(laidOut) == Set(members), let requestTop = marks.first(where: { $0.name == "request-top" }) else { return }
            let inset = scroll.adjustedContentInset
            func layout() -> RequestReadLayout {
                let top = scroll.contentOffset.y + inset.top
                return RequestReadLayout(members: members, markers: marks, requestTop: requestTop.top, top: top,
                                         bottom: scroll.contentOffset.y + scroll.bounds.height - inset.bottom)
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
        }
    }
}

final class RequestScrollAttachment: UIView {
    var changed: ((UIView) -> Void)?
    override init(frame: CGRect) { super.init(frame: frame); isUserInteractionEnabled = false }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override func didMoveToWindow() { super.didMoveToWindow(); changed?(self) }
    override func layoutSubviews() { super.layoutSubviews(); changed?(self) }
}

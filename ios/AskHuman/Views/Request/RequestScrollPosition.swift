import SwiftUI
import UIKit
import AHCore

/// Public UIKit geometry markers; no scroll delegate is replaced and no editor is focused.
struct RequestReadingAnchor: UIViewRepresentable {
    let name: String
    func makeUIView(context: Context) -> RequestReadingAnchorView { RequestReadingAnchorView(name: name) }
    func updateUIView(_ view: RequestReadingAnchorView, context: Context) { view.name = name }
}

final class RequestReadingAnchorView: UIView {
    var name: String
    init(name: String) { self.name = name; super.init(frame: .zero); isUserInteractionEnabled = false }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
}

struct RequestScrollPosition: UIViewRepresentable {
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
        context.coordinator.setMembers(members)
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
        private var restoring: RequestReadPosition?
        private var ready = false
        private var readyAt = 0.0
        private var expectedOffset: CGFloat?
        private var restoredSize = CGSize.zero
        private var queued = false
        private var intent: Int
        private var members: [String] = []

        init(id: String, store: AppStore, intent: Int) {
            self.id = id
            self.store = store
            self.intent = intent
            restoring = store.requestReadPosition(for: id)
        }

        /// When a card above the reader disappears, preserve the visible card and its distance
        /// from the top using the same geometry as a return visit. Appending below needs no scroll.
        func setMembers(_ next: [String]) {
            guard next != members else { return }
            let previous = members
            members = next
            guard let position = store.requestReadPosition(for: id),
                  let old = previous.firstIndex(of: position.anchor), let new = next.firstIndex(of: position.anchor),
                  previous[..<old] != next[..<new] || (previous.count == 1) != (next.count == 1)
            else { return }
            restoring = position
            expectedOffset = nil
        }

        func setIntent(_ value: Int) {
            guard intent != value else { return }
            intent = value
            restoring = nil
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

        private func enqueue() {
            guard !queued else { return }
            queued = true
            DispatchQueue.main.async { [weak self] in
                self?.queued = false
                self?.update()
            }
        }

        private func anchors(in view: UIView) -> [(String, CGFloat)] {
            guard let scroll else { return [] }
            var result: [(String, CGFloat)] = []
            func visit(_ view: UIView) {
                if let anchor = view as? RequestReadingAnchorView {
                    result.append((anchor.name, anchor.convert(CGPoint.zero, to: scroll).y))
                }
                for child in view.subviews { visit(child) }
            }
            visit(view)
            return result
        }

        private func update() {
            guard let scroll, store.inboxPath.last == id else { return }
            if scroll.isTracking || scroll.isDragging || scroll.isDecelerating { restoring = nil }
            guard ready, CACurrentMediaTime() >= readyAt else { return }
            let topInset = scroll.adjustedContentInset.top
            let marks = anchors(in: scroll)
            if scroll.isTracking || scroll.isDragging || scroll.isDecelerating {
                restoring = nil
            } else if let expectedOffset, restoredSize == scroll.contentSize,
                      abs(scroll.contentOffset.y - expectedOffset) > 2 {
                // A question jump, accessibility scroll, or editor reveal is a new reading intention.
                restoring = nil
            }
            if let position = restoring {
                let top = marks.first(where: { $0.0 == position.anchor }).map { $0.1 + CGFloat(position.distance) } ?? CGFloat(position.fallback)
                let minimum = -topInset
                let maximum = max(minimum, scroll.contentSize.height - scroll.bounds.height + scroll.adjustedContentInset.bottom)
                let target = min(maximum, max(minimum, top - topInset))
                expectedOffset = target
                restoredSize = scroll.contentSize
                if abs(scroll.contentOffset.y - target) > 0.5 {
                    scroll.setContentOffset(CGPoint(x: scroll.contentOffset.x, y: target), animated: false)
                }
            }
            let top = scroll.contentOffset.y + topInset
            if let anchor = marks.filter({ $0.1 <= top + 1 }).max(by: { $0.1 < $1.1 }) {
                store.saveRequestReadPosition(.init(anchor: anchor.0, distance: Double(top - anchor.1), fallback: Double(top)), for: id)
            } else if marks.contains(where: { $0.0 == "request-top" }) {
                // Above the request: the earlier exchanges of the session are in view. They are not kept, so the way
                // back to this page is to the top of the request, not to an offset that points into whatever is there.
                store.saveRequestReadPosition(.init(anchor: "request-top", distance: 0, fallback: 0), for: id)
            } else {
                store.saveRequestReadPosition(.init(anchor: "request-top", distance: Double(top), fallback: Double(top)), for: id)
            }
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

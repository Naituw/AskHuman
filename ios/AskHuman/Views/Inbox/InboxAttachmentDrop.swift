import SwiftUI
import UIKit
import AHCore
import AHProtocol

/// Shared by the independently hosted tabs. A single drag can outlive its sheet, tab and
/// navigation stack. UIKit continues to own scrolling and the text editor owns its own drops.
@MainActor
@Observable
final class InboxAttachmentDrop: NSObject, UIDropInteractionDelegate {
    private(set) var revealSidebar = false
    private(set) var highlighted: String?
    private(set) var rowWaitStarted: Date?

    fileprivate weak var store: AppStore?
    fileprivate var columns = false
    fileprivate let markers = NSHashTable<InboxDropTarget.Marker>.weakObjects()
    private var drag = InboxAttachmentDrag()
    private var wait: Task<Void, Never>?
    private weak var activeCard: DropHighlightState? {
        didSet {
            guard activeCard !== oldValue else { return }
            oldValue?.setTargeted(false, zone: "inbox")
            activeCard?.setTargeted(true, zone: "inbox")
        }
    }

    private func origin(_ session: UIDropSession) -> AttachmentDrag.Origin? {
        guard let provider = session.localDragSession?.items.first?.itemProvider else { return nil }
        return AttachmentDrag.origin(of: provider)
    }

    func dropInteraction(_ interaction: UIDropInteraction, canHandle session: UIDropSession) -> Bool {
        origin(session) != nil
    }

    private enum Hit {
        case edge
        case row(RequestPageRow, InboxItem, canOpen: Bool)
        case card(AttachmentIntake, DropHighlightState)
        case none

        var target: InboxAttachmentDrag.Target? {
            switch self {
            case .edge: .list
            case .row(let row, _, true): .row(row.id)
            default: nil
            }
        }
    }

    private func hit(_ point: CGPoint, in view: UIView, from origin: AttachmentDrag.Origin) -> Hit {
        guard let store, store.tab == .inbox || store.tab == .history, let window = view.window,
              window.safeAreaLayoutGuide.layoutFrame.contains(point) else { return .none }
        let edge = point.x < window.safeAreaInsets.left + InboxAttachmentDrag.edgeWidth
        if origin.dismissGallery != nil || store.tab == .history { return edge ? .edge : .none }

        for marker in markers.allObjects where marker.window === window {
            switch marker.role {
            case .row(let row) where marker.interaction.view === view:
                guard let scroll = marker.scroll, view.bounds.contains(view.convert(point, from: window)),
                      let destination = store.attachmentDestination(in: row, from: origin.requestID) else { return .none }
                let selected = row.members.contains { $0.id == store.inboxPath.last || store.noteVisit?.contains($0.id) == true }
                let visible = scroll.bounds.inset(by: scroll.adjustedContentInset)
                let y = scroll.convert(point, from: window).y
                guard y >= visible.minY, y < visible.maxY else { return .none }
                let scrolling = InboxAttachmentDrag.isScrolling(y: y, visible: visible, height: scroll.contentSize.height)
                return .row(row, destination, canOpen: !scrolling && (!selected || revealSidebar))
            case .card(let intake, let highlight) where marker.scroll === view && !edge:
                guard marker.bounds.contains(marker.convert(point, from: window)) else { continue }
                guard intake.requestID != origin.requestID, intake.canAcceptDrop else { return .none }
                return .card(intake, highlight)
            default: continue
            }
        }
        return edge && !store.inboxPath.isEmpty && !revealSidebar ? .edge : .none
    }

    func dropInteraction(_ interaction: UIDropInteraction, sessionDidUpdate session: UIDropSession) -> UIDropProposal {
        guard let view = interaction.view, let window = view.window, let origin = origin(session) else {
            clearAim()
            return UIDropProposal(operation: .cancel)
        }
        let point = session.location(in: window)
        let hit = hit(point, in: view, from: origin)
        if case .row(let row, _, _) = hit { highlighted = row.id } else { highlighted = nil }
        if case .card(_, let highlight) = hit { activeCard = highlight } else { activeCard = nil }

        if drag.aim(at: hit.target, point: point) {
            wait?.cancel()
            rowWaitStarted = nil
            if let target = drag.waiting {
                if case .row = target { rowWaitStarted = .now }
                wait = Task { [weak self, weak view] in
                    do { try await Task.sleep(for: .milliseconds(target.milliseconds)) } catch { return }
                    guard !Task.isCancelled, let self else { return }
                    guard let view, let window = view.window else { self.clearAim(); return }
                    self.open(target, at: session.location(in: window), in: view, from: origin)
                }
            }
        }
        return UIDropProposal(operation: highlighted != nil || activeCard != nil ? .copy : .cancel)
    }

    private func open(_ target: InboxAttachmentDrag.Target, at point: CGPoint, in view: UIView, from origin: AttachmentDrag.Origin) {
        // Scrolling can move a different row under the same finger during the wait.
        let current = hit(point, in: view, from: origin).target
        let open = drag.finishWait(for: target, hit: current, at: point)
        clearAim()
        guard let store, open else { return }
        switch target {
        case .list:
            origin.dismissGallery?()
            origin.dismissGallery = nil
            if !columns || store.tab == .history { store.inboxPath = [] }
            store.tab = .inbox
            revealSidebar = columns
        case .row(let id):
            store.openFromList(id)
            revealSidebar = false
        }
    }

    func dropInteraction(_ interaction: UIDropInteraction, performDrop session: UIDropSession) {
        guard let view = interaction.view, let window = view.window, let store, let origin = origin(session) else { return }
        let intake: AttachmentIntake
        switch hit(session.location(in: window), in: view, from: origin) {
        case .row(let row, let item, _):
            guard let composer = store.composer(for: item) else { return }
            store.openFromList(row.id)
            revealSidebar = false
            intake = .reply(composer, question: 0, enabled: { true }) {
                if item.view?.ask?.isNote == true { store.openNoteSlot(item.id) }
            }
        case .card(let card, _): intake = card
        default: return
        }
        clearAim()
        intake.importItemProviders(session.items.map(\.itemProvider), source: .drop,
                                   limitReachedMessage: BackendError.invalid("At most \(Wire.maxReplyAttachments) attachments per reply.").userMessage)
    }

    func dropInteraction(_ interaction: UIDropInteraction, sessionDidExit session: UIDropSession) {
        clearAim()
    }

    func dropInteraction(_ interaction: UIDropInteraction, sessionDidEnd session: UIDropSession) {
        reset()
    }

    func reset() {
        clearAim()
        drag = InboxAttachmentDrag()
        revealSidebar = false
    }

    private func clearAim() {
        wait?.cancel()
        wait = nil
        highlighted = nil
        rowWaitStarted = nil
        activeCard = nil
        drag.cancelWait()
    }
}

/// UIKit routes drag updates to the innermost interaction. Install on each native scroll
/// view and list cell, with the window as the fallback outside the viewer. A page's scroll
/// interaction covers its SwiftUI card surfaces, so keep their bounds and intakes with it.
struct InboxDropTarget: UIViewRepresentable {
    enum Role {
        case window, page
        case row(RequestPageRow)
        case card(AttachmentIntake, DropHighlightState)
    }

    let role: Role
    @Environment(InboxAttachmentDrop.self) private var drop
    @Environment(AppStore.self) private var store
    @Environment(\.horizontalSizeClass) private var sizeClass
    @Environment(\.dynamicTypeSize) private var typeSize

    init(_ role: Role) { self.role = role }

    func makeUIView(context: Context) -> Marker {
        let marker = Marker(role: role, drop: drop)
        if case .row = role { drop.markers.add(marker) }
        if case .card = role { drop.markers.add(marker) }
        return marker
    }

    func updateUIView(_ view: Marker, context: Context) {
        view.role = role
        if case .window = role {
            drop.store = store
            drop.columns = Columns.applies(sizeClass: sizeClass, typeSize: typeSize)
        }
    }

    final class Marker: UIView {
        let interaction: UIDropInteraction
        var role: Role
        weak var scroll: UIScrollView?

        init(role: Role, drop: InboxAttachmentDrop) {
            self.role = role
            interaction = UIDropInteraction(delegate: drop)
            super.init(frame: .zero)
            isUserInteractionEnabled = false
        }

        required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            interaction.view?.removeInteraction(interaction)
            guard let window else { return }
            if case .window = role {
                window.addInteraction(interaction)
                return
            }
            var ancestor = superview
            while let view = ancestor {
                if case .row = role, view is UICollectionViewCell || view is UITableViewCell {
                    view.addInteraction(interaction)
                }
                if let scroll = view as? UIScrollView {
                    self.scroll = scroll
                    if case .page = role { scroll.addInteraction(interaction) }
                    return
                }
                ancestor = view.superview
            }
        }
    }
}

struct InboxDropFeedback: View {
    let id: String
    @Environment(InboxAttachmentDrop.self) private var drop

    var body: some View {
        if drop.highlighted == id {
            AttachmentDropHighlight(active: true)
                .overlay(alignment: .bottom) {
                    if let start = drop.rowWaitStarted {
                        TimelineView(.animation) { frame in
                            let duration = Double(InboxAttachmentDrag.Target.row(id).milliseconds) / 1000
                            let fraction = min(1, frame.date.timeIntervalSince(start) / duration)
                            Capsule().fill(.tint).frame(height: 3)
                                .scaleEffect(x: fraction, anchor: .leading)
                                .padding(.horizontal, 12)
                        }
                    }
                }
                .allowsHitTesting(false)
        }
    }
}

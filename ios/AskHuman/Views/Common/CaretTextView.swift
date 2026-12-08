import SwiftUI
import UIKit
import UniformTypeIdentifiers
import AHCore

/// An inline, growing editor that reveals the insertion point and optional related controls.
/// The native text view retains its selection and marked text across SwiftUI updates.
@MainActor
struct CaretTextView: UIViewRepresentable {
    let placeholder: String
    @Binding var text: String
    @Environment(\.requestScrollCommands) private var requestScrollCommands
    var focused: Binding<Bool>
    let lines: ClosedRange<Int>
    let identifier: String
    var revealTarget: InputRevealTarget?
    var groupedReply = false
    var markedReply: Binding<Bool>?
    var onEditingChange: ((EditSnapshot) -> Void)?
    var attachmentBridge: CaretAttachmentBridge?

    struct EditSnapshot {
        let text: String
        let selection: NSRange
        let hasMarkedText: Bool
        let replace: @MainActor (NSRange, String) -> Bool
    }

    @Environment(\.isEnabled) private var enabled
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.launchOptions) private var launch

    func makeUIView(context: Context) -> InlineTextView {
        let view = InlineTextView()
        view.delegate = context.coordinator
        configure(view, coordinator: context.coordinator)
        return view
    }

    func updateUIView(_ view: InlineTextView, context: Context) {
        context.coordinator.parent = self
        configure(view, coordinator: context.coordinator)
        // Reassigning text during composition cancels the input method's marked range.
        if !context.coordinator.isPublishingText, view.text != text, view.markedTextRange == nil {
            view.text = text
            view.invalidateIntrinsicContentSize()
        }
        view.updatePlaceholder()
        view.focusOnAttach = groupedReply ? { [weak coordinator = context.coordinator] editor in
            coordinator?.synchronizeFocus(in: editor, enabled: editor.isEditable)
        } : nil
        context.coordinator.synchronizeFocus(in: view, enabled: enabled)
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: InlineTextView, context: Context) -> CGSize? {
        guard let width = proposal.width, width > 0 else { return nil }
        return CGSize(width: width, height: uiView.height(for: width))
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    private func configure(_ view: InlineTextView, coordinator: Coordinator) {
        _ = typeSize
        let font = UIFont.preferredFont(forTextStyle: .body, compatibleWith: view.traitCollection)
        if view.font != font { view.font = font }
        view.textColor = enabled ? .label : .secondaryLabel
        view.setEditable(enabled)
        view.lineRange = lines
        view.scrollCommands = requestScrollCommands
        view.revealTarget = revealTarget
        view.attachmentBridge = attachmentBridge
        let dropDelegate: (any UITextDropDelegate)? = attachmentBridge != nil ? coordinator : nil
        if view.textDropDelegate !== dropDelegate {
            view.textDropDelegate = dropDelegate
        }
        view.setAttachmentDropDelegate(attachmentBridge != nil ? coordinator : nil)
        view.placeholder.text = placeholder
        view.placeholder.font = view.font
        view.accessibilityIdentifier = identifier
        view.accessibilityLabel = placeholder
        #if DEBUG
        view.diagnostics = launch.mock && launch.inputCaretDiagnostics
        #endif
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate, UITextDropDelegate, UIDropInteractionDelegate {
        var parent: CaretTextView
        /// True while the native text is being written to the binding. Observation can render synchronously from `willSet`,
        /// while the model still holds the previous edit; that render must not write the stale text back into the editor.
        private(set) var isPublishingText = false
        private var isReplacingText = false
        private var focusUpdateQueued = false
        private var focusEnabled = true
        init(_ parent: CaretTextView) { self.parent = parent }

        private func publishText(of textView: UITextView) {
            isPublishingText = true
            parent.text = textView.text
            isPublishingText = false
        }

        func synchronizeFocus(in view: InlineTextView, enabled: Bool) {
            focusEnabled = enabled
            if parent.groupedReply && view.window == nil { return }
            guard parent.focused.wrappedValue != view.isFirstResponder, !focusUpdateQueued else { return }
            focusUpdateQueued = true
            // Either responder transition can ask SwiftUI for focus values and reenter its view graph.
            // Apply it after this update, reading the latest binding so an old request cannot steal focus.
            DispatchQueue.main.async { [weak self, weak view] in
                guard let self else { return }
                focusUpdateQueued = false
                guard let view else { return }
                if parent.focused.wrappedValue {
                    if focusEnabled, view.isEditable, view.window != nil, !view.isFirstResponder {
                        if parent.groupedReply {
                            view.selectedTextRange = view.textRange(from: view.endOfDocument, to: view.endOfDocument)
                        }
                        view.becomeFirstResponder()
                    }
                } else if view.isFirstResponder {
                    view.resignFirstResponder()
                }
            }
        }

        func textViewDidBeginEditing(_ textView: UITextView) {
            if !parent.focused.wrappedValue { parent.focused.wrappedValue = true }
            (textView as? InlineTextView)?.requestReveal(resuming: true)
            reportEditing(in: textView)
        }

        func textViewDidEndEditing(_ textView: UITextView) {
            if let mark = parent.markedReply {
                publishText(of: textView)
                mark.wrappedValue = false
            }
            if parent.focused.wrappedValue { parent.focused.wrappedValue = false }
            (textView as? InlineTextView)?.removeDiagnostics()
        }

        func textViewDidChange(_ textView: UITextView) {
            guard !isReplacingText else { return }
            publishText(of: textView)
            textView.invalidateIntrinsicContentSize()
            (textView as? InlineTextView)?.updatePlaceholder()
            parent.markedReply?.wrappedValue = textView.markedTextRange != nil
            (textView as? InlineTextView)?.requestReveal(resuming: true)
            reportEditing(in: textView)
        }

        func textViewDidChangeSelection(_ textView: UITextView) {
            guard !isReplacingText else { return }
            parent.markedReply?.wrappedValue = textView.markedTextRange != nil
            (textView as? InlineTextView)?.requestReveal(resuming: true)
            reportEditing(in: textView)
        }

        private func reportEditing(in view: UITextView) {
            guard let report = parent.onEditingChange, view.isFirstResponder else { return }
            let text = view.text ?? ""
            let selection = view.selectedRange
            report(EditSnapshot(text: text, selection: selection, hasMarkedText: view.markedTextRange != nil) {
                [weak self, weak view] range, replacement in
                guard let self, let view, view.isFirstResponder, view.isEditable,
                      view.text == text, view.selectedRange == selection else { return false }
                return replace(range, with: replacement, in: view)
            })
        }

        private func replace(_ range: NSRange, with replacement: String, in view: UITextView) -> Bool {
            let count = view.text.utf16.count
            guard view.markedTextRange == nil,
                  range.location >= 0, range.location <= count,
                  range.length >= 0, range.length <= count - range.location,
                  let start = view.position(from: view.beginningOfDocument, offset: range.location),
                  let end = view.position(from: start, offset: range.length),
                  let nativeRange = view.textRange(from: start, to: end) else { return false }
            isReplacingText = true
            view.replace(nativeRange, withText: replacement)
            view.selectedRange = NSRange(location: range.location + replacement.utf16.count, length: 0)
            isReplacingText = false
            textViewDidChange(view)
            return true
        }

        // MARK: UITextDropDelegate

        func textDroppableView(_ textDroppableView: UIView & UITextDroppable, willBecomeEditableForDrop drop: any UITextDropRequest) -> UITextDropEditability {
            .no
        }

        func textDroppableView(_ textDroppableView: UIView & UITextDroppable, proposalForDrop drop: any UITextDropRequest) -> UITextDropProposal {
            guard let bridge = parent.attachmentBridge, bridge.isEnabled else {
                return drop.suggestedProposal
            }
            let providers = drop.dropSession.items.map(\.itemProvider)
            switch bridge.classifyDrop(providers) {
            case .attachments:
                if bridge.canAcceptDrop {
                    bridge.setEditorTargeted(true)
                    let proposal = UITextDropProposal(operation: .copy)
                    proposal.dropPerformer = .delegate
                    proposal.dropProgressMode = .custom
                    return proposal
                } else {
                    bridge.setEditorTargeted(false)
                    return UITextDropProposal(operation: .forbidden)
                }
            case .text, .none:
                bridge.setEditorTargeted(false)
                return drop.suggestedProposal
            }
        }

        func textDroppableView(_ textDroppableView: UIView & UITextDroppable, willPerformDrop drop: any UITextDropRequest) {
            guard let bridge = parent.attachmentBridge, bridge.isEnabled else { return }
            let providers = drop.dropSession.items.map(\.itemProvider)
            if case .attachments = bridge.classifyDrop(providers) {
                bridge.performDrop(providers)
            }
        }

        func textDroppableView(_ textDroppableView: UIView & UITextDroppable, dropSessionDidExit session: any UIDropSession) {
            parent.attachmentBridge?.setEditorTargeted(false)
        }

        func textDroppableView(_ textDroppableView: UIView & UITextDroppable, dropSessionDidEnd session: any UIDropSession) {
            parent.attachmentBridge?.setEditorTargeted(false)
        }

        // MARK: UIDropInteractionDelegate

        func dropInteraction(_ interaction: UIDropInteraction, canHandle session: any UIDropSession) -> Bool {
            guard let bridge = parent.attachmentBridge, bridge.isEnabled else { return false }
            let providers = session.items.map(\.itemProvider)
            if case .attachments = bridge.classifyDrop(providers) { return true }
            return false
        }

        func dropInteraction(_ interaction: UIDropInteraction, sessionDidEnter session: any UIDropSession) {
            guard let bridge = parent.attachmentBridge, bridge.canAcceptDrop else { return }
            bridge.setEditorTargeted(true)
        }

        func dropInteraction(_ interaction: UIDropInteraction, sessionDidUpdate session: any UIDropSession) -> UIDropProposal {
            guard let bridge = parent.attachmentBridge, bridge.isEnabled else {
                parent.attachmentBridge?.setEditorTargeted(false)
                return UIDropProposal(operation: .cancel)
            }
            guard bridge.canAcceptDrop else {
                bridge.setEditorTargeted(false)
                return UIDropProposal(operation: .forbidden)
            }
            bridge.setEditorTargeted(true)
            return UIDropProposal(operation: .copy)
        }

        func dropInteraction(_ interaction: UIDropInteraction, sessionDidExit session: any UIDropSession) {
            parent.attachmentBridge?.setEditorTargeted(false)
        }

        func dropInteraction(_ interaction: UIDropInteraction, sessionDidEnd session: any UIDropSession) {
            parent.attachmentBridge?.setEditorTargeted(false)
        }

        func dropInteraction(_ interaction: UIDropInteraction, performDrop session: any UIDropSession) {
            guard let bridge = parent.attachmentBridge, bridge.canAcceptDrop else { return }
            let providers = session.items.map(\.itemProvider)
            bridge.performDrop(providers)
        }
    }
}

/// A question owns its editor and attachment entry point; no other question can supply a scroll target.
@MainActor
final class InputRevealTarget {
    enum Part { case editor, attachment }
    weak var editor: UIView?
    weak var attachment: UIView?
    weak var textView: InlineTextView?
    private var lastFrames: [CGRect?] = []

    func frame(_ part: Part, in view: UIView) -> CGRect? {
        let anchor = part == .editor ? editor : attachment
        guard let anchor, let window = anchor.window, window === (view as? UIWindow ?? view.window), !anchor.bounds.isEmpty else { return nil }
        return anchor.convert(anchor.bounds, to: view)
    }

    func geometryChanged() {
        guard let textView, let page = textView.ancestorScrolls.first else { return }
        // Content coordinates stay unchanged during a deliberate scroll through earlier text.
        let frames = [frame(.editor, in: page), frame(.attachment, in: page)]
        guard frames != lastFrames else { return }
        lastFrames = frames
        textView.requestReveal()
    }
}

struct InputRevealAnchor: UIViewRepresentable {
    let target: InputRevealTarget?
    let part: InputRevealTarget.Part

    func makeUIView(context: Context) -> Anchor { Anchor() }
    func updateUIView(_ view: Anchor, context: Context) { view.bind(target, part: part) }
    // Background markers need the proposed size; a plain UIView has no useful intrinsic size.
    func sizeThatFits(_ proposal: ProposedViewSize, uiView: Anchor, context: Context) -> CGSize? {
        CGSize(width: proposal.width ?? 0, height: proposal.height ?? 0)
    }

    final class Anchor: UIView {
        private var target: InputRevealTarget?
        private var part = InputRevealTarget.Part.editor

        init() { super.init(frame: .zero); isUserInteractionEnabled = false }
        required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

        func bind(_ target: InputRevealTarget?, part: InputRevealTarget.Part) {
            if self.target !== target || self.part != part { detach() }
            self.target = target
            self.part = part
            attach()
        }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            if window == nil { detach() } else { attach() }
        }

        override func layoutSubviews() { super.layoutSubviews(); target?.geometryChanged() }

        private func attach() {
            guard window != nil else { return }
            if part == .editor { target?.editor = self } else { target?.attachment = self }
            target?.geometryChanged()
        }

        private func detach() {
            if target?.editor === self { target?.editor = nil }
            if target?.attachment === self { target?.attachment = nil }
            target?.geometryChanged()
        }
    }
}

@MainActor
final class InlineTextView: UITextView {
    var focusOnAttach: ((InlineTextView) -> Void)?
    weak var scrollCommands: RequestScrollCommands?
    var lineRange = 1...10
    var attachmentBridge: CaretAttachmentBridge? {
        didSet {
            let wantsAttachments = attachmentBridge?.isEnabled == true
            if wantsAttachments {
                if pasteConfiguration == nil {
                    pasteConfiguration = UIPasteConfiguration(acceptableTypeIdentifiers: [UTType.item.identifier])
                }
            } else if pasteConfiguration != nil {
                pasteConfiguration = nil
            }
        }
    }
    var revealTarget: InputRevealTarget? {
        didSet {
            guard oldValue !== revealTarget else { return }
            if oldValue?.textView === self { oldValue?.textView = nil }
            revealTarget?.textView = self
        }
    }
    let placeholder = UILabel()
    var diagnostics = false
    private var revealQueued = false
    private var lastSize = CGSize.zero
    private var lastContentSize = CGSize.zero
    private var keyboardFrame: CGRect?
    private var diagnosticLabel: UILabel?
    private var followsCaret = false
    /// Set while the keyboard is handed over from another input: the first scroll that brings this one into
    /// view slides, where a scroll after typing is a jump of a line.
    private var slidesIntoView = false
    private var observedPans: [UIPanGestureRecognizer] = []
    private let clearance: CGFloat = 12

    init() {
        super.init(frame: .zero, textContainer: nil)
        backgroundColor = .clear
        textContainerInset = .zero
        textContainer.lineFragmentPadding = 0
        contentInsetAdjustmentBehavior = .never
        adjustsFontForContentSizeCategory = true
        autocapitalizationType = .sentences
        setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        placeholder.textColor = .placeholderText
        placeholder.isUserInteractionEnabled = false
        placeholder.isAccessibilityElement = false
        addSubview(placeholder)
        NotificationCenter.default.addObserver(self, selector: #selector(keyboardChanged), name: UIResponder.keyboardWillChangeFrameNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(keyboardChanged), name: UIResponder.keyboardDidChangeFrameNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(keyboardHidden), name: UIResponder.keyboardDidHideNotification, object: nil)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(UIResponderStandardEditActions.paste(_:)),
           isEditable,
           let bridge = attachmentBridge,
           bridge.canAcceptPaste {
            if super.canPerformAction(action, withSender: sender) { return true }
            if UIPasteboard.general.hasImages { return true }
            if AttachmentTransferClassifier.pasteboardContainsAttachmentTypes(UIPasteboard.general.types(forItemSet: nil)) {
                return true
            }
        }
        return super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        if isEditable,
           let bridge = attachmentBridge,
           bridge.canAcceptPaste {
            let providers = UIPasteboard.general.itemProviders
            if case .attachments = bridge.classifyPaste(providers),
               bridge.performPaste(providers) {
                return
            }
        }
        super.paste(sender)
    }

    override func paste(itemProviders: [NSItemProvider]) {
        if isEditable,
           let bridge = attachmentBridge,
           bridge.canAcceptPaste,
           case .attachments = bridge.classifyPaste(itemProviders),
           bridge.performPaste(itemProviders) {
            return
        }
        super.paste(itemProviders: itemProviders)
    }

    override var intrinsicContentSize: CGSize {
        CGSize(width: UIView.noIntrinsicMetric, height: height(for: max(1, bounds.width)))
    }

    func height(for width: CGFloat) -> CGFloat {
        let lineHeight = font?.lineHeight ?? 22
        let full = super.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        return ceil(min(max(full, CGFloat(lineRange.lowerBound) * lineHeight), CGFloat(lineRange.upperBound) * lineHeight))
    }

    func updatePlaceholder() {
        placeholder.isHidden = !text.isEmpty
        setNeedsLayout()
    }

    /// Clears this editor through UIKit so the delegate sees the change and the keyboard keeps its focus.
    /// `updateUIView` leaves marked text alone to preserve the input method's composition during normal updates.
    func clearText() {
        unmarkText()
        if let all = textRange(from: beginningOfDocument, to: endOfDocument) {
            replace(all, withText: "")
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        placeholder.frame = CGRect(origin: .zero, size: CGSize(width: bounds.width, height: font?.lineHeight ?? 22))
        if lastSize != bounds.size || lastContentSize != contentSize {
            lastSize = bounds.size
            lastContentSize = contentSize
            requestReveal()
        }
        publishDiagnostics()
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window != nil { focusOnAttach?(self) }
        for pan in observedPans { pan.removeTarget(self, action: #selector(manualScroll)) }
        observedPans = window == nil ? [] : ([self] + ancestorScrolls).map(\.panGestureRecognizer)
        for pan in observedPans { pan.addTarget(self, action: #selector(manualScroll)) }
    }

    @objc private func manualScroll(_ pan: UIPanGestureRecognizer) {
        if pan.state == .began { followsCaret = false }
    }

    override func willMove(toWindow newWindow: UIWindow?) {
        if newWindow == nil { removeDiagnostics() }
        super.willMove(toWindow: newWindow)
    }

    private var wantsEditable = true
    private var editableChangeQueued = false
    private var attachmentDropInteraction: UIDropInteraction?

    func setAttachmentDropDelegate(_ delegate: (any UIDropInteractionDelegate)?) {
        if let delegate {
            if attachmentDropInteraction?.delegate !== delegate {
                if let existing = attachmentDropInteraction { removeInteraction(existing) }
                let interaction = UIDropInteraction(delegate: delegate)
                addInteraction(interaction)
                attachmentDropInteraction = interaction
            }
        } else if let existing = attachmentDropInteraction {
            removeInteraction(existing)
            attachmentDropInteraction = nil
        }
    }

    /// Makes the text view editable or read-only (the form is disabled while an answer is on its way).
    ///
    /// A text view that has the keyboard resigns the moment it stops being editable, and a resign in the middle of a SwiftUI
    /// update pass runs the view graph again inside itself (the responder chain asks the hosting view whether it can take
    /// the responder over). With some content on the page that is an AttributeGraph cycle which kept the app from answering
    /// for a minute after "Send". So the switch to read-only waits until the pass is over; the other way round, and for a
    /// text view without the keyboard, nothing resigns and it is made at once.
    func setEditable(_ editable: Bool) {
        wantsEditable = editable
        guard isEditable != editable else { return }
        if editable || !isFirstResponder {
            isEditable = editable
            return
        }
        guard !editableChangeQueued else { return }
        editableChangeQueued = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            editableChangeQueued = false
            if isEditable != wantsEditable { isEditable = wantsEditable }
        }
    }

    /// Takes the keyboard over from the input that has it: UIKit moves the first responder in one step, so the
    /// keyboard neither leaves nor comes again, and the page slides to this input as the caret needs.
    ///
    /// This is done here, from a button's action, and not by SwiftUI through `updateUIView` (the old input
    /// resigning, this one becoming): a resign in the middle of an update pass runs the layout again inside
    /// itself, and the `becomeFirstResponder` of the other input that the pass makes in there is undone
    /// when the outer resign unwinds. The keyboard is left on screen with nothing that has it.
    @discardableResult
    func takeTheKeyboard() -> Bool {
        slidesIntoView = true
        let taken = becomeFirstResponder()
        if !taken { slidesIntoView = false }
        return taken
    }

    /// Coalesce input, selection and layout changes into one correction after layout settles.
    func requestReveal(resuming: Bool = false) {
        guard isFirstResponder else { return }
        if resuming {
            followsCaret = true
            scrollCommands?.userMoved()
        }
        guard followsCaret, !revealQueued else { return }
        revealQueued = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.revealQueued = false
            self.revealCaret()
        }
    }

    @objc private func keyboardChanged(_ notification: Notification) {
        guard let window else { return }
        if let screen = notification.object as? UIScreen, screen != window.screen { return }
        keyboardFrame = (notification.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? NSValue)?.cgRectValue
        requestReveal()
    }

    @objc private func keyboardHidden(_ notification: Notification) {
        keyboardFrame = nil
        requestReveal()
    }

    fileprivate var ancestorScrolls: [UIScrollView] {
        var result: [UIScrollView] = []
        var next = superview
        while let view = next {
            if let scroll = view as? UIScrollView { result.append(scroll) }
            next = view.superview
        }
        return result
    }

    /// Both the keyboard and the page's adjusted insets (including its action bar) obscure text.
    private func visibleRect(in window: UIWindow) -> CGRect {
        var visible = window.safeAreaLayoutGuide.layoutFrame
        for scroll in ancestorScrolls {
            visible = visible.intersection(scroll.convert(scroll.bounds.inset(by: scroll.adjustedContentInset), to: window))
        }
        if let root = window.rootViewController?.view {
            let guide = root.convert(root.keyboardLayoutGuide.layoutFrame, to: window)
            if guide.height > 0, guide.minY > visible.minY { visible.size.height = max(0, min(visible.maxY, guide.minY) - visible.minY) }
        }
        if let keyboardFrame {
            let keyboard = window.screen.coordinateSpace.convert(keyboardFrame, to: window).intersection(window.bounds)
            if !keyboard.isNull, keyboard.width > 0, keyboard.minY > visible.minY {
                visible.size.height = max(0, min(visible.maxY, keyboard.minY) - visible.minY)
            }
        }
        return visible
    }

    private func revealCaret() {
        guard followsCaret, isFirstResponder, let window, let selection = selectedTextRange else { return }
        let scrolls = ancestorScrolls
        // A deliberate gesture may move away from the caret; typing or a new selection follows it again.
        guard !isDragging, !isDecelerating, !scrolls.contains(where: { $0.isDragging || $0.isDecelerating }) else { return }
        let slides = slidesIntoView
        slidesIntoView = false
        window.layoutIfNeeded()
        layoutIfNeeded()
        let caret = caretRect(for: selection.end)
        let ownViewport = bounds.inset(by: adjustedContentInset)
        if caret.maxY > ownViewport.maxY { scroll(self, by: caret.maxY - ownViewport.maxY) }
        else if caret.minY < ownViewport.minY { scroll(self, by: caret.minY - ownViewport.minY) }
        for scroll in scrolls {
            let caret = convert(caretRect(for: selection.end), to: window)
            let visible = visibleRect(in: window).insetBy(dx: 0, dy: clearance)
            guard !visible.isNull, visible.height >= caret.height else { continue }
            var target = caret
            if let attachment = revealTarget?.frame(.attachment, in: window) {
                let combined = caret.union(attachment)
                if combined.height <= visible.height {
                    target = combined
                    if let editor = revealTarget?.frame(.editor, in: window), editor.union(combined).height <= visible.height {
                        target = editor.union(combined)
                    }
                }
            }
            let delta: CGFloat
            if target.maxY > visible.maxY { delta = target.maxY - visible.maxY }
            else if target.minY < visible.minY { delta = target.minY - visible.minY }
            else { continue }
            self.scroll(scroll, by: delta, sliding: slides)
        }
        publishDiagnostics()
    }

    private func scroll(_ view: UIScrollView, by delta: CGFloat, sliding: Bool = false) {
        let minimum = -view.adjustedContentInset.top
        let maximum = max(minimum, view.contentSize.height - view.bounds.height + view.adjustedContentInset.bottom)
        let y = min(maximum, max(minimum, view.contentOffset.y + delta))
        guard abs(y - view.contentOffset.y) > 0.5 else { return }
        let offset = CGPoint(x: view.contentOffset.x, y: y)
        if sliding, abs(delta) > 40, !UIAccessibility.isReduceMotionEnabled {
            // The offset is set inside the animation block, so it reads as its final value at once and the
            // corrections that follow (the keyboard says again where it is) find nothing left to do, instead
            // of cutting the slide short.
            UIView.animate(withDuration: 0.3, delay: 0, options: [.curveEaseInOut, .allowUserInteraction, .beginFromCurrentState]) {
                view.contentOffset = offset
            }
        } else {
            view.setContentOffset(offset, animated: false)
        }
    }

    /// Native UI tests inspect the measured caret, not a predicted scroll target. Only mock Debug runs expose it.
    private func publishDiagnostics() {
        #if DEBUG
        guard diagnostics, isFirstResponder, let window, let selection = selectedTextRange else { return }
        if diagnosticLabel == nil {
            let label = UILabel()
            label.text = "."
            label.textColor = .clear
            label.isUserInteractionEnabled = false
            label.isAccessibilityElement = true
            label.accessibilityLabel = "Input caret geometry"
            diagnosticLabel = label
            window.addSubview(label)
        }
        let caret = convert(caretRect(for: selection.end), to: window)
        let visible = visibleRect(in: window)
        let clip = visible.intersection(convert(bounds.inset(by: adjustedContentInset), to: window))
        let attachment = revealTarget?.frame(.attachment, in: window)
        diagnosticLabel?.frame = CGRect(x: 1, y: window.safeAreaInsets.top + 1, width: 1, height: 1)
        diagnosticLabel?.accessibilityIdentifier = (accessibilityIdentifier ?? "input") + "-caret-state"
        diagnosticLabel?.accessibilityValue = "top=\(caret.minY);bottom=\(caret.maxY);visibleTop=\(visible.minY);visibleBottom=\(visible.maxY);clipTop=\(clip.minY);clipBottom=\(clip.maxY);location=\(selectedRange.location);length=\(text.utf16.count);attachmentTop=\(attachment?.minY ?? -1);attachmentBottom=\(attachment?.maxY ?? -1);anchorHeight=\(revealTarget?.attachment?.bounds.height ?? -1)"
        #endif
    }

    func removeDiagnostics() {
        diagnosticLabel?.removeFromSuperview()
        diagnosticLabel = nil
    }
}

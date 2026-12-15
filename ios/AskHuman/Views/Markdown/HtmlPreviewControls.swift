import UIKit

/// One of the auto HTML previews of a Markdown page, as the page reports it.
struct HtmlPreviewBlock: Equatable {
    /// The number of the preview among the HTML blocks of the message (the key of its annotations).
    let index: Int
    /// Where it is on the page. The web view is as tall as the page, so this is also where it is in the web view.
    let frame: CGRect
    /// The preview shows its source instead of the page.
    let showingSource: Bool

    init?(_ raw: Any) {
        guard let fields = raw as? [String: Any],
              let index = (fields["index"] as? NSNumber)?.intValue,
              let x = (fields["x"] as? NSNumber)?.doubleValue,
              let y = (fields["y"] as? NSNumber)?.doubleValue,
              let width = (fields["width"] as? NSNumber)?.doubleValue,
              let height = (fields["height"] as? NSNumber)?.doubleValue,
              [x, y, width, height].allSatisfy({ $0.isFinite }), width > 0, height > 0 else { return nil }
        self.index = index
        self.frame = CGRect(x: x, y: y, width: width, height: height)
        self.showingSource = fields["source"] as? Bool ?? false
    }
}

/// What a button on a preview asks the page to do (`AH.htmlAction` in `render.js`).
enum HtmlPreviewAction: String {
    case expand, annotate, source, copy
}

/// The app's own controls on top of the auto HTML previews of a Markdown page: a round glass button at the top right of
/// each preview, with a menu of what can be done with it (expand, annotate, show the source, copy the source).
///
/// The page draws a preview without a toolbar, so that it reads as a part of the message. A touch screen has no hover to
/// bring a toolbar up, and a preview can be taller than the screen, so the button is the app's, on the screen: it follows
/// the visible part of its preview while the text scrolls (kept in the preview, below the bars), and it is glass (the
/// system's material before iOS 26) with the system's menu.
///
/// The overlay is a subview of the web view and as big as it, so the places the page reports are its own. It takes no
/// touch except on its buttons.
@MainActor
final class HtmlPreviewOverlay: UIView {
    /// Where a tap on a menu entry goes (the page does what is asked, and tells the app what changed).
    var perform: (HtmlPreviewAction, Int) -> Void = { _, _ in }

    /// The width and height of a button, and its distance from the corner of its preview.
    static let size: CGFloat = 36
    static let inset: CGFloat = 4
    /// How far outside its frame a button still takes a touch: the button is as big as a finger tip with it.
    static let reach: CGFloat = 4

    private(set) var blocks: [HtmlPreviewBlock] = []
    private var annotationsAllowed = false
    private var annotationCounts: [String: Int] = [:]
    private var buttons: [Int: PreviewButton] = [:]
    private var badges: [Int: BadgeLabel] = [:]
    private weak var scroll: UIScrollView?
    private var scrollObservation: NSKeyValueObservation?

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .clear
        autoresizingMask = [.flexibleWidth, .flexibleHeight]
    }

    required init?(coder: NSCoder) { nil }

    // MARK: what is shown

    /// Shows a button on each of the previews.
    func set(blocks new: [HtmlPreviewBlock]) {
        guard new != blocks else { return }
        let old = blocks
        blocks = new
        let live = Set(new.map(\.index))
        for index in buttons.keys where !live.contains(index) {
            buttons.removeValue(forKey: index)?.removeFromSuperview()
            badges.removeValue(forKey: index)?.removeFromSuperview()
        }
        for block in new {
            let created = buttons[block.index] == nil
            let button = buttons[block.index] ?? makeButton(for: block.index)
            if created || old.first(where: { $0.index == block.index })?.showingSource != block.showingSource {
                refreshMenu(of: button, for: block)
            }
            if created { appear(button) }
        }
        place()
    }

    /// Tells which previews can be annotated and how many notes each has: `annotate` is in the menu of a preview that
    /// takes notes or has some, and the badge says how many.
    func set(annotationsAllowed allowed: Bool, counts: [String: Int]) {
        guard allowed != annotationsAllowed || counts != annotationCounts else { return }
        annotationsAllowed = allowed
        annotationCounts = counts
        for block in blocks {
            guard let button = buttons[block.index] else { continue }
            refreshMenu(of: button, for: block)
        }
        place()
    }

    private func count(of block: HtmlPreviewBlock) -> Int {
        annotationCounts[String(block.index)] ?? 0
    }

    private func refreshMenu(of button: PreviewButton, for block: HtmlPreviewBlock) {
        let notes = count(of: block)
        let annotate = String(localized: "html.annotate.useLabel", defaultValue: "Annotate")
        var actions: [UIMenuElement] = [
            item(String(localized: "Expand"), "arrow.up.left.and.arrow.down.right", .expand, block),
        ]
        if annotationsAllowed || notes > 0 {
            actions.append(item(notes > 0 ? "\(annotate) (\(notes))" : annotate, "text.bubble", .annotate, block))
        }
        let source: [UIMenuElement] = [
            block.showingSource
                ? item(String(localized: "Show HTML preview"), "eye", .source, block)
                : item(String(localized: "Show HTML source"), "chevron.left.forwardslash.chevron.right", .source, block),
            item(String(localized: "Copy HTML source"), "doc.on.doc", .copy, block),
        ]
        button.menu = UIMenu(children: [
            UIMenu(options: .displayInline, children: actions),
            UIMenu(options: .displayInline, children: source),
        ])
        button.accessibilityValue = notes > 0 ? String(localized: "\(notes) annotations") : nil
        badge(of: block, makeIfNeeded: notes > 0)?.set(notes)
    }

    private func item(_ title: String, _ symbol: String, _ action: HtmlPreviewAction, _ block: HtmlPreviewBlock) -> UIAction {
        let index = block.index
        return UIAction(title: title, image: UIImage(systemName: symbol)) { [weak self] _ in
            self?.perform(action, index)
        }
    }

    private func badge(of block: HtmlPreviewBlock, makeIfNeeded: Bool) -> BadgeLabel? {
        if let existing = badges[block.index] { return existing }
        guard makeIfNeeded else { return nil }
        let badge = BadgeLabel()
        badges[block.index] = badge
        addSubview(badge)
        return badge
    }

    // MARK: the buttons

    private func makeButton(for index: Int) -> PreviewButton {
        let button = PreviewButton(frame: CGRect(x: 0, y: 0, width: Self.size, height: Self.size))
        button.reach = Self.reach
        button.showsMenuAsPrimaryAction = true
        button.isPointerInteractionEnabled = true
        button.accessibilityLabel = String(localized: "HTML preview")
        button.accessibilityIdentifier = "html-preview-menu-\(index)"
        button.configuration = Self.configuration()
        addSubview(button)
        buttons[index] = button
        return button
    }

    private static func configuration() -> UIButton.Configuration {
        var configuration: UIButton.Configuration
        if #available(iOS 26.0, *) {
            configuration = .glass()
        } else {
            configuration = .plain()
            configuration.background.visualEffect = UIBlurEffect(style: .systemThinMaterial)
            configuration.background.strokeColor = UIColor.separator
            configuration.background.strokeWidth = 0.5
        }
        configuration.image = UIImage(systemName: "ellipsis", withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold))
        configuration.baseForegroundColor = .label
        configuration.cornerStyle = .capsule
        configuration.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: 0, bottom: 0, trailing: 0)
        return configuration
    }

    /// A button that comes with its preview does not pop in: it fades in once.
    private func appear(_ button: UIView) {
        guard window != nil, !UIAccessibility.isReduceMotionEnabled else { return }
        button.alpha = 0
        UIView.animate(withDuration: 0.2) { button.alpha = 1 }
    }

    // MARK: where they are

    /// Puts each button at the top right of its preview, or, when the top of the preview is above what the scroll view
    /// shows, at the top of what it shows (below the navigation bar), for as long as the preview lasts.
    private func place() {
        let visibleTop = self.visibleTop()
        let scale = max(traitCollection.displayScale, 1)
        func aligned(_ value: CGFloat) -> CGFloat { (value * scale).rounded() / scale }
        for block in blocks {
            guard let button = buttons[block.index] else { continue }
            let lowest = block.frame.minY + Self.inset
            let highest = max(lowest, block.frame.maxY - Self.inset - Self.size)
            var y = lowest
            if let visibleTop { y = min(max(lowest, visibleTop + Self.inset), highest) }
            let x = max(block.frame.minX, block.frame.maxX - Self.inset - Self.size)
            let frame = CGRect(x: aligned(x), y: aligned(y), width: Self.size, height: Self.size)
            if button.frame != frame { button.frame = frame }
            if let badge = badges[block.index] {
                badge.isHidden = count(of: block) == 0
                badge.place(onCornerOf: frame)
            }
        }
    }

    /// The top of what the scroll view shows, in the places of this view: below its bars (the content insets the system
    /// adds for them).
    private func visibleTop() -> CGFloat? {
        guard let scroll, scroll.window != nil else { return nil }
        return convert(CGPoint(x: 0, y: scroll.bounds.minY + scroll.adjustedContentInset.top), from: scroll).y
    }

    private func watchScrollView() {
        scrollObservation = nil
        scroll = nil
        guard window != nil else { return }
        var ancestor = superview
        while let view = ancestor {
            if let found = view as? UIScrollView {
                scroll = found
                break
            }
            ancestor = view.superview
        }
        // The offset changes inside the frame of a scroll, so the buttons move with the text and do not trail it.
        scrollObservation = scroll?.observe(\.contentOffset, options: []) { [weak self] _, _ in
            MainActor.assumeIsolated { self?.place() }
        }
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        watchScrollView()
        place()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        place()
    }

    override func safeAreaInsetsDidChange() {
        super.safeAreaInsetsDidChange()
        place()
    }

    /// A tap that is not on a button belongs to the page.
    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        let hit = super.hitTest(point, with: event)
        return hit === self ? nil : hit
    }
}

/// The round button: a glass circle (a material one before iOS 26) with the ellipsis, as big as a finger tip.
private final class PreviewButton: UIButton {
    var reach: CGFloat = 0

    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
        bounds.insetBy(dx: -reach, dy: -reach).contains(point)
    }
}

/// The number of notes of a preview, on the corner of its button. It is a part of the picture, not of the control.
private final class BadgeLabel: UILabel {
    override init(frame: CGRect) {
        super.init(frame: frame)
        font = .systemFont(ofSize: 10, weight: .bold)
        textColor = .white
        textAlignment = .center
        backgroundColor = .systemPurple
        layer.cornerRadius = Self.height / 2
        layer.masksToBounds = true
        isUserInteractionEnabled = false
        isAccessibilityElement = false
    }

    required init?(coder: NSCoder) { nil }

    private static let height: CGFloat = 16

    func set(_ count: Int) {
        text = String(count)
        invalidateIntrinsicContentSize()
    }

    /// Sits across the top right corner of `frame`.
    func place(onCornerOf frame: CGRect) {
        let width = max(Self.height, ceil(((text ?? "") as NSString).size(withAttributes: [.font: font as Any]).width) + 8)
        self.frame = CGRect(x: frame.maxX - width + 4, y: frame.minY - 4, width: width, height: Self.height)
    }
}

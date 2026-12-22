import AppKit

typealias PopupActivationChanged = @convention(c) (Int32) -> Void

// Reports when this process becomes or stops being the active application. A window's key state is the wrong signal
// for "the user left AskHuman": it also changes for the sheets, file panels and Quick Look panel that belong to the
// process, while the application's activation does not.
private final class PopupActivationObserver {
    private let center = NotificationCenter.default
    private var observers: [NSObjectProtocol] = []
    private let activation: NSObjectProtocol
    private let space: NSObjectProtocol

    init(window: NSWindow, changed: @escaping PopupActivationChanged, minimized: @escaping PopupActivationChanged,
         screensChanged: @escaping @convention(c) () -> Void, spaceChanged: @escaping @convention(c) () -> Void,
         activated: @escaping PopupActivationChanged) {
        space = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.activeSpaceDidChangeNotification, object: nil, queue: .main
        ) { _ in spaceChanged() }
        activation = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
        ) { notification in
            guard let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication,
                  app.processIdentifier != ProcessInfo.processInfo.processIdentifier else { return }
            activated(app.processIdentifier)
        }
        observers.append(center.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main) { _ in screensChanged() })
        observers.append(center.addObserver(forName: NSWindow.willMiniaturizeNotification, object: window, queue: .main) { _ in minimized(1) })
        observers.append(center.addObserver(forName: NSWindow.didDeminiaturizeNotification, object: window, queue: .main) { _ in minimized(0) })
        observers.append(center.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in changed(1) })
        observers.append(center.addObserver(forName: NSApplication.didResignActiveNotification, object: nil, queue: .main) { _ in changed(0) })
    }
    deinit {
        NSWorkspace.shared.notificationCenter.removeObserver(activation)
        NSWorkspace.shared.notificationCenter.removeObserver(space)
        for observer in observers { center.removeObserver(observer) }
    }
}
private var popupActivationObserver: PopupActivationObserver?

// Main thread only. Starts reporting (once) and returns whether the process is the active application right now.
@_cdecl("ah_popup_activation_observe")
func observePopupActivation(_ native: UnsafeRawPointer, _ changed: @escaping PopupActivationChanged, _ minimized: @escaping PopupActivationChanged,
                            _ screensChanged: @escaping @convention(c) () -> Void, _ spaceChanged: @escaping @convention(c) () -> Void,
                            _ activated: @escaping PopupActivationChanged) -> Int32 {
    let window = Unmanaged<NSWindow>.fromOpaque(native).takeUnretainedValue()
    if popupActivationObserver == nil {
        popupActivationObserver = PopupActivationObserver(window: window, changed: changed, minimized: minimized,
                                                          screensChanged: screensChanged, spaceChanged: spaceChanged, activated: activated)
    }
    minimized(window.isMiniaturized ? 1 : 0)
    return NSApplication.shared.isActive ? 1 : 0
}

@_cdecl("ah_inbox_frontmost_pid")
func inboxFrontmostPID() -> Int32 {
    NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0
}

// Quartz lists windows front to back. While hidden, the inbox has no entry, so use its native window level.
@_cdecl("ah_inbox_stack")
func inboxStack(_ number: Int64, _ layer: UnsafeMutablePointer<Int32>, _ context: UnsafeMutableRawPointer,
                _ append: @convention(c) (UnsafeMutableRawPointer, Int64, Int32) -> Void) -> Bool {
    guard let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                                  kCGNullWindowID) as? [[String: Any]] else { return false }
    let own = windows.first { $0[kCGWindowNumber as String] as? Int64 == number }
    if let current = own?[kCGWindowLayer as String] as? Int32 {
        layer.pointee = current
    }
    for window in windows {
        guard window[kCGWindowLayer as String] as? Int32 == layer.pointee,
              let id = window[kCGWindowNumber as String] as? Int64,
              let pid = window[kCGWindowOwnerPID as String] as? Int32 else { continue }
        if id != number {
            guard let bounds = window[kCGWindowBounds as String] as? [String: CGFloat],
                  let width = bounds["Width"], let height = bounds["Height"],
                  width >= 50, height >= 50 else { continue }
        }
        append(context, id, pid)
    }
    return true
}

@_cdecl("ah_inbox_order")
func inboxOrder(_ native: UnsafeRawPointer, _ above: Bool, _ relativeTo: Int64) {
    let window = Unmanaged<NSWindow>.fromOpaque(native).takeUnretainedValue()
    if relativeTo != 0 {
        window.order(above ? .above : .below, relativeTo: Int(relativeTo))
    } else if above {
        window.orderFrontRegardless()
    } else {
        window.orderBack(nil)
    }
}

// A non-key WebView can miss pointer exit after AppKit tracks a window drag.
// Track the mini's full content while it is visible, even when another app is active.
private final class MiniHoverTracker: NSResponder {
    var changed: (@convention(c) (Bool) -> Void)?
    override func mouseEntered(with event: NSEvent) { changed?(true) }
    override func mouseExited(with event: NSEvent) { changed?(false) }
}

private let miniHover = MiniHoverTracker()

@_cdecl("ah_mini_hover")
func observeMiniHover(_ window: UnsafeMutableRawPointer, _ changed: @escaping @convention(c) (Bool) -> Void) {
    let mini = Unmanaged<NSWindow>.fromOpaque(window).takeUnretainedValue()
    miniHover.changed = changed
    mini.contentView?.addTrackingArea(NSTrackingArea(rect: .zero,
        options: [.activeAlways, .mouseEnteredAndExited, .inVisibleRect],
        owner: miniHover, userInfo: nil))
}

private final class PeekHoverTracker: NSResponder {
    let slot: Int32
    let changed: @convention(c) (Int32, Bool) -> Void
    private weak var view: NSView?
    private lazy var area = NSTrackingArea(rect: .zero,
        options: [.activeAlways, .mouseEnteredAndExited, .inVisibleRect], owner: self, userInfo: nil)

    init(view: NSView, slot: Int32, changed: @escaping @convention(c) (Int32, Bool) -> Void) {
        self.view = view
        self.slot = slot
        self.changed = changed
        super.init()
        view.addTrackingArea(area)
    }

    required init?(coder: NSCoder) { nil }
    deinit { view?.removeTrackingArea(area) }
    override func mouseEntered(with event: NSEvent) { changed(slot, true) }
    override func mouseExited(with event: NSEvent) { changed(slot, false) }
}

private var peekHover: [Int32: PeekHoverTracker] = [:]

@_cdecl("ah_peek_hover")
func observePeekHover(_ window: UnsafeMutableRawPointer, _ slot: Int32,
                      _ changed: @escaping @convention(c) (Int32, Bool) -> Void) {
    let peek = Unmanaged<NSWindow>.fromOpaque(window).takeUnretainedValue()
    peekHover[slot] = peek.contentView.map { PeekHoverTracker(view: $0, slot: slot, changed: changed) }
}

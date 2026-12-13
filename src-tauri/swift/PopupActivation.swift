import AppKit

typealias PopupActivationChanged = @convention(c) (Int32) -> Void

// Reports when this process becomes or stops being the active application. A window's key state is the wrong signal
// for "the user left AskHuman": it also changes for the sheets, file panels and Quick Look panel that belong to the
// process, while the application's activation does not.
private final class PopupActivationObserver {
    private let center = NotificationCenter.default
    private var observers: [NSObjectProtocol] = []

    init(window: NSWindow, changed: @escaping PopupActivationChanged, minimized: @escaping PopupActivationChanged,
         screensChanged: @escaping @convention(c) () -> Void) {
        observers.append(center.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main) { _ in screensChanged() })
        observers.append(center.addObserver(forName: NSWindow.willMiniaturizeNotification, object: window, queue: .main) { _ in minimized(1) })
        observers.append(center.addObserver(forName: NSWindow.didDeminiaturizeNotification, object: window, queue: .main) { _ in minimized(0) })
        observers.append(center.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in changed(1) })
        observers.append(center.addObserver(forName: NSApplication.didResignActiveNotification, object: nil, queue: .main) { _ in changed(0) })
    }
    deinit {
        for observer in observers { center.removeObserver(observer) }
    }
}
private var popupActivationObserver: PopupActivationObserver?

// Main thread only. Starts reporting (once) and returns whether the process is the active application right now.
@_cdecl("ah_popup_activation_observe")
func observePopupActivation(_ native: UnsafeRawPointer, _ changed: @escaping PopupActivationChanged, _ minimized: @escaping PopupActivationChanged,
                            _ screensChanged: @escaping @convention(c) () -> Void) -> Int32 {
    let window = Unmanaged<NSWindow>.fromOpaque(native).takeUnretainedValue()
    if popupActivationObserver == nil {
        popupActivationObserver = PopupActivationObserver(window: window, changed: changed, minimized: minimized, screensChanged: screensChanged)
    }
    minimized(window.isMiniaturized ? 1 : 0)
    return NSApplication.shared.isActive ? 1 : 0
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

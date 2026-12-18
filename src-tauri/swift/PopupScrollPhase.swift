import AppKit
import WebKit

// Read-only macOS NSEvent scroll-wheel phase bridge for popup windows.
//
// Standard W3C WheelEvent omits NSEvent.phase (trackpad finger contact/lift) and
// NSEvent.momentumPhase (system inertia), which makes browser-only pull-at-top gestures lag on
// finger release and creep during inertia. Observing scrollWheel locally on the popup window and
// forwarding hardware phase metadata lets the popup distinguish trackpad contact, momentum tails,
// and external mouse wheels (including free-spin wheels) with 0ms release latency while leaving
// native WebKit scrolling untouched.

private func ahScrollPhaseName(_ phase: NSEvent.Phase) -> String {
    if phase.contains(.mayBegin) { return "mayBegin" }
    if phase.contains(.began) { return "began" }
    if phase.contains(.changed) || phase.contains(.stationary) { return "changed" }
    if phase.contains(.ended) { return "ended" }
    if phase.contains(.cancelled) { return "cancelled" }
    return "none"
}

private func ahScrollMomentumName(_ phase: NSEvent.Phase) -> String {
    if phase.contains(.began) { return "began" }
    if phase.contains(.changed) { return "changed" }
    if phase.contains(.ended) { return "ended" }
    return "none"
}

private func ahFiniteDouble(_ value: CGFloat) -> Double {
    let doubleValue = Double(value)
    return doubleValue.isFinite ? doubleValue : 0.0
}

private final class PopupScrollPhaseMonitor {
    private weak var window: NSWindow?
    private weak var webView: WKWebView?
    private var monitor: Any?
    private var closeObserver: NSObjectProtocol?
    private let key: ObjectIdentifier

    init(window: NSWindow, webView: WKWebView, key: ObjectIdentifier) {
        self.window = window
        self.webView = webView
        self.key = key

        monitor = NSEvent.addLocalMonitorForEvents(matching: .scrollWheel) { [weak self] event in
            self?.forward(event)
            return event
        }

        closeObserver = NotificationCenter.default.addObserver(
            forName: NSWindow.willCloseNotification,
            object: window,
            queue: nil
        ) { [weak self] _ in
            guard let self else { return }
            popupScrollPhaseMonitors.removeValue(forKey: self.key)
        }
    }

    private func forward(_ event: NSEvent) {
        guard let window, let webView, event.window === window else { return }
        let point = webView.convert(event.locationInWindow, from: nil)
        let zoom = max(0.1, ahFiniteDouble(webView.pageZoom))
        let cssX = ahFiniteDouble(point.x) / zoom
        let cssY = ahFiniteDouble(webView.isFlipped ? point.y : (webView.bounds.height - point.y)) / zoom
        let phase = ahScrollPhaseName(event.phase)
        let momentum = ahScrollMomentumName(event.momentumPhase)
        let precise = event.hasPreciseScrollingDeltas ? "true" : "false"
        let sdy = ahFiniteDouble(event.scrollingDeltaY)
        let sdx = ahFiniteDouble(event.scrollingDeltaX)
        let rawDeltaY = ahFiniteDouble(event.deltaY)

        let script = String(
            format: "window.__ahNativeScrollWheel&&window.__ahNativeScrollWheel({phase:\"%@\",momentumPhase:\"%@\",precise:%@,scrollingDeltaY:%.3f,scrollingDeltaX:%.3f,deltaY:%.3f,x:%.2f,y:%.2f})",
            locale: Locale(identifier: "en_US_POSIX"),
            phase,
            momentum,
            precise,
            sdy,
            sdx,
            rawDeltaY,
            cssX,
            cssY
        )
        webView.evaluateJavaScript(script, completionHandler: nil)
    }

    deinit {
        if let monitor { NSEvent.removeMonitor(monitor) }
        if let closeObserver { NotificationCenter.default.removeObserver(closeObserver) }
    }
}

private var popupScrollPhaseMonitors: [ObjectIdentifier: PopupScrollPhaseMonitor] = [:]

@_cdecl("ah_popup_scroll_phase_install")
func ahPopupScrollPhaseInstall(
    _ nsWindowPtr: UnsafeMutableRawPointer?,
    _ webViewPtr: UnsafeMutableRawPointer?
) -> Int32 {
    guard let nsWindowPtr, let webViewPtr else { return 0 }
    let window = Unmanaged<NSWindow>.fromOpaque(nsWindowPtr).takeUnretainedValue()
    guard let webView = Unmanaged<AnyObject>.fromOpaque(webViewPtr).takeUnretainedValue() as? WKWebView else {
        return 0
    }
    let key = ObjectIdentifier(window)
    popupScrollPhaseMonitors[key] = PopupScrollPhaseMonitor(window: window, webView: webView, key: key)
    return 1
}

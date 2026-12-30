import AppKit
import QuartzCore
import WebKit

// Transparent NSControl subviews that punch exact non-draggable holes into AppKit's server-side
// titlebar drag region (`CGSRegion`) while passing interactive events through to WKWebView.
private final class PassThroughHoleControl: NSControl {
    var allowFirstMouse: Bool = false

    override var mouseDownCanMoveWindow: Bool { false }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { false }

    override func hitTest(_ point: NSPoint) -> NSView? {
        guard let win = window else { return nil }
        // While focused (or on windows whose WebView accepts first mouse), pass every click,
        // hover, cursor, and context menu straight through to WKWebView. When unfocused on a
        // window that rejects first mouse, intercept the press so AppKit activates the window
        // without falling through to WKWebView.mouseDownCanMoveWindow.
        if win.isKeyWindow || allowFirstMouse {
            return nil
        }
        return super.hitTest(point)
    }
}

private struct TopDownRect: Equatable {
    let x: Double
    let y: Double
    let width: Double
    let height: Double

    func contains(x px: Double, yTop py: Double) -> Bool {
        px >= x && px <= x + width && py >= y && py <= y + height
    }

    func approximatelyEquals(_ other: TopDownRect) -> Bool {
        abs(x - other.x) <= 0.25
            && abs(y - other.y) <= 0.25
            && abs(width - other.width) <= 0.25
            && abs(height - other.height) <= 0.25
    }
}

private final class MacTitlebarDragHost {
    weak var window: NSWindow?
    weak var webView: WKWebView?
    private let accessory: NSTitlebarAccessoryViewController
    private var holeViews: [PassThroughHoleControl] = []
    private var holes: [TopDownRect] = []
    private var appliedContentHeight: Double = -1
    private var appliedBandHeight: Double = -1
    private var hasSyncedFromFrontend = false
    private var eventMonitor: Any?
    private var observers: [NSObjectProtocol] = []
    private var pressStartOrigin: NSPoint?
    private var notifiedMoved = false

    init(window: NSWindow, webView: WKWebView) {
        self.window = window
        self.webView = webView

        // Extend AppKit's native titlebar drag band downward so full 50-68pt Overlay headers sit
        // inside WindowServer's server-side drag region without using private APIs.
        let acc = NSTitlebarAccessoryViewController()
        acc.view = NSView(frame: NSRect(x: 0, y: 0, width: 100, height: 36))
        acc.layoutAttribute = .bottom
        self.accessory = acc

        window.titlebarSeparatorStyle = .none
        window.addTitlebarAccessoryViewController(acc)
        window.contentView?.needsDisplay = true
        window.layoutIfNeeded()

        // Safe default until the frontend reports its allowlist: cover the entire titlebar band
        // with one hole so nothing drags unexpectedly before hydration completes.
        applyFullBandDefaultHole()

        let nc = NotificationCenter.default
        observers.append(
            nc.addObserver(forName: NSWindow.didMoveNotification, object: window, queue: .main) {
                [weak self] _ in
                self?.handleWindowDidMove()
            }
        )
        observers.append(
            nc.addObserver(forName: NSWindow.didResizeNotification, object: window, queue: .main) {
                [weak self] _ in
                self?.handleWindowDidResize()
            }
        )
        observers.append(
            nc.addObserver(
                forName: NSWindow.didChangeScreenNotification,
                object: window,
                queue: .main
            ) { [weak self] _ in
                self?.handleWindowEnvironmentChanged()
            }
        )
        observers.append(
            nc.addObserver(
                forName: NSWindow.didChangeBackingPropertiesNotification,
                object: window,
                queue: .main
            ) { [weak self] _ in
                self?.handleWindowEnvironmentChanged()
            }
        )
        observers.append(
            nc.addObserver(
                forName: NSWindow.didExitFullScreenNotification,
                object: window,
                queue: .main
            ) { [weak self] _ in
                self?.handleWindowEnvironmentChanged()
            }
        )
        observers.append(
            nc.addObserver(forName: NSWindow.willCloseNotification, object: window, queue: .main) {
                [weak self] _ in
                self?.teardown()
            }
        )

        eventMonitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .leftMouseUp]) {
            [weak self] event in
            self?.observeMouseEvent(event)
            return event
        }
    }

    deinit {
        cleanupResources()
    }

    private func cleanupResources() {
        if let monitor = eventMonitor {
            NSEvent.removeMonitor(monitor)
            eventMonitor = nil
        }
        let nc = NotificationCenter.default
        for observer in observers {
            nc.removeObserver(observer)
        }
        observers.removeAll()
        for hole in holeViews {
            hole.isHidden = true
            hole.removeFromSuperview()
        }
        holeViews.removeAll()
        holes.removeAll()
    }

    private func teardown() {
        if let win = window {
            titlebarDragHosts.removeValue(forKey: ObjectIdentifier(win))
        }
        cleanupResources()
    }

    func bandHeight() -> Double {
        guard let window else { return 0 }
        if window.styleMask.contains(.fullScreen) {
            return 0
        }
        return max(0, Double(window.frame.height - window.contentLayoutRect.height))
    }

    func metrics() -> (width: Double, bandHeight: Double, webViewOriginX: Double, pageZoom: Double) {
        guard let window, let contentView = window.contentView else {
            return (0, 0, 0, 1)
        }
        let width = Double(contentView.bounds.width)
        let band = bandHeight()
        let originX = webView.map { Double($0.convert(NSPoint.zero, to: nil).x) } ?? 0
        let zoom = webView.map { Double($0.pageZoom) } ?? 1
        return (width, band, originX, zoom > 0 ? zoom : 1)
    }

    private func applyFullBandDefaultHole() {
        guard let window, let contentView = window.contentView else { return }
        let band = bandHeight()
        let width = Double(contentView.bounds.width)
        if band > 0 && width > 0 {
            applyHoles([TopDownRect(x: 0, y: 0, width: width, height: band)], fromFrontend: false)
        } else {
            applyHoles([], fromFrontend: false)
        }
    }

    private func handleWindowDidResize() {
        // Re-apply traffic light insets if needed and keep the pre-hydration safety cover sized.
        window?.contentView?.needsDisplay = true
        if !hasSyncedFromFrontend {
            applyFullBandDefaultHole()
        } else if bandHeight() <= 0 {
            applyHoles([], fromFrontend: true)
        }
    }

    private func handleWindowEnvironmentChanged() {
        // Display changes, backing-scale transitions, and fullscreen exits can alter the titlebar
        // band or WindowServer drag geometry without changing JS innerWidth/innerHeight.
        window?.contentView?.needsDisplay = true
        if !hasSyncedFromFrontend {
            applyFullBandDefaultHole()
        } else if bandHeight() <= 0 {
            applyHoles([], fromFrontend: true)
        } else {
            appliedBandHeight = -1
            requestFrontendResync()
        }
    }

    func applyHoles(_ next: [TopDownRect], fromFrontend: Bool) {
        let wasSynced = hasSyncedFromFrontend
        if fromFrontend {
            hasSyncedFromFrontend = true
        }
        guard let window, let contentView = window.contentView else { return }
        let contentHeight = Double(contentView.bounds.height)
        let band = bandHeight()
        let sameParent = holeViews.isEmpty || holeViews.allSatisfy { $0.superview === contentView }
        if sameParent
            && wasSynced == hasSyncedFromFrontend
            && abs(contentHeight - appliedContentHeight) <= 0.25
            && abs(band - appliedBandHeight) <= 0.25
            && next.count == holes.count
            && zip(next, holes).allSatisfy({ $0.approximatelyEquals($1) })
        {
            return
        }
        holes = next
        appliedContentHeight = contentHeight
        appliedBandHeight = band

        let allowFirst = webView?.acceptsFirstMouse(for: nil) ?? false
        let flipped = contentView.isFlipped

        // Hide each attached NSControl before removal so AppKit's public visibility-change path
        // invalidates WindowServer's cached titlebar drag region even when `next` is empty (`[]`),
        // where no new subviews are added afterwards.
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for existing in holeViews {
            existing.isHidden = true
            existing.removeFromSuperview()
        }
        holeViews.removeAll(keepingCapacity: true)

        for rect in next {
            guard rect.width > 0.25 && rect.height > 0.25 else { continue }
            let y = flipped ? rect.y : (contentHeight - rect.y - rect.height)
            let hole = PassThroughHoleControl(
                frame: NSRect(x: rect.x, y: y, width: rect.width, height: rect.height)
            )
            hole.allowFirstMouse = allowFirst
            // Keep holes pinned to the top edge during vertical window resizes.
            hole.autoresizingMask = flipped ? [] : [.minYMargin]
            contentView.addSubview(hole, positioned: .above, relativeTo: nil)
            holeViews.append(hole)
        }
        CATransaction.commit()
    }

    func ownsPoint(x: Double, y: Double) -> Bool {
        guard let window else { return false }
        let band = bandHeight()
        guard band > 0 else { return false }
        let frame = window.frame
        let winW = Double(frame.width)
        let winH = Double(frame.height)
        let yTop = winH - y
        // Match AppKit's 4pt window resize edge exclusion around the titlebar drag region.
        guard x >= 4.0 && x <= winW - 4.0 && yTop >= 4.0 && yTop <= band else {
            return false
        }
        let winPoint = NSPoint(x: x, y: y)
        for kind: NSWindow.ButtonType in [.closeButton, .miniaturizeButton, .zoomButton] {
            if let btn = window.standardWindowButton(kind), !btn.isHidden, btn.alphaValue > 0.01 {
                let rect = btn.convert(btn.bounds, to: nil)
                if rect.contains(winPoint) {
                    return false
                }
            }
        }
        for hole in holes {
            if hole.contains(x: x, yTop: yTop) {
                return false
            }
        }
        return true
    }

    private func observeMouseEvent(_ event: NSEvent) {
        guard let window, event.window === window else { return }
        switch event.type {
        case .leftMouseDown:
            let loc = event.locationInWindow
            if ownsPoint(x: Double(loc.x), y: Double(loc.y)) {
                pressStartOrigin = window.frame.origin
                notifiedMoved = false
            } else {
                pressStartOrigin = nil
                notifiedMoved = false
            }
        case .leftMouseUp:
            if let start = pressStartOrigin, !notifiedMoved {
                let origin = window.frame.origin
                if hypot(Double(origin.x - start.x), Double(origin.y - start.y)) >= 1.5 {
                    notifyDragMoved()
                }
            }
            pressStartOrigin = nil
            notifiedMoved = false
        default:
            break
        }
    }

    private func handleWindowDidMove() {
        guard let window, let start = pressStartOrigin, !notifiedMoved else { return }
        let origin = window.frame.origin
        if hypot(Double(origin.x - start.x), Double(origin.y - start.y)) >= 1.5 {
            notifiedMoved = true
            notifyDragMoved()
        }
    }

    private func notifyDragMoved() {
        webView?.evaluateJavaScript("window.__ahTitlebarDragMoved?.()", completionHandler: nil)
    }

    private func requestFrontendResync() {
        webView?.evaluateJavaScript("window.__ahTitlebarDragResync?.()", completionHandler: nil)
    }
}

private var titlebarDragHosts: [ObjectIdentifier: MacTitlebarDragHost] = [:]

@_cdecl("ah_titlebar_drag_install")
func ahTitlebarDragInstall(
    _ windowPtr: UnsafeMutableRawPointer?,
    _ webViewPtr: UnsafeMutableRawPointer?
) -> Int32 {
    guard let windowPtr, let webViewPtr else { return 0 }
    let window = Unmanaged<NSWindow>.fromOpaque(windowPtr).takeUnretainedValue()
    guard let webView = Unmanaged<AnyObject>.fromOpaque(webViewPtr).takeUnretainedValue()
        as? WKWebView
    else {
        return 0
    }
    let key = ObjectIdentifier(window)
    if titlebarDragHosts[key] != nil {
        return 1
    }
    titlebarDragHosts[key] = MacTitlebarDragHost(window: window, webView: webView)
    return 1
}

@_cdecl("ah_titlebar_drag_metrics")
func ahTitlebarDragMetrics(
    _ windowPtr: UnsafeMutableRawPointer?,
    _ outWidth: UnsafeMutablePointer<Double>?,
    _ outBandHeight: UnsafeMutablePointer<Double>?,
    _ outWebViewOriginX: UnsafeMutablePointer<Double>?,
    _ outPageZoom: UnsafeMutablePointer<Double>?
) -> Int32 {
    guard let windowPtr else { return 0 }
    let window = Unmanaged<NSWindow>.fromOpaque(windowPtr).takeUnretainedValue()
    guard let host = titlebarDragHosts[ObjectIdentifier(window)] else { return 0 }
    let m = host.metrics()
    outWidth?.pointee = m.width
    outBandHeight?.pointee = m.bandHeight
    outWebViewOriginX?.pointee = m.webViewOriginX
    outPageZoom?.pointee = m.pageZoom
    return 1
}

@_cdecl("ah_titlebar_drag_set_holes")
func ahTitlebarDragSetHoles(
    _ windowPtr: UnsafeMutableRawPointer?,
    _ coords: UnsafePointer<Double>?,
    _ rectCount: Int32
) -> Int32 {
    guard let windowPtr else { return 0 }
    let window = Unmanaged<NSWindow>.fromOpaque(windowPtr).takeUnretainedValue()
    guard let host = titlebarDragHosts[ObjectIdentifier(window)] else { return 0 }
    var next: [TopDownRect] = []
    if let coords, rectCount > 0 {
        let count = Int(rectCount)
        next.reserveCapacity(count)
        for i in 0..<count {
            let base = i * 4
            next.append(
                TopDownRect(
                    x: coords[base],
                    y: coords[base + 1],
                    width: coords[base + 2],
                    height: coords[base + 3]
                )
            )
        }
    }
    host.applyHoles(next, fromFrontend: true)
    return 1
}

@_cdecl("ah_titlebar_drag_owns_point")
func ahTitlebarDragOwnsPoint(
    _ windowPtr: UnsafeMutableRawPointer?,
    _ x: Double,
    _ y: Double
) -> Bool {
    guard let windowPtr else { return false }
    let window = Unmanaged<NSWindow>.fromOpaque(windowPtr).takeUnretainedValue()
    guard let host = titlebarDragHosts[ObjectIdentifier(window)] else { return false }
    return host.ownsPoint(x: x, y: y)
}

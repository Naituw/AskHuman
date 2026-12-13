import AppKit
import QuartzCore
import WebKit

typealias InboxTransitionDone = @convention(c) (UnsafeMutableRawPointer?) -> Void

// Keep the responsive WebView and the native title bar at their real size. Only the
// temporary panel changes shape, so no intermediate frame is saved as user geometry.
@_cdecl("ah_inbox_transition")
func inboxTransition(_ webPointer: UnsafeMutableRawPointer, _ miniPointer: UnsafeMutableRawPointer,
                     _ collapsing: Bool, _ done: @escaping InboxTransitionDone, _ userData: UnsafeMutableRawPointer?) {
    let web = Unmanaged<WKWebView>.fromOpaque(webPointer).takeUnretainedValue()
    let mini = Unmanaged<NSWindow>.fromOpaque(miniPointer).takeUnretainedValue()
    guard let main = web.window, let content = main.contentView,
          !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion,
          !main.isMiniaturized, !main.styleMask.contains(.fullScreen) else { done(userData); return }

    // The page can extend left of the visible window to reserve space for a sidebar.
    let config = WKSnapshotConfiguration()
    config.rect = web.convert(content.bounds, from: content).intersection(web.bounds)
    web.takeSnapshot(with: config) { image, _ in
        guard let image, collapsing ? main.isVisible : mini.isVisible else { done(userData); return }
        InboxTransition(main: main, mini: mini, image: image, collapsing: collapsing) { done(userData) }.start()
    }
}

private final class InboxTransition {
    let main: NSWindow
    let mini: NSWindow
    let panel: NSPanel
    let imageView: NSImageView
    let collapsing: Bool
    let done: () -> Void
    let clock = PopupMotionClock()
    let curve = CollapseBezier(0.2, 0, 0, 1)
    let from: NSRect
    let to: NSRect
    let duration: Double
    var origin: CFTimeInterval?
    var lights: [NSButton] = []

    init(main: NSWindow, mini: NSWindow, image: NSImage, collapsing: Bool, done: @escaping () -> Void) {
        self.main = main
        self.mini = mini
        self.collapsing = collapsing
        self.done = done
        from = collapsing ? main.frame : mini.frame
        to = collapsing ? mini.frame : main.frame
        duration = collapsing ? 440 : 480
        panel = NSPanel(contentRect: from, styleMask: [.nonactivatingPanel, .borderless], backing: .buffered, defer: false)
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.appearance = main.effectiveAppearance
        panel.ignoresMouseEvents = true
        panel.hasShadow = true
        panel.animationBehavior = .none
        panel.hidesOnDeactivate = false
        panel.level = .normal

        let material = NSVisualEffectView(frame: NSRect(origin: .zero, size: from.size))
        material.material = .underWindowBackground
        material.state = .active
        material.blendingMode = .behindWindow
        material.wantsLayer = true
        material.layer?.cornerRadius = 16
        material.layer?.cornerCurve = .continuous
        material.layer?.masksToBounds = true
        panel.contentView = material
        imageView = NSImageView(frame: NSRect(origin: .zero, size: main.frame.size))
        imageView.imageAlignment = .alignTopLeft
        imageView.imageScaling = .scaleNone
        imageView.image = image
        material.addSubview(imageView)
        for kind in [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton] {
            guard let original = main.standardWindowButton(kind), !original.isHidden,
                  let button = NSWindow.standardWindowButton(kind, for: main.styleMask) else { continue }
            button.frame = original.convert(original.bounds, to: nil)
            imageView.addSubview(button)
            lights.append(button)
        }
    }

    func start() {
        mini.ignoresMouseEvents = true
        place(0)
        if collapsing {
            panel.order(.above, relativeTo: main.windowNumber)
            switchWindows(hide: main, show: mini)
        } else {
            panel.orderFront(nil)
        }
        clock.start(panel, durationMs: duration, tick: step, finish: finish)
    }

    // AppKit's own order animation would scale the real window a second time.
    private func switchWindows(hide: NSWindow, show: NSWindow) {
        let previousHide = hide.animationBehavior
        let previousShow = show.animationBehavior
        hide.animationBehavior = .none
        show.animationBehavior = .none
        hide.orderOut(nil)
        show.orderFront(nil)
        hide.animationBehavior = previousHide
        show.animationBehavior = previousShow
    }

    func step(_ target: CFTimeInterval, _: CFTimeInterval) {
        let start = origin ?? target
        origin = start
        let t = max(0, target - start) * 1000 / duration
        if t >= 1 { finish() } else { place(t) }
    }

    func place(_ t: Double) {
        let progress = curve.solve(t)
        let scale = panel.backingScaleFactor
        func interpolate(_ a: CGFloat, _ b: CGFloat) -> CGFloat {
            ((a + (b - a) * progress) * scale).rounded() / scale
        }
        let top = interpolate(from.maxY, to.maxY)
        let height = interpolate(from.height, to.height)
        let frame = NSRect(x: interpolate(from.minX, to.minX), y: top - height,
                           width: interpolate(from.width, to.width), height: height)
        let x = min(1, max(0, collapsing ? (t - 0.40) / 0.42 : 1 - (t - 0.015) / 0.31))
        let alpha = x * x * (3 - 2 * x)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        panel.setFrame(frame, display: false)
        imageView.setFrameOrigin(NSPoint(x: 0, y: height - imageView.frame.height))
        for light in lights { light.alphaValue = collapsing ? max(0, 1 - 4*t) : max(0, 2*t - 1) }
        if alpha > 0 && (frame.minX != mini.frame.minX || top != mini.frame.maxY) {
            mini.setFrameTopLeftPoint(NSPoint(x: frame.minX, y: top))
        }
        mini.alphaValue = alpha
        panel.alphaValue = 1 - alpha * alpha
        panel.displayIfNeeded()
        CATransaction.commit()
    }

    func finish() {
        clock.stop()
        place(1)
        if !collapsing {
            switchWindows(hide: mini, show: main)
            mini.setFrame(from, display: false)
        }
        panel.orderOut(nil)
        mini.alphaValue = 1
        mini.ignoresMouseEvents = false
        done()
    }
}

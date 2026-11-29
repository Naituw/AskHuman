import AppKit
import WebKit
import QuartzCore

// Check that the inbox collapse driver (PopupCollapse.swift) ends a run by its own deadline.
// `scripts/popup-collapse-stall-check.sh` compiles this file together with PopupCollapse.swift and PopupCanvas.swift
// into a throwaway executable. build.rs only collects `swift/` and `swift/prototype/`, so none of it reaches the product.
//
// A display link only ticks while its display scans out, so a sleeping (or locked, idle) display never delivers a tick.
// The check simulates that by pausing every window display link the driver creates, and verifies that
//   1. with a normal clock the run animates (many frames) and reports at its duration;
//   2. with a clock that never ticks the run still reports by the deadline, with the final frame in place;
//   3. "waking the display" afterwards (the paused links resume) neither reports a second time nor moves the window.

// Stand-in for AttachmentPreview.swift: PopupCanvas.swift only toggles the preview's resizing.
func popupPreviewResizing(_ window: NSWindow?, _ enabled: Bool) {}

let durationMs = 440.0
let targetWidth = 300.0
let targetHeight = 160.0
/// The driver's deadline is the duration plus a quarter second; the rest is scheduling slack for a loaded machine.
let reportBoundMs = durationMs + 250 + 400

var stalling = false
var stalledLinks: [CADisplayLink] = []
var completions = 0
var lastReport: [Double] = []
var onDone: (() -> Void)?
var failures: [String] = []

func check(_ name: String, _ pass: Bool, _ detail: String = "") {
    print("\(pass ? "PASS" : "FAIL")  \(name)\(detail.isEmpty ? "" : " — \(detail)")")
    if !pass { failures.append(name) }
}

func finishAndExit() -> Never {
    print(failures.isEmpty ? "All checks passed." : "\(failures.count) check(s) failed.")
    exit(failures.isEmpty ? 0 : 1)
}

// Every display link a window hands out starts paused while `stalling` is on.
func installDisplayLinkStall() {
    guard #available(macOS 14.0, *) else {
        print("SKIP  window display links need macOS 14")
        exit(0)
    }
    let selector = #selector(NSWindow.displayLink(target:selector:))
    guard let method = class_getInstanceMethod(NSWindow.self, selector) else {
        print("FAIL  NSWindow.displayLink(target:selector:) not found")
        exit(1)
    }
    typealias Original = @convention(c) (AnyObject, Selector, AnyObject, Selector) -> AnyObject
    let original = unsafeBitCast(method_getImplementation(method), to: Original.self)
    let replacement: @convention(block) (AnyObject, AnyObject, Selector) -> AnyObject = { window, target, tickSelector in
        let link = original(window, selector, target, tickSelector)
        if stalling, let link = link as? CADisplayLink {
            link.isPaused = true
            stalledLinks.append(link)
        }
        return link
    }
    method_setImplementation(method, imp_implementationWithBlock(replacement))
}

let done: PopupCollapseDone = { _, values, count in
    completions += 1
    lastReport = values.map { Array(UnsafeBufferPointer(start: $0, count: Int(count))) } ?? []
    onDone?()
}

// Report layout: see the comment above `PopupCollapseDone` in PopupCollapse.swift.
func frames() -> Int { Int(lastReport.first ?? -1) }
func wallMs() -> Double { lastReport.count > 4 ? lastReport[4] : -1 }
func size(_ window: NSWindow) -> String { "\(Int(window.frame.width))×\(Int(window.frame.height))" }
func atTarget(_ window: NSWindow) -> Bool {
    abs(window.frame.width - targetWidth) <= 1 && abs(window.frame.height - targetHeight) <= 1
}

guard let screen = NSScreen.main?.visibleFrame else {
    print("SKIP  no screen available")
    exit(0)
}
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
installDisplayLinkStall()

/// Opens a window, starts one collapse run on it and calls `then` when the run reports.
func startRun(_ label: String, stalled: Bool, then: @escaping (NSWindow) -> Void) {
    let window = NSWindow(contentRect: NSRect(x: screen.minX + 60, y: screen.maxY - 620, width: 560, height: 520),
                          styleMask: [.titled, .closable, .resizable, .miniaturizable], backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    let web = WKWebView(frame: window.contentView!.bounds)
    web.autoresizingMask = [.width, .height]
    window.contentView!.addSubview(web)
    window.orderFrontRegardless()
    // Let the window server settle before the run starts.
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) {
        stalling = stalled
        // A run that never ends is the failure under test: do not wait for it forever.
        let guardItem = DispatchWorkItem {
            check("\(label): the run reports at all", false, "no report within \(Int(durationMs / 1000 + 3)) s, window \(size(window))")
            finishAndExit()
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + durationMs / 1000 + 3, execute: guardItem)
        onDone = {
            guardItem.cancel()
            then(window)
        }
        let json = "{\"toWidth\":\(targetWidth),\"toHeight\":\(targetHeight),\"toDX\":0,\"durationMs\":\(durationMs),"
            + "\"curve\":[0.2,0,0,1],\"lights\":\"hide\"}"
        json.withCString { cstr in
            popupCollapseAnimate(Unmanaged.passUnretained(web).toOpaque(), Unmanaged.passUnretained(window).toOpaque(),
                                 cstr, done, nil)
        }
    }
}

// Case 1: a normal clock.
startRun("normal clock", stalled: false) { window in
    check("normal clock: the run animates", frames() >= 8, "\(frames()) frames")
    check("normal clock: reports at its duration", wallMs() >= durationMs - 5 && wallMs() <= reportBoundMs, "\(Int(wallMs())) ms")
    check("normal clock: the final frame is in place", atTarget(window), size(window))
    window.orderOut(nil)

    // Case 2: the display never delivers a tick.
    let reportsBefore = completions
    startRun("stalled clock", stalled: true) { window in
        check("stalled clock: no frame was delivered", frames() == 0, "\(frames()) frames")
        check("stalled clock: the run still reports by its deadline",
              wallMs() >= durationMs - 5 && wallMs() <= reportBoundMs, "\(Int(wallMs())) ms")
        check("stalled clock: the final frame is in place", atTarget(window), size(window))
        let settled = window.frame

        // Case 3: the display wakes. The paused links resume; nothing may change any more.
        stalling = false
        for link in stalledLinks { link.isPaused = false }
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.2) {
            check("woken display: no second report", completions == reportsBefore + 1, "\(completions - reportsBefore) report(s)")
            check("woken display: the window does not move again", window.frame == settled,
                  "\(size(window)) vs \(Int(settled.width))×\(Int(settled.height))")
            finishAndExit()
        }
    }
}
app.run()

import AppKit

// Quartz and the flight surface use the top left of the primary display as their origin.
private func flightRect(_ rect: CGRect, top: CGFloat) -> CGRect {
    CGRect(x: rect.minX, y: top - rect.maxY, width: rect.width, height: rect.height)
}

private func flightDisplay(_ screen: NSScreen, top: CGFloat, frame: UnsafeMutablePointer<CGRect>,
                           work: UnsafeMutablePointer<CGRect>) -> UInt32 {
    frame.pointee = flightRect(screen.frame, top: top)
    work.pointee = flightRect(screen.visibleFrame, top: top)
    return (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as! NSNumber).uint32Value
}

@_cdecl("ah_popup_flight_owner")
func popupFlightOwner(_ native: UnsafeRawPointer, _ frame: UnsafeMutablePointer<CGRect>,
                      _ work: UnsafeMutablePointer<CGRect>, _ top: UnsafeMutablePointer<Double>) -> UInt32 {
    guard let primary = NSScreen.screens.first else { return 0 }
    let owner = Unmanaged<NSWindow>.fromOpaque(native).takeUnretainedValue()
    top.pointee = primary.frame.maxY
    return flightDisplay(owner.screen ?? primary, top: top.pointee, frame: frame, work: work)
}

private func activeFlightScreen(_ screens: [NSScreen], top: CGFloat) -> NSScreen {
    if let pid = NSWorkspace.shared.frontmostApplication?.processIdentifier,
       let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                                kCGNullWindowID) as? [[String: Any]] {
        for window in windows {
            guard window[kCGWindowOwnerPID as String] as? pid_t == pid,
                  window[kCGWindowLayer as String] as? Int == 0,
                  let bounds = window[kCGWindowBounds as String] as? [String: CGFloat],
                  let x = bounds["X"], let y = bounds["Y"],
                  let width = bounds["Width"], let height = bounds["Height"],
                  width >= 50, height >= 50 else { continue }
            let rect = CGRect(x: x, y: y, width: width, height: height)
            var best: NSScreen?
            var largest: CGFloat = 0
            for screen in screens {
                let overlap = flightRect(screen.frame, top: top).intersection(rect)
                let area = overlap.width * overlap.height
                if area > largest {
                    best = screen
                    largest = area
                }
            }
            if let best { return best }
            break
        }
    }
    let mouse = NSEvent.mouseLocation
    return screens.first { $0.frame.contains(mouse) } ?? screens[0]
}

// Zero means the Dock is visible. The other values identify the hidden edge for Rust.
private enum FlightDock: Int32 {
    case visible, bottom, left, right
}

private func flightDock(_ screen: NSScreen, in screens: [NSScreen], primary: NSScreen,
                        separateSpaces: Bool) -> FlightDock {
    let frame = screen.frame
    let dock = "com.apple.dock"
    let edge: FlightDock
    let probe: NSPoint
    switch CFPreferencesCopyAppValue("orientation" as CFString, dock as CFString) as? String {
    case "left":
        // A left-mounted Dock lives only on an outer left display edge, never on an internal seam.
        let hasLeftNeighbor = screens.contains {
            $0 !== screen && abs($0.frame.maxX - frame.minX) <= 1 &&
            $0.frame.maxY > frame.minY && $0.frame.minY < frame.maxY
        }
        if hasLeftNeighbor { return .visible }
        edge = .left
        probe = NSPoint(x: frame.minX + 12, y: frame.midY)
    case "right":
        let hasRightNeighbor = screens.contains {
            $0 !== screen && abs($0.frame.minX - frame.maxX) <= 1 &&
            $0.frame.maxY > frame.minY && $0.frame.minY < frame.maxY
        }
        if hasRightNeighbor { return .visible }
        edge = .right
        probe = NSPoint(x: frame.maxX - 12, y: frame.midY)
    default:
        // Without separate Spaces macOS hosts a bottom Dock only on the primary display.
        if !separateSpaces && screen !== primary { return .visible }
        let hasBottomNeighbor = screens.contains {
            $0 !== screen && abs($0.frame.maxY - frame.minY) <= 1 &&
            $0.frame.maxX > frame.minX && $0.frame.minX < frame.maxX
        }
        if hasBottomNeighbor { return .visible }
        edge = .bottom
        probe = NSPoint(x: frame.midX, y: frame.minY + 12)
    }
    let pids = Set(NSRunningApplication.runningApplications(withBundleIdentifier: dock).map(\.processIdentifier))
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
    let dockIDs = Set(windows.compactMap { window -> Int? in
        guard let pid = window[kCGWindowOwnerPID as String] as? pid_t, pids.contains(pid) else { return nil }
        return window[kCGWindowNumber as String] as? Int
    })
    let hit = NSWindow.windowNumber(at: probe, belowWindowWithWindowNumber: 0)
    return dockIDs.contains(hit) ? .visible : edge
}

// Called once per batch only when a new target is covered or on another Space.
@_cdecl("ah_popup_flight_active")
func popupFlightActive(_ frame: UnsafeMutablePointer<CGRect>, _ work: UnsafeMutablePointer<CGRect>,
                       _ dock: UnsafeMutablePointer<Int32>, _ separateSpaces: UnsafeMutablePointer<Bool>,
                       _ rtl: UnsafeMutablePointer<Bool>, _ hasNotch: UnsafeMutablePointer<Bool>,
                       _ left: UnsafeMutablePointer<CGRect>,
                       _ right: UnsafeMutablePointer<CGRect>) -> UInt32 {
    let screens = NSScreen.screens
    guard let primary = screens.first else { return 0 }
    let top = primary.frame.maxY
    let screen = activeFlightScreen(screens, top: top)
    let separate = NSScreen.screensHaveSeparateSpaces
    separateSpaces.pointee = separate
    rtl.pointee = NSApplication.shared.userInterfaceLayoutDirection == .rightToLeft
    dock.pointee = flightDock(screen, in: screens, primary: primary, separateSpaces: separate).rawValue
    if #available(macOS 12.0, *) {
        let leftArea = screen.auxiliaryTopLeftArea ?? .zero
        let rightArea = screen.auxiliaryTopRightArea ?? .zero
        hasNotch.pointee = screen.safeAreaInsets.top > 0 && (leftArea.width > 0 || rightArea.width > 0)
        left.pointee = leftArea.width > 0 ? flightRect(leftArea, top: top) : .zero
        right.pointee = rightArea.width > 0 ? flightRect(rightArea, top: top) : .zero
    }
    return flightDisplay(screen, top: top, frame: frame, work: work)
}

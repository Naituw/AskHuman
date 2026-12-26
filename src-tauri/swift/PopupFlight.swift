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

private struct SpaceLookup {
    typealias Connection = @convention(c) () -> Int32
    typealias ManagedSpaces = @convention(c) (Int32) -> Unmanaged<CFArray>?
    typealias WindowSpaces = @convention(c) (Int32, Int32, CFArray) -> Unmanaged<CFArray>?

    static let shared = SpaceLookup()
    let connection: Connection
    let managedSpaces: ManagedSpaces
    let windowSpaces: WindowSpaces

    private init?() {
        guard let handle = dlopen("/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight", RTLD_LAZY),
              let main = dlsym(handle, "CGSMainConnectionID"),
              let managed = dlsym(handle, "CGSCopyManagedDisplaySpaces"),
              let windows = dlsym(handle, "CGSCopySpacesForWindows") else { return nil }
        connection = unsafeBitCast(main, to: Connection.self)
        managedSpaces = unsafeBitCast(managed, to: ManagedSpaces.self)
        windowSpaces = unsafeBitCast(windows, to: WindowSpaces.self)
    }
}

private func spaceDirection(owner: NSWindow, activeDisplayID: CGDirectDisplayID) -> Int32 {
    guard !owner.isOnActiveSpace, let lookup = SpaceLookup.shared else { return 0 }
    let cid = lookup.connection()
    let windows = [NSNumber(value: owner.windowNumber)] as CFArray
    guard let spaces = lookup.windowSpaces(cid, 0x7, windows)?.takeRetainedValue() as? [NSNumber],
          !spaces.isEmpty,
          let managed = lookup.managedSpaces(cid)?.takeRetainedValue() as? [[String: Any]] else { return 0 }
    let ownerSpaces = Set(spaces.map(\.uint64Value))
    func spaceIDs(_ display: [String: Any]) -> [UInt64] {
        (display["Spaces"] as? [[String: Any]] ?? []).compactMap { ($0["id64"] as? NSNumber)?.uint64Value }
    }
    let uuid = CGDisplayCreateUUIDFromDisplayID(activeDisplayID)?.takeRetainedValue()
    let uuidStr = uuid.map { CFUUIDCreateString(nil, $0) as String }
    let display = managed.first { display in
        guard let id = display["Display Identifier"] as? String else { return false }
        return (!NSScreen.screensHaveSeparateSpaces && id == "Main")
            || uuidStr?.caseInsensitiveCompare(id) == .orderedSame
    } ?? managed.first { spaceIDs($0).contains(where: ownerSpaces.contains) }
    guard let display, let current = display["Current Space"] as? [String: Any],
          let activeID = (current["id64"] as? NSNumber)?.uint64Value else { return 0 }
    let ids = spaceIDs(display)
    guard let activeIndex = ids.firstIndex(of: activeID),
          let ownerIndex = ids.firstIndex(where: ownerSpaces.contains) else { return 0 }
    return ownerIndex < activeIndex ? -1 : (ownerIndex > activeIndex ? 1 : 0)
}

@_cdecl("ah_popup_flight_active")
func popupFlightActive(_ ownerNative: UnsafeRawPointer?,
                       _ frame: UnsafeMutablePointer<CGRect>,
                       _ work: UnsafeMutablePointer<CGRect>,
                       _ spaceDir: UnsafeMutablePointer<Int32>) -> UInt32 {
    spaceDir.pointee = 0
    let screens = NSScreen.screens
    guard let primary = screens.first else { return 0 }
    let top = primary.frame.maxY
    let screen = activeFlightScreen(screens, top: top)
    let displayID = flightDisplay(screen, top: top, frame: frame, work: work)
    if let ownerNative {
        let owner = Unmanaged<NSWindow>.fromOpaque(ownerNative).takeUnretainedValue()
        if (owner.screen ?? primary) == screen {
            spaceDir.pointee = spaceDirection(owner: owner, activeDisplayID: displayID)
        }
    }
    return displayID
}

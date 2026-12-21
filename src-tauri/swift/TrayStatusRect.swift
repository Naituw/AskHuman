import AppKit

// Main-thread weak reference to GUI Host's live status item so rect queries never clone
// Tauri's non-atomic TrayIcon handle across threads.
private weak var registeredStatusItem: NSStatusItem?

@_cdecl("ah_tray_status_register")
func registerTrayStatusItem(_ statusItemPtr: UnsafeRawPointer?) {
    registeredStatusItem = statusItemPtr.map {
        Unmanaged<NSStatusItem>.fromOpaque($0).takeUnretainedValue()
    }
}

@_cdecl("ah_tray_status_rect")
func trayStatusRect(_ outRect: UnsafeMutablePointer<Double>) -> Bool {
    guard let statusItem = registeredStatusItem,
          statusItem.isVisible,
          let button = statusItem.button,
          let window = button.window,
          let screen = window.screen,
          window.isVisible,
          window.occlusionState.contains(.visible) else { return false }

    let buttonRect = window.convertToScreen(button.convert(button.bounds, to: nil))
    guard buttonRect.width >= 1, buttonRect.height >= 1 else { return false }
    let mid = NSPoint(x: buttonRect.midX, y: buttonRect.midY)
    let frame = screen.frame
    guard frame.contains(mid) else { return false }

    if #available(macOS 12.0, *), screen.safeAreaInsets.top > 0 {
        let right = screen.auxiliaryTopRightArea ?? .zero
        let left = screen.auxiliaryTopLeftArea ?? .zero
        if right.width > 0 || left.width > 0 {
            guard (right.width > 0 && right.contains(mid)) ||
                  (left.width > 0 && left.contains(mid)) else { return false }
        }
    }

    guard let primaryHeight = NSScreen.screens.first?.frame.height else { return false }
    func topY(_ rect: NSRect) -> Double { primaryHeight - rect.maxY }

    outRect[0] = buttonRect.origin.x
    outRect[1] = topY(buttonRect)
    outRect[2] = buttonRect.width
    outRect[3] = buttonRect.height
    outRect[4] = frame.origin.x
    outRect[5] = topY(frame)
    outRect[6] = frame.width
    outRect[7] = frame.height
    return true
}

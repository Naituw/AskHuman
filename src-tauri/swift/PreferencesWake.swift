import AppKit

// The daemon can run without a settings window. Only subscribe once a folder is connected.
private var preferenceWakeObserver: NSObjectProtocol?

@_cdecl("ah_preferences_observe_wake")
public func observePreferencesWake(_ wake: @escaping @convention(c) () -> Void) {
    preferenceWakeObserver = NSWorkspace.shared.notificationCenter.addObserver(
        forName: NSWorkspace.didWakeNotification, object: nil, queue: nil
    ) { _ in wake() }
}

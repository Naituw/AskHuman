import Foundation

@_cdecl("ah_preferences_is_icloud")
public func isPreferencesCloud(_ path: UnsafePointer<CChar>) -> Bool {
    FileManager.default.isUbiquitousItem(at: URL(fileURLWithPath: String(cString: path)))
}

// Only called for a dataless item, on a blocking worker before the sync lock is acquired.
// Coordinate the read with iCloud so it starts when the provider has materialized the file.
@_cdecl("ah_preferences_download")
public func downloadPreferenceItem(_ path: UnsafePointer<CChar>) -> Bool {
    let url = URL(fileURLWithPath: String(cString: path))
    do {
        try FileManager.default.startDownloadingUbiquitousItem(at: url)
        let coordinator = NSFileCoordinator()
        let done = DispatchSemaphore(value: 0)
        let read = NSFileAccessIntent.readingIntent(with: url)
        coordinator.coordinate(with: [read], queue: OperationQueue()) { _ in
            done.signal()
        }
        guard done.wait(timeout: .now() + 45) == .success else {
            coordinator.cancel()
            return false
        }
        let status = try url.resourceValues(forKeys: [.ubiquitousItemDownloadingStatusKey])
        return status.ubiquitousItemDownloadingStatus == .current || status.ubiquitousItemDownloadingStatus == .downloaded
    } catch {
        return false
    }
}

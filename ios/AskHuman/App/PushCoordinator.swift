import Foundation
import Observation
import UIKit
import UserNotifications
import AHCore
import AHStore

/// Notification permission and the APNs device token. The token goes to the engine, which registers
/// it with the push relay and tells every paired Mac.
@MainActor
@Observable
final class PushCoordinator {
    enum Authorization: Equatable {
        case unknown, notDetermined, denied, authorized
    }

    private(set) var authorization: Authorization
    private(set) var urgentNotifications: Bool
    private(set) var timeSensitiveSetting: UNNotificationSetting
    private(set) var soundSetting: UNNotificationSetting
    private(set) var registrationError: String?

    @ObservationIgnored private let store: AppStore
    @ObservationIgnored private let vault: Vault
    @ObservationIgnored private let simulated: Bool

    init(store: AppStore, vault: Vault, simulated: Bool) {
        self.store = store
        self.vault = vault
        self.simulated = simulated
        authorization = simulated ? .authorized : .unknown
        urgentNotifications = vault.urgentNotifications
        timeSensitiveSetting = simulated ? .enabled : .notSupported
        soundSetting = simulated ? .enabled : .notSupported
    }

    func setUrgentNotifications(_ enabled: Bool) throws {
        try vault.setUrgentNotifications(enabled)
        urgentNotifications = enabled
    }

    /// Mirrors a local Keychain change made outside the settings UI (e.g. AppIntents / Focus Filter).
    func syncUrgentNotifications() {
        urgentNotifications = vault.urgentNotifications
    }

    /// Reads the current permission; registers for remote notifications when it is granted.
    func refreshAuthorization() async {
        guard !simulated else { return }
        let settings = await UNUserNotificationCenter.current().notificationSettings()
        timeSensitiveSetting = settings.timeSensitiveSetting
        soundSetting = settings.soundSetting
        switch settings.authorizationStatus {
        case .notDetermined: authorization = .notDetermined
        case .denied: authorization = .denied
        default:
            authorization = .authorized
            UIApplication.shared.registerForRemoteNotifications()
        }
    }

    /// Asks for permission (the first time only the system dialog appears).
    func requestAuthorization() async {
        guard !simulated else { return }
        _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .badge, .sound])
        await refreshAuthorization()
    }

    func openSystemSettings() {
        guard let url = URL(string: UIApplication.openNotificationSettingsURLString) else { return }
        UIApplication.shared.open(url)
    }

    func didRegister(token: Data) {
        registrationError = nil
        Task { await store.updatePushToken(token) }
    }

    func didFail(error: Error) {
        registrationError = error.localizedDescription
        Task { await store.updatePushToken(nil) }
    }

    /// The app icon mirrors the Inbox tab.
    func updateBadge(_ count: Int) {
        guard !simulated else { return }
        UNUserNotificationCenter.current().setBadgeCount(count) { _ in }
    }
}

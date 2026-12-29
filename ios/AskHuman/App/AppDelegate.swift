import UIKit
import UserNotifications
import AHCore

/// UIKit entry points SwiftUI has no equivalent for: the APNs token callbacks and the notification
/// center delegate (taps, and foreground presentation).
final class AppDelegate: NSObject, UIApplicationDelegate, @preconcurrency UNUserNotificationCenterDelegate {
    func application(_ application: UIApplication, supportedInterfaceOrientationsFor window: UIWindow?) -> UIInterfaceOrientationMask {
        guard WideBlockOrientation.isCompactPhone(window) else { return .all }
        return WideBlockOrientation.allowsLandscape ? .allButUpsideDown : .portrait
    }

    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        UNUserNotificationCenter.current().delegate = self
        IntentRuntime.registerIfNeeded()
        return true
    }

    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        Task { @MainActor in AppEnvironment.current?.push.didRegister(token: deviceToken) }
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error) {
        Task { @MainActor in AppEnvironment.current?.push.didFail(error: error) }
    }

    // Both delegate methods below are main-actor methods on purpose: Swift calls the system's completion
    // handler from the executor the method ran on, and UIKit insists on the main thread for it. As
    // `nonisolated` methods they finished on the cooperative pool, and tapping a notification crashed
    // the app (an assertion in `UIApplication`, seen on the iOS 27 simulator).

    /// A notification arrives while the app is open: the in-app banner already covers new requests,
    /// so only show the system one for something the inbox does not know. A request the inbox does
    /// not know here means the phone missed it, so the link to its Mac is looked into as well.
    @MainActor
    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        let content = notification.request.content
        let info = content.userInfo
        let presentation: UNNotificationPresentationOptions = content.interruptionLevel == .passive ? [.list] : [.banner, .list, .sound]
        guard let store = AppEnvironment.current?.store, let rid = info["rid"] as? String, let mac = info["mac"] as? String else {
            return presentation
        }
        let kind = info["kind"] as? String
        let known = store.coversNotification(macId: mac, rid: rid, kind: kind)
        if !known { store.noteUnknownRequest(macId: mac, rid: rid, kind: kind) }
        return known ? [] : presentation
    }

    /// The user tapped a notification: open the request or the Agent it is about. A request is often
    /// not on the phone yet at that moment, so its page starts from what the notification said.
    @MainActor
    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let content = response.notification.request.content
        let info = content.userInfo
        guard let rid = info["rid"] as? String, let mac = info["mac"] as? String else { return }
        let kind = info["kind"] as? String
        // A question's text is worth showing in its place; the news that a request was handled is not.
        let hint = kind != "resolved" && !content.title.isEmpty
            ? NotificationHint(title: content.title, subtitle: content.subtitle, body: content.body)
            : nil
        AppEnvironment.current?.store.openNotification(macId: mac, rid: rid, kind: kind, hint: hint)
    }
}

/// The app has one scene. Only the phone reader changes its orientation policy.
@MainActor
enum WideBlockOrientation {
    private(set) static var allowsLandscape = false

    private static var scene: UIWindowScene? {
        UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first { $0.keyWindow != nil }
    }

    static func isCompactPhone(_ window: UIWindow?) -> Bool {
        let traits = window?.traitCollection
        return UIDevice.current.userInterfaceIdiom == .phone &&
            !(traits?.horizontalSizeClass == .regular && traits?.verticalSizeClass == .regular)
    }

    static func setReaderOpen(_ open: Bool) {
        guard UIDevice.current.userInterfaceIdiom == .phone else { return }
        allowsLandscape = open
        guard let scene else { return }
        updateControllers(in: scene)
        if isCompactPhone(scene.keyWindow) {
            scene.requestGeometryUpdate(.iOS(interfaceOrientations: open ? .allButUpsideDown : .portrait))
        }
    }

    static func rotate() {
        guard let scene, isCompactPhone(scene.keyWindow) else { return }
        scene.requestGeometryUpdate(.iOS(interfaceOrientations: scene.effectiveGeometry.interfaceOrientation.isLandscape ? .portrait : .landscape))
    }

    private static func updateControllers(in scene: UIWindowScene) {
        var controller = scene.keyWindow?.rootViewController
        while let current = controller {
            current.setNeedsUpdateOfSupportedInterfaceOrientations()
            controller = current.presentedViewController
        }
    }
}

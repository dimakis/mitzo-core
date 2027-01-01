import UIKit
import UserNotifications
import Capacitor
import os

private let log = Logger(subsystem: "dev.mitzo.core", category: "push")

@UIApplicationMain
class AppDelegate: UIResponder, UIApplicationDelegate {

    var window: UIWindow?
    let watch = WatchRelay()
    lazy var answers = NotificationAnswers(relay: watch.relay)

    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        answers.start()
        watch.start { [answers] in answers.register(watchApp: $0) }
        return true
    }

    // The APNs device token, handed to the Capacitor push plugin, whose
    // `registration` event gives it to the client (src/native/push.ts).
    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        NotificationCenter.default.post(name: .capacitorDidRegisterForRemoteNotifications, object: deviceToken)
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error) {
        NotificationCenter.default.post(name: .capacitorDidFailToRegisterForRemoteNotifications, object: error)
    }

    /// A withdrawal from the gateway: a background push `{"withdraw": key}`
    /// removes the shown notification for that key. Native, because it must
    /// run while the app is in the background. Best effort: iOS may delay or
    /// drop background pushes, and sends none to an app the owner force-quit.
    func application(
        _ application: UIApplication,
        didReceiveRemoteNotification userInfo: [AnyHashable: Any],
        fetchCompletionHandler completionHandler: @escaping (UIBackgroundFetchResult) -> Void
    ) {
        guard let key = userInfo["withdraw"] as? String else {
            completionHandler(.noData)
            return
        }
        let center = UNUserNotificationCenter.current()
        center.getDeliveredNotifications { shown in
            let ids = shown
                .filter { ($0.request.content.userInfo["key"] as? String) == key }
                .map { $0.request.identifier }
            center.removeDeliveredNotifications(withIdentifiers: ids)
            log.info("withdrew \(ids.count, privacy: .public) notification(s)")
            completionHandler(ids.isEmpty ? .noData : .newData)
        }
    }

    func application(_ application: UIApplication,
                     configurationForConnecting connectingSceneSession: UISceneSession,
                     options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        let config = UISceneConfiguration(name: "Default Configuration",
                                          sessionRole: connectingSceneSession.role)
        config.delegateClass = SceneDelegate.self
        return config
    }
}

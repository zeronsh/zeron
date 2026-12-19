import UIKit
import UserNotifications

@MainActor
final class PushNotifications: NSObject, UNUserNotificationCenterDelegate {
    static let shared = PushNotifications()

    enum Kind: String, CaseIterable {
        case done, input, failed

        var title: String {
            switch self {
            case .done: "Run finished"
            case .input: "Waiting on your input"
            case .failed: "Run failed"
            }
        }
    }

    private weak var app: AppModel?
    private var token: String?
    private var pendingChat: String?
    var openChat: ((String) -> Bool)?

    private let defaults = UserDefaults.standard
    private static let enabledKey = "notifications.enabled"
    private static let askedKey = "notifications.asked"

    var enabled: Bool {
        get { defaults.object(forKey: Self.enabledKey) as? Bool ?? true }
        set {
            defaults.set(newValue, forKey: Self.enabledKey)
            Task { await self.sync() }
        }
    }

    func isOn(_ kind: Kind) -> Bool { defaults.object(forKey: "notifications.\(kind.rawValue)") as? Bool ?? true }

    func set(_ kind: Kind, _ on: Bool) {
        defaults.set(on, forKey: "notifications.\(kind.rawValue)")
        Task { await self.sync() }
    }

    private var prefs: PushPrefs { PushPrefs(done: isOn(.done), input: isOn(.input), failed: isOn(.failed)) }

    func install(app: AppModel) {
        self.app = app
        UNUserNotificationCenter.current().delegate = self
    }

    func signedIn() {
        Task {
            let settings = await UNUserNotificationCenter.current().notificationSettings()
            if Self.allowed(settings.authorizationStatus) {
                UIApplication.shared.registerForRemoteNotifications()
            }
        }
    }

    func askAfterFirstSession() {
        guard app?.isDemo == false, enabled, !defaults.bool(forKey: Self.askedKey) else { return }
        defaults.set(true, forKey: Self.askedKey)
        Task { _ = await self.requestPermission() }
    }

    @discardableResult
    func requestPermission() async -> Bool {
        let center = UNUserNotificationCenter.current()
        let status = await center.notificationSettings().authorizationStatus
        let granted: Bool
        if status == .notDetermined {
            granted = (try? await center.requestAuthorization(options: [.alert, .sound, .badge])) ?? false
        } else {
            granted = Self.allowed(status)
        }
        if granted { UIApplication.shared.registerForRemoteNotifications() }
        return granted
    }

    func authorizationStatus() async -> UNAuthorizationStatus {
        await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
    }

    private static func allowed(_ status: UNAuthorizationStatus) -> Bool {
        status == .authorized || status == .provisional || status == .ephemeral
    }

    func signingOut(client: CoreClient?) {
        token = nil
        if let client { Task.detached { try? await client.unregisterPushTarget() } }
        UIApplication.shared.unregisterForRemoteNotifications()
    }

    func didRegister(deviceToken: Data) {
        token = deviceToken.map { String(format: "%02x", $0) }.joined()
        Task { await sync() }
    }

    func didFailToRegister(_ error: Error) {
        NSLog("push registration failed: \(error)")
    }

    private func sync() async {
        guard let client = app?.client, app?.isDemo == false else { return }
        do {
            if enabled, let token {
                try await client.registerPushTarget(token: token, environment: Self.apnsEnvironment, prefs: prefs)
            } else if !enabled {
                try await client.unregisterPushTarget()
            }
        } catch {
            NSLog("push target sync failed: \(error)")
        }
    }

    static let apnsEnvironment: String = {
        #if targetEnvironment(simulator)
        return "sandbox"
        #else
        guard let url = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision"),
              let data = try? Data(contentsOf: url),
              let text = String(data: data, encoding: .isoLatin1)
        else { return "production" }
        return text.range(of: "<key>aps-environment</key>\\s*<string>development</string>", options: .regularExpression) != nil
            ? "sandbox" : "production"
        #endif
    }()

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([])
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let chatId = response.notification.request.content.userInfo["chatId"] as? String
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                if let chatId { self.open(chatId) }
            }
            completionHandler()
        }
    }

    private func open(_ chatId: String) {
        if openChat?(chatId) != true { pendingChat = chatId }
    }

    func shellReady() {
        guard let chat = pendingChat else { return }
        pendingChat = nil
        _ = openChat?(chat)
    }
}

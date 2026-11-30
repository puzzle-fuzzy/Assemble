import AssembleCore
import Foundation
import UserNotifications

/// 系统通知在本应用里的用法。正式运行是 `UNUserNotificationCenter`，测试给一个替身。
protocol NotificationScheduling: Sendable {
    func settings() async -> NotificationSettingsState
    /// 是否询问由模型决定；系统错误不冒充用户拒绝，申请后重新读设置。
    func requestAuthorization() async throws
    /// 保留系统里的全部请求；不能确定时刻的也占用待发名额。
    func pending() async -> [PendingSystemNotification]
    /// 排一条到点才响的。
    func schedule(_ notification: PlannedNotification, body: String) async throws
    /// 现在就响一条。
    func present(id: String, title: String, body: String) async throws
    func remove(_ ids: [String]) async
    func removeAll() async
}

struct SystemNotificationScheduler: NotificationScheduling {
    // 系统通知的中心不是可以跨线程交出去的东西，所以每次现取那个单例。
    private var center: UNUserNotificationCenter {
        UNUserNotificationCenter.current()
    }

    func settings() async -> NotificationSettingsState {
        let settings = await center.notificationSettings()
        return NotificationSettingsState(
            authorization: Self.authorization(settings.authorizationStatus),
            alert: Self.feature(settings.alertSetting),
            sound: Self.feature(settings.soundSetting),
            scheduledDelivery: Self.feature(settings.scheduledDeliverySetting)
        )
    }

    func requestAuthorization() async throws {
        _ = try await center.requestAuthorization(options: [.alert, .sound, .badge])
    }

    func pending() async -> [PendingSystemNotification] {
        await center.pendingNotificationRequests().map(Self.pending)
    }

    static func authorization(_ status: UNAuthorizationStatus) -> NotificationAuthorization {
        switch status {
        case .notDetermined: .notDetermined
        case .denied: .denied
        case .authorized: .authorized
        case .provisional: .provisional
        case .ephemeral: .ephemeral
        @unknown default: .unknown
        }
    }

    static func feature(_ setting: UNNotificationSetting) -> NotificationFeatureSetting {
        switch setting {
        case .enabled: .enabled
        case .disabled: .disabled
        case .notSupported: .notSupported
        @unknown default: .unknown
        }
    }

    static func pending(_ request: UNNotificationRequest) -> PendingSystemNotification {
        let date: Date?
        switch request.trigger {
        case let calendar as UNCalendarNotificationTrigger:
            date = calendar.nextTriggerDate()
        case let interval as UNTimeIntervalNotificationTrigger:
            date = interval.nextTriggerDate()
        default:
            date = nil
        }
        return PendingSystemNotification(
            id: request.identifier,
            nextTriggerAt: date.map { Int64($0.timeIntervalSince1970 * 1000) },
            repeats: request.trigger?.repeats ?? false
        )
    }

    func schedule(_ notification: PlannedNotification, body: String) async throws {
        let content = UNMutableNotificationContent()
        content.title = notification.title
        content.body = body
        content.sound = .default
        // 点开通知时按标识找回那一条：标识就是服务端通知的标识。
        content.userInfo = ["assemble.id": notification.id]

        let wait = notification.date.timeIntervalSinceNow
        // 该响的时刻就在眼前（或者刚过去几分钟）：一秒之后响，交给系统去合并。
        let trigger: UNNotificationTrigger = wait > 1
            ? UNTimeIntervalNotificationTrigger(timeInterval: wait, repeats: false)
            : UNTimeIntervalNotificationTrigger(timeInterval: 1, repeats: false)
        try await center.add(UNNotificationRequest(identifier: notification.id, content: content, trigger: trigger))
    }

    func present(id: String, title: String, body: String) async throws {
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.sound = .default
        content.userInfo = ["assemble.id": id]
        try await center.add(UNNotificationRequest(identifier: id, content: content, trigger: nil))
    }

    func remove(_ ids: [String]) async {
        center.removePendingNotificationRequests(withIdentifiers: ids)
    }

    func removeAll() async {
        center.removeAllPendingNotificationRequests()
    }
}

import Foundation

/// 本机观察只说明最近一次取得了什么，不能证明通知已经显示或被用户看过。
public struct PlannerSyncObservation: Equatable, Sendable {
    public var lastAppliedAt: Int64?
    public var refreshing: Bool
    public var lastError: PlannerSyncError?

    public init(lastAppliedAt: Int64? = nil, refreshing: Bool = false, lastError: PlannerSyncError? = nil) {
        self.lastAppliedAt = lastAppliedAt
        self.refreshing = refreshing
        self.lastError = lastError
    }
}

public enum PlannerSyncError: Equatable, Sendable {
    case fetchFailed
}

public enum NotificationAuthorization: Equatable, Sendable {
    case notDetermined, denied, authorized, provisional, ephemeral, unknown

    public var allowsRequests: Bool {
        switch self {
        case .authorized, .provisional, .ephemeral: true
        case .notDetermined, .denied, .unknown: false
        }
    }
}

public enum NotificationFeatureSetting: Equatable, Sendable {
    case enabled, disabled, notSupported, unknown
}

/// 授权与具体呈现方式分开：允许提交请求，不代表横幅和声音都已打开。
public struct NotificationSettingsState: Equatable, Sendable {
    public let authorization: NotificationAuthorization
    public let alert: NotificationFeatureSetting
    public let sound: NotificationFeatureSetting
    public let scheduledDelivery: NotificationFeatureSetting

    public init(
        authorization: NotificationAuthorization,
        alert: NotificationFeatureSetting = .unknown,
        sound: NotificationFeatureSetting = .unknown,
        scheduledDelivery: NotificationFeatureSetting = .unknown
    ) {
        self.authorization = authorization
        self.alert = alert
        self.sound = sound
        self.scheduledDelivery = scheduledDelivery
    }

    public var allowsRequests: Bool { authorization.allowsRequests }
}

public struct NotificationPermissionObservation: Equatable, Sendable {
    public let observedAt: Int64
    public let settings: NotificationSettingsState

    public init(observedAt: Int64, settings: NotificationSettingsState) {
        self.observedAt = observedAt
        self.settings = settings
    }
}

/// 无法推算触发时刻的请求也必须保留，否则待发总数会被低估。
public struct PendingSystemNotification: Equatable, Sendable {
    public let id: String
    public let nextTriggerAt: Int64?
    public let repeats: Bool

    public init(id: String, nextTriggerAt: Int64?, repeats: Bool = false) {
        self.id = id
        self.nextTriggerAt = nextTriggerAt
        self.repeats = repeats
    }
}

public struct NotificationPendingObservation: Equatable, Sendable {
    public let observedAt: Int64
    public let count: Int
    public let latestTriggerAt: Int64?
    public let undatedCount: Int
    public let repeatingCount: Int

    public init(observedAt: Int64, requests: [PendingSystemNotification]) {
        self.observedAt = observedAt
        count = requests.count
        latestTriggerAt = requests.compactMap(\.nextTriggerAt).max()
        undatedCount = requests.filter { $0.nextTriggerAt == nil }.count
        repeatingCount = requests.filter(\.repeats).count
    }
}

/// 成功数量只计本次实际成功的 add 请求；既有待发条目不冒充新请求，消失的条目也不推定漏发。
public struct NotificationSchedulingObservation: Equatable, Sendable {
    public let completedAt: Int64
    public let plannedCount: Int
    public let acceptedCount: Int
    public let failedCount: Int
    public let limited: Bool

    public init(completedAt: Int64, plannedCount: Int, acceptedCount: Int, failedCount: Int, limited: Bool) {
        self.completedAt = completedAt
        self.plannedCount = plannedCount
        self.acceptedCount = acceptedCount
        self.failedCount = failedCount
        self.limited = limited
    }
}

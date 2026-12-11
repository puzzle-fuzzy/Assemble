import Foundation

/// 私有随手记录。删除后的墓碑仍推进变更序号，正文由服务端清空。
public struct LifeCapture: Codable, Hashable, Sendable, Identifiable {
    public let id: String
    public let version: Int64
    public let sequence: Int64
    public let text: String
    public let recordedAt: WireTime
    public let occurredAt: WireTime?
    public let timezone: String
    public let createdAt: WireTime
    public let updatedAt: WireTime
    public let deletedAt: WireTime?
}

public struct LifeCaptureCreate: Codable, Hashable, Sendable {
    public let requestId: String
    public let text: String
    public let recordedAt: WireTime
    public let occurredAt: WireTime?
    public let timezone: String

    public init(requestId: String, text: String, recordedAt: WireTime, occurredAt: WireTime? = nil, timezone: String = "Asia/Shanghai") {
        self.requestId = requestId
        self.text = text
        self.recordedAt = recordedAt
        self.occurredAt = occurredAt
        self.timezone = timezone
    }
}

public struct LifeCaptureUpdate: Codable, Sendable {
    public let version: Int64
    public let text: String
    public let occurredAt: WireTime?

    public init(version: Int64, text: String, occurredAt: WireTime?) {
        self.version = version
        self.text = text
        self.occurredAt = occurredAt
    }
}

public struct LifeCapturePage: Codable, Hashable, Sendable {
    public let items: [LifeCapture]
    public let through: Int64
    public let nextAfter: Int64?
}

public enum LifeReviewStatus: String, Codable, Hashable, Sendable {
    case queued, running, completed, failed, invalidated
}

public struct LifeReview: Codable, Hashable, Sendable, Identifiable {
    public let id: String
    public let version: Int64
    public let slotDate: String
    public let manual: Bool
    public let dueAt: WireTime
    public let status: LifeReviewStatus
    public let attempt: UInt32
    public let inputThrough: Int64
    public let createdAt: WireTime
    public let updatedAt: WireTime
    public let errorCode: String?
}

public struct LifeReviewList: Codable, Hashable, Sendable {
    public let items: [LifeReview]
}

public enum LifeTaskStatus: String, Codable, Hashable, Sendable {
    case open, done
}

public struct LifeTaskContent: Codable, Hashable, Sendable {
    public let title: String
    public let notes: String?
    public let plannedDate: String?
    public let dueAt: WireTime?

    public init(title: String, notes: String?, plannedDate: String?, dueAt: WireTime?) {
        self.title = title
        self.notes = notes
        self.plannedDate = plannedDate
        self.dueAt = dueAt
    }
}

public struct LifeTask: Codable, Hashable, Sendable, Identifiable {
    public let id: String
    public let version: Int64
    public let status: LifeTaskStatus
    public let title: String
    public let notes: String?
    public let plannedDate: String?
    public let dueAt: WireTime?
    public let createdAt: WireTime
    public let updatedAt: WireTime

    public var content: LifeTaskContent {
        LifeTaskContent(title: title, notes: notes, plannedDate: plannedDate, dueAt: dueAt)
    }
}

public struct LifeTaskUpdate: Encodable, Sendable {
    public let version: Int64
    public let status: LifeTaskStatus
    public let title: String
    public let notes: String?
    public let plannedDate: String?
    public let dueAt: WireTime?

    public init(task: LifeTask, status: LifeTaskStatus) {
        version = task.version
        self.status = status
        title = task.title
        notes = task.notes
        plannedDate = task.plannedDate
        dueAt = task.dueAt
    }
}

public struct LifeTaskList: Codable, Hashable, Sendable {
    public let items: [LifeTask]
}

public struct LifeReminderContent: Codable, Hashable, Sendable {
    public let title: String
    public let dueAt: WireTime
    public let notes: String?

    public init(title: String, dueAt: WireTime, notes: String?) {
        self.title = title
        self.dueAt = dueAt
        self.notes = notes
    }
}

public struct LifeScheduleContent: Codable, Hashable, Sendable {
    public let title: String
    public let location: Location?
    public let startAt: ScheduleStart
    public let endAt: WireTime?
    public let `repeat`: Repeat
    public let repeatUntil: WireTime?
    public let remindBefore: UInt32?
    public let notes: String?
}

public enum LifeAction: Codable, Hashable, Sendable {
    case task(LifeTaskContent)
    case reminder(LifeReminderContent)
    case schedule(LifeScheduleContent)

    private enum Keys: String, CodingKey { case kind, content }
    private enum Kind: String, Codable { case task, reminder, schedule }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: Keys.self)
        switch try container.decode(Kind.self, forKey: .kind) {
        case .task: self = .task(try container.decode(LifeTaskContent.self, forKey: .content))
        case .reminder: self = .reminder(try container.decode(LifeReminderContent.self, forKey: .content))
        case .schedule: self = .schedule(try container.decode(LifeScheduleContent.self, forKey: .content))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: Keys.self)
        switch self {
        case let .task(content):
            try container.encode(Kind.task, forKey: .kind)
            try container.encode(content, forKey: .content)
        case let .reminder(content):
            try container.encode(Kind.reminder, forKey: .kind)
            try container.encode(content, forKey: .content)
        case let .schedule(content):
            try container.encode(Kind.schedule, forKey: .kind)
            try container.encode(content, forKey: .content)
        }
    }

    public var title: String {
        switch self {
        case let .task(value): value.title
        case let .reminder(value): value.title
        case let .schedule(value): value.title
        }
    }
}

public struct LifeFinding: Codable, Hashable, Sendable {
    public let text: String
    public let sourceIds: [String]
}

public struct LifeSuggestion: Codable, Hashable, Sendable {
    public let actionId: String
    public let sourceIds: [String]
    public let action: LifeAction
}

public struct LifeReviewResult: Codable, Hashable, Sendable {
    public let facts: [LifeFinding]
    public let suggestions: [LifeSuggestion]
    public let questions: [String]
}

public enum LifeProposalStatus: String, Codable, Hashable, Sendable {
    case pending, applied, dismissed, invalidated
}

public struct LifeProposal: Codable, Hashable, Sendable, Identifiable {
    public let id: String
    public let reviewId: String
    public let actionId: String
    public let version: Int64
    public let status: LifeProposalStatus
    public let action: LifeAction
}

public struct LifeReviewDetail: Codable, Hashable, Sendable {
    public let review: LifeReview
    public let result: LifeReviewResult?
    public let proposals: [LifeProposal]
}

public struct LifeProposalApplied: Codable, Hashable, Sendable {
    public let proposal: LifeProposal
    public let resourceKind: String
    public let resourceId: String
}

/// 只有同一固定水位的完整分页能替换列表；半批失败时保留上一份已确认视图。
public struct LifeCaptureAccumulator: Sendable {
    public private(set) var through: Int64?
    public private(set) var after: Int64 = 0
    private var records: [String: LifeCapture] = [:]
    public private(set) var complete = false

    public init() {}

    public mutating func append(_ page: LifeCapturePage) throws {
        guard !complete, page.through >= 0,
              through == nil || through == page.through,
              page.items.allSatisfy({ $0.sequence > after && $0.sequence <= page.through && $0.version > 0 }),
              page.items.map(\.sequence) == page.items.map(\.sequence).sorted(),
              Set(page.items.map(\.id)).count == page.items.count
        else { throw APIError.badResponse }
        if let next = page.nextAfter {
            guard next > after, next <= page.through, page.items.last?.sequence == next else { throw APIError.badResponse }
            after = next
        } else {
            complete = true
        }
        through = page.through
        for capture in page.items {
            if capture.deletedAt == nil { records[capture.id] = capture }
            else { records.removeValue(forKey: capture.id) }
        }
    }

    public var captures: [LifeCapture] {
        records.values.sorted {
            $0.recordedAt == $1.recordedAt ? $0.id < $1.id : $0.recordedAt > $1.recordedAt
        }
    }
}

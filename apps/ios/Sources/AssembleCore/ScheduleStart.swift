import Foundation

/// 日程独有的日期精度；普通时间、提醒和认证时间仍严格使用 WireTime。
public struct ScheduleStart: Codable, Hashable, Sendable {
    public let millis: Int64
    public let calendarDate: String?

    public init(at: WireTime) {
        millis = at.millis
        calendarDate = nil
    }

    public var date: Date { WireTime(millis: millis).date }

    public init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let text = try container.decode(String.self)
        if text.utf8.count == 10,
           let anchor = WireTime.parse("\(text)T00:00:00+08:00"),
           String(WireTime.format(anchor + 8 * 3_600_000).prefix(10)) == text {
            millis = anchor
            calendarDate = text
        } else if let at = WireTime.parse(text) {
            millis = at
            calendarDate = nil
        } else {
            throw DecodingError.dataCorruptedError(in: container, debugDescription: "invalid schedule date or time")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(calendarDate ?? WireTime.format(millis))
    }

    /// 日期排序锚点始终按业务日历回读，不随查看设备的时区改变。
    public static func day(of occurrence: Int64) -> String {
        String(WireTime.format(occurrence + 8 * 3_600_000).prefix(10))
    }
}

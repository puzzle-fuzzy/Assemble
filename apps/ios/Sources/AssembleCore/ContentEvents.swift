import Foundation

/// 和 Rust ContentResource 同名；只传资料类别，不在流中传私有正文。
public enum ContentResource: String, Codable, Sendable, CaseIterable {
    case drive, memos, media, mediaJobs, sharedText, planner, life
    case systemNotifications, sites, admin, devices, session
}

public enum ContentChange: Equatable, Sendable {
    case connected(deviceID: String)
    case changed(ContentResource)
}

/// 按字节限制单帧，防止没有换行的回应无限占用内存；心跳不触发业务读取。
public struct ContentEventDecoder: Sendable {
    public static let maxFrameBytes = AssembleAPI.maxBodyBytes
    private var line: [UInt8] = []
    private var data: [String] = []
    private var frameBytes = 0

    public init() {}

    public mutating func append(_ byte: UInt8) throws -> ContentChange? {
        frameBytes += 1
        guard frameBytes <= Self.maxFrameBytes else { throw APIError.tooLarge }
        guard byte == 10 else { line.append(byte); return nil }
        if line.last == 13 { line.removeLast() }
        guard let text = String(bytes: line, encoding: .utf8) else { throw APIError.badResponse }
        line.removeAll(keepingCapacity: true)
        if text.isEmpty {
            let payload = data.joined(separator: "\n")
            data.removeAll(keepingCapacity: true)
            frameBytes = 0
            guard !payload.isEmpty else { return nil }
            struct Envelope: Decodable { let type: String; let deviceId: String?; let resource: String? }
            let value = try JSONDecoder().decode(Envelope.self, from: Data(payload.utf8))
            switch value.type {
            case "hello":
                guard let device = value.deviceId else { throw APIError.badResponse }
                return .connected(deviceID: device)
            case "planner_changed": return .changed(.planner)
            case "content_changed":
                return value.resource.flatMap(ContentResource.init(rawValue:)).map(ContentChange.changed)
            default: return nil
            }
        }
        if text.hasPrefix("data:") {
            var value = String(text.dropFirst(5))
            if value.first == " " { value.removeFirst() }
            data.append(value)
        }
        return nil
    }
}

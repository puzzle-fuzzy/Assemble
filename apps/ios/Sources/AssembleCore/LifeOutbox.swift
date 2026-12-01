import CryptoKit
import Foundation

/// 发送前先保存的不可变意图。网络结果不明时重试同一个标识，不改正文或时间。
public enum LifeOutboxPayload: Codable, Hashable, Sendable {
    case capture(text: String, recordedAt: WireTime, timezone: String)
    case reminder(title: String, dueAt: WireTime, notes: String?)
}

public enum LifeOutboxFailure: String, Codable, Hashable, Sendable {
    case requestFailed
    case authenticationRequired
    case expiredReminder
}

public struct LifeOutboxItem: Codable, Hashable, Sendable, Identifiable {
    public let id: String
    public let payload: LifeOutboxPayload
    public let savedAt: WireTime
    public private(set) var attempts: Int
    public private(set) var failure: LifeOutboxFailure?

    public init(id: String, payload: LifeOutboxPayload, savedAt: WireTime) {
        self.id = id
        self.payload = payload
        self.savedAt = savedAt
        attempts = 0
        failure = nil
    }

    mutating func failed(_ failure: LifeOutboxFailure) {
        if attempts < Int.max { attempts += 1 }
        self.failure = failure
    }
}

/// 文件名只使用来源与账户的摘要；令牌不参与命名或落盘。
public struct LifeOutboxScope: Hashable, Sendable {
    public let key: String

    public init(origin: URL, accountID: String) {
        var spelling = origin.absoluteString
        while spelling.hasSuffix("/") { spelling.removeLast() }
        let data = Data((spelling + "\u{0}" + accountID).utf8)
        key = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }
}

public enum LifeOutboxError: Error, Equatable, Sendable {
    case invalidEntry
    case cannotRead
    case cannotWrite
    case corrupted
    case unsafeStorage
}

/// 每个账户单独持久化、串行修改。写盘失败时不回执已保存，也不覆盖损坏的旧记录。
public actor LifeOutbox {
    private let directory: URL
    private let fileManager = FileManager.default
    public static let textLimit = 100_000

    public init(directory: URL) {
        self.directory = directory
    }

    public static func validText(_ text: String, limit: Int = textLimit) -> Bool {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return !clean.isEmpty && clean.utf16.count <= limit && !clean.unicodeScalars.contains {
            $0.properties.generalCategory == .control && $0 != "\n" && $0 != "\r" && $0 != "\t"
        }
    }

    public static func validSingleLine(_ text: String) -> Bool {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return !clean.isEmpty && clean.utf16.count <= 200
            && !clean.unicodeScalars.contains { $0.properties.generalCategory == .control }
    }

    public func items(in scope: LifeOutboxScope) throws -> [LifeOutboxItem] {
        try read(scope).sorted { $0.savedAt == $1.savedAt ? $0.id < $1.id : $0.savedAt < $1.savedAt }
    }

    public func enqueue(
        _ payload: LifeOutboxPayload,
        in scope: LifeOutboxScope,
        at now: Int64,
        id: String = "life-ios-" + UUID().uuidString.lowercased()
    ) throws -> LifeOutboxItem {
        guard AssembleAPI.isID(id), id.utf8.count <= 128, Self.valid(payload) else { throw LifeOutboxError.invalidEntry }
        var items = try read(scope)
        if let existing = items.first(where: { $0.id == id }) {
            guard existing.payload == payload else { throw LifeOutboxError.invalidEntry }
            return existing
        }
        let item = LifeOutboxItem(id: id, payload: payload, savedAt: WireTime(millis: now))
        items.append(item)
        try write(items, scope)
        return item
    }

    public func acknowledge(_ id: String, in scope: LifeOutboxScope) throws {
        var items = try read(scope)
        guard items.contains(where: { $0.id == id }) else { return }
        items.removeAll { $0.id == id }
        try write(items, scope)
    }

    public func failed(_ id: String, with failure: LifeOutboxFailure, in scope: LifeOutboxScope) throws {
        var items = try read(scope)
        guard let index = items.firstIndex(where: { $0.id == id }) else { return }
        items[index].failed(failure)
        try write(items, scope)
    }

    private static func valid(_ payload: LifeOutboxPayload) -> Bool {
        switch payload {
        case let .capture(text, _, timezone):
            return validText(text) && timezone == "Asia/Shanghai"
        case let .reminder(title, _, notes):
            return validSingleLine(title) && (notes == nil || validText(notes!, limit: 4000))
        }
    }

    private struct Envelope: Codable {
        let version: Int
        let scope: String
        let items: [LifeOutboxItem]
    }

    private func file(_ scope: LifeOutboxScope) -> URL {
        directory.appendingPathComponent(scope.key + ".json", isDirectory: false)
    }

    private func plain(_ url: URL, directory: Bool) throws {
        let values = try url.resourceValues(forKeys: [.isDirectoryKey, .isRegularFileKey, .isSymbolicLinkKey])
        guard values.isSymbolicLink != true,
              directory ? values.isDirectory == true : values.isRegularFile == true
        else { throw LifeOutboxError.unsafeStorage }
    }

    private func read(_ scope: LifeOutboxScope) throws -> [LifeOutboxItem] {
        guard fileManager.fileExists(atPath: directory.path) else { return [] }
        do {
            try plain(directory, directory: true)
            try fileManager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
            let url = file(scope)
            // 不把悬空链接当作不存在，避免下一次原子替换覆盖意外对象。
            if !fileManager.fileExists(atPath: url.path) {
                let values = try? url.resourceValues(forKeys: [.isSymbolicLinkKey])
                if values?.isSymbolicLink == true { throw LifeOutboxError.unsafeStorage }
                return []
            }
            try plain(url, directory: false)
            let data = try Data(contentsOf: url)
            guard let envelope = try? JSONDecoder().decode(Envelope.self, from: data),
                  envelope.version == 1, envelope.scope == scope.key,
                  Set(envelope.items.map(\.id)).count == envelope.items.count,
                  envelope.items.allSatisfy({ AssembleAPI.isID($0.id) && $0.id.utf8.count <= 128 && Self.valid($0.payload) && $0.attempts >= 0 })
            else { throw LifeOutboxError.corrupted }
            return envelope.items
        } catch let error as LifeOutboxError {
            throw error
        } catch {
            throw LifeOutboxError.cannotRead
        }
    }

    private func write(_ items: [LifeOutboxItem], _ scope: LifeOutboxScope) throws {
        do {
            try fileManager.createDirectory(
                at: directory, withIntermediateDirectories: true,
                attributes: [.posixPermissions: 0o700]
            )
            try plain(directory, directory: true)
            let url = file(scope)
            if fileManager.fileExists(atPath: url.path) { try plain(url, directory: false) }
            let data = try JSONEncoder().encode(Envelope(version: 1, scope: scope.key, items: items))
            #if os(iOS)
            try data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            #else
            try data.write(to: url, options: [.atomic])
            #endif
            try fileManager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
        } catch let error as LifeOutboxError {
            throw error
        } catch {
            throw LifeOutboxError.cannotWrite
        }
    }
}

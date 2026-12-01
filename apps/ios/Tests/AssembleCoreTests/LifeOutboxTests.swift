import Foundation
import Testing
@testable import AssembleCore

struct LifeOutboxTests {
    let origin = URL(string: "https://assemble.example.test")!

    func temporary() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("life-outbox-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    @Test
    func persistedIntentSurvivesRestartAndAcknowledgment() async throws {
        let root = try temporary()
        defer { try? FileManager.default.removeItem(at: root) }
        let directory = root.appendingPathComponent("pending")
        let scope = LifeOutboxScope(origin: origin, accountID: "account-a")
        let first = LifeOutbox(directory: directory)
        let item = try await first.enqueue(
            .capture(text: "今天完成方案，明天发送。", recordedAt: WireTime(millis: 1_000), timezone: "Asia/Shanghai"),
            in: scope, at: 1_000
        )
        let restarted = LifeOutbox(directory: directory)
        let restored = try await restarted.items(in: scope)
        #expect(restored == [item])
        try await restarted.acknowledge(item.id, in: scope)
        let after = try await first.items(in: scope)
        #expect(after.isEmpty)
    }

    @Test
    func originAndAccountPartitionPendingContent() async throws {
        let root = try temporary()
        defer { try? FileManager.default.removeItem(at: root) }
        let box = LifeOutbox(directory: root)
        let first = LifeOutboxScope(origin: origin, accountID: "account-a")
        let second = LifeOutboxScope(origin: origin, accountID: "account-b")
        let elsewhere = LifeOutboxScope(origin: URL(string: "https://other.example.test")!, accountID: "account-a")
        _ = try await box.enqueue(.reminder(title: "十分钟后出门", dueAt: WireTime(millis: 600_000), notes: nil), in: first, at: 1)
        let a = try await box.items(in: first)
        let b = try await box.items(in: second)
        let c = try await box.items(in: elsewhere)
        #expect(a.count == 1)
        #expect(b.isEmpty && c.isEmpty)
        #expect(first == LifeOutboxScope(origin: URL(string: origin.absoluteString + "/")!, accountID: "account-a"))
    }

    @Test
    func retryPreservesTheImmutableRequestIdentityAndPayload() async throws {
        let root = try temporary()
        defer { try? FileManager.default.removeItem(at: root) }
        let box = LifeOutbox(directory: root)
        let scope = LifeOutboxScope(origin: origin, accountID: "account-a")
        let payload = LifeOutboxPayload.capture(text: "原始文字", recordedAt: WireTime(millis: 1), timezone: "Asia/Shanghai")
        let first = try await box.enqueue(payload, in: scope, at: 1, id: "stable-request")
        try await box.failed(first.id, with: .requestFailed, in: scope)
        let replayed = try await box.enqueue(payload, in: scope, at: 9, id: "stable-request")
        #expect(replayed.id == first.id && replayed.payload == first.payload && replayed.savedAt == first.savedAt)
        #expect(replayed.attempts == 1 && replayed.failure == .requestFailed)
        do {
            _ = try await box.enqueue(.capture(text: "不能悄悄换正文", recordedAt: WireTime(millis: 1), timezone: "Asia/Shanghai"), in: scope, at: 2, id: first.id)
            Issue.record("an existing request must not be reused for different text")
        } catch {
            #expect(error as? LifeOutboxError == .invalidEntry)
        }
        let items = try await box.items(in: scope)
        #expect(items.count == 1 && items[0].payload == payload)
    }

    @Test
    func acknowledgingOneEntryNeverRemovesAnother() async throws {
        let root = try temporary()
        defer { try? FileManager.default.removeItem(at: root) }
        let box = LifeOutbox(directory: root)
        let scope = LifeOutboxScope(origin: origin, accountID: "a")
        let payload = LifeOutboxPayload.capture(text: "同样文字也可能是两次记录", recordedAt: WireTime(millis: 1), timezone: "Asia/Shanghai")
        let a = try await box.enqueue(payload, in: scope, at: 1)
        let b = try await box.enqueue(payload, in: scope, at: 1)
        #expect(a.id != b.id)
        try await box.acknowledge(a.id, in: scope)
        let remaining = try await box.items(in: scope)
        #expect(remaining == [b])
    }

    @Test
    func corruptedDataIsPreservedInsteadOfBeingOverwritten() async throws {
        let root = try temporary()
        defer { try? FileManager.default.removeItem(at: root) }
        let scope = LifeOutboxScope(origin: origin, accountID: "a")
        let file = root.appendingPathComponent(scope.key + ".json")
        let broken = Data("damaged private storage".utf8)
        try broken.write(to: file)
        let box = LifeOutbox(directory: root)
        do {
            _ = try await box.enqueue(.capture(text: "新内容", recordedAt: WireTime(millis: 1), timezone: "Asia/Shanghai"), in: scope, at: 1)
            Issue.record("damaged pending content must not be overwritten")
        } catch {
            #expect(error as? LifeOutboxError == .corrupted)
        }
        #expect(try Data(contentsOf: file) == broken)
    }

    @Test
    func failedDiskWriteDoesNotReportAnEnqueuedEntry() async throws {
        let root = try temporary()
        defer { try? FileManager.default.removeItem(at: root) }
        let blocked = root.appendingPathComponent("not-a-directory")
        try Data("keep".utf8).write(to: blocked)
        let box = LifeOutbox(directory: blocked)
        do {
            _ = try await box.enqueue(.capture(text: "尚未保存", recordedAt: WireTime(millis: 1), timezone: "Asia/Shanghai"), in: LifeOutboxScope(origin: origin, accountID: "a"), at: 1)
            Issue.record("failed persistence must remain a failure")
        } catch {
            #expect(error is LifeOutboxError)
        }
        #expect(try Data(contentsOf: blocked) == Data("keep".utf8))
    }

    @Test
    func aSymlinkCannotReadOrReplaceAnotherAccountFile() async throws {
        let root = try temporary()
        defer { try? FileManager.default.removeItem(at: root) }
        let scope = LifeOutboxScope(origin: origin, accountID: "a")
        let external = root.appendingPathComponent("private-source")
        let sentinel = Data("must stay unchanged".utf8)
        try sentinel.write(to: external)
        try FileManager.default.createSymbolicLink(at: root.appendingPathComponent(scope.key + ".json"), withDestinationURL: external)
        let box = LifeOutbox(directory: root)
        do {
            _ = try await box.items(in: scope)
            Issue.record("a symbolic link is not pending storage")
        } catch {
            #expect(error as? LifeOutboxError == .unsafeStorage)
        }
        #expect(try Data(contentsOf: external) == sentinel)
    }

    @Test
    func privateFilesContainOnlyBusinessIntentAndUsePrivatePermissions() async throws {
        let root = try temporary()
        defer { try? FileManager.default.removeItem(at: root) }
        let box = LifeOutbox(directory: root)
        let scope = LifeOutboxScope(origin: origin, accountID: "account-a")
        _ = try await box.enqueue(.capture(text: "我的私人记录", recordedAt: WireTime(millis: 1), timezone: "Asia/Shanghai"), in: scope, at: 1)
        let file = root.appendingPathComponent(scope.key + ".json")
        let text = try String(contentsOf: file, encoding: .utf8)
        #expect(!text.contains("account-a") && !text.contains("Authorization") && !text.contains("token"))
        let mode = try FileManager.default.attributesOfItem(atPath: file.path)[.posixPermissions] as? NSNumber
        #expect(mode?.intValue == 0o600)
    }

    @Test
    func inputValidationRejectsEmptyOversizedAndControlText() {
        #expect(!LifeOutbox.validText(" \n "))
        #expect(!LifeOutbox.validText("secret\u{0}control"))
        #expect(!LifeOutbox.validText(String(repeating: "字", count: LifeOutbox.textLimit + 1)))
        #expect(LifeOutbox.validText("第一行\n第二行\t可以记录"))
    }
}

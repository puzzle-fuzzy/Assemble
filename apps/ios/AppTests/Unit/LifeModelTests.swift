import AssembleCore
import Foundation
import Testing
@testable import Assemble

private final class LifeURLProtocol: URLProtocol, @unchecked Sendable {
    struct Reply: Sendable {
        var status: Int = 200
        var json: String = #"{"items":[],"through":0,"nextAfter":null}"#
    }
    nonisolated(unsafe) static var respond: (@Sendable (URLRequest, Data?) -> Reply)?
    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        var body = request.httpBody
        if body == nil, let stream = request.httpBodyStream {
            stream.open()
            defer { stream.close() }
            var data = Data()
            var buffer = [UInt8](repeating: 0, count: 4096)
            while stream.hasBytesAvailable {
                let count = stream.read(&buffer, maxLength: buffer.count)
                guard count > 0 else { break }
                data.append(buffer, count: count)
            }
            body = data
        }
        let reply = Self.respond?(request, body) ?? Reply(status: 503, json: #"{"error":{"code":"UNAVAILABLE","message":"unavailable"}}"#)
        let response = HTTPURLResponse(url: request.url!, statusCode: reply.status, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "application/json"])!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(reply.json.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

private final class LifeRequests: @unchecked Sendable {
    let lock = NSLock()
    private var values: [(String?, String?, String?)] = []
    func add(_ request: URLRequest, _ body: Data?) {
        let object = body.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
        lock.lock()
        values.append((request.httpMethod, request.value(forHTTPHeaderField: "Authorization"), object?["requestId"] as? String))
        lock.unlock()
    }
    var posts: [(String?, String?, String?)] {
        lock.lock()
        defer { lock.unlock() }
        return values.filter { $0.0 == "POST" }
    }
}

@MainActor
private func waitForLife(_ condition: () -> Bool) async throws {
    let deadline = ContinuousClock.now.advanced(by: .seconds(5))
    while !condition() && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
    #expect(condition())
}

@MainActor
@Suite(.serialized)
struct LifeModelTests {
    let origin = URL(string: "https://life.example.test")!

    private func temporary() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("life-app-test-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func api() -> AssembleAPI {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [LifeURLProtocol.self]
        return AssembleAPI(origin: origin, session: AssembleAPI.makeSession(configuration: configuration))
    }

    private static func fixture(_ key: String, index: Int? = nil) -> String {
        let url = Bundle(for: AppModelBundle.self).url(forResource: "life", withExtension: "json", subdirectory: "Fixtures")!
        let object = try! JSONSerialization.jsonObject(with: Data(contentsOf: url)) as! [String: Any]
        let value = index.map { (object[key] as! [Any])[$0] } ?? object[key]!
        return String(data: try! JSONSerialization.data(withJSONObject: value), encoding: .utf8)!
    }

    nonisolated private static func empty(_ request: URLRequest) -> LifeURLProtocol.Reply {
        if request.url?.path == "/v1/life/captures" { return .init() }
        return .init(json: #"{"items":[]}"#)
    }

    @Test
    func failedUploadSurvivesReopeningAndRetriesTheSameRequest() async throws {
        let directory = try temporary()
        defer { try? FileManager.default.removeItem(at: directory) }
        let requests = LifeRequests()
        LifeURLProtocol.respond = { request, body in
            requests.add(request, body)
            if request.httpMethod == "POST" { return .init(status: 503, json: #"{"error":{"code":"UNAVAILABLE","message":"unavailable"}}"#) }
            return Self.empty(request)
        }
        let box = LifeOutbox(directory: directory)
        let first = LifeModel(api: api(), origin: origin, outbox: box, now: { 1_000 })
        first.activate(accountID: "a", token: "synthetic-a")
        try await waitForLife { first.lastSyncedAt != nil }
        #expect(await first.saveCapture("断网也保留原文"))
        try await waitForLife { first.pending.first?.failure == .requestFailed }
        let requestID = try #require(first.pending.first?.id)
        first.deactivate()
        let savedJSON = Self.fixture("capture")
        LifeURLProtocol.respond = { request, body in
            requests.add(request, body)
            if request.httpMethod == "POST" { return .init(json: savedJSON) }
            return Self.empty(request)
        }
        let restarted = LifeModel(api: api(), origin: origin, outbox: LifeOutbox(directory: directory), now: { 2_000 })
        restarted.activate(accountID: "a", token: "synthetic-a")
        try await waitForLife { restarted.lastSyncedAt != nil && restarted.pending.isEmpty }
        #expect(requests.posts.count >= 2)
        #expect(Set(requests.posts.compactMap { $0.2 }) == [requestID])
        restarted.deactivate()
    }

    @Test
    func switchingAccountsCannotSendThePreviousAccountsOutbox() async throws {
        let directory = try temporary()
        defer { try? FileManager.default.removeItem(at: directory) }
        let requests = LifeRequests()
        LifeURLProtocol.respond = { request, body in requests.add(request, body); return Self.empty(request) }
        let box = LifeOutbox(directory: directory)
        let first = LifeOutboxScope(origin: origin, accountID: "a")
        _ = try await box.enqueue(.capture(text: "只属于账户A", recordedAt: WireTime(millis: 1), timezone: "Asia/Shanghai"), in: first, at: 1, id: "request-a")
        let model = LifeModel(api: api(), origin: origin, outbox: box, now: { 2_000 })
        model.activate(accountID: "b", token: "synthetic-b")
        try await waitForLife { model.lastSyncedAt != nil }
        #expect(model.pending.isEmpty && model.captures.isEmpty)
        #expect(requests.posts.isEmpty)
        let retained = try await box.items(in: first)
        #expect(retained.count == 1 && retained[0].id == "request-a")
        model.deactivate()
    }

    @Test
    func staleFeedRestartsInsteadOfCombiningDifferentSnapshots() async throws {
        let directory = try temporary()
        defer { try? FileManager.default.removeItem(at: directory) }
        let pageOne = Self.fixture("capturePages", index: 0)
        let pageTwo = Self.fixture("capturePages", index: 1)
        let attempts = LockedLifeCounter()
        LifeURLProtocol.respond = { request, _ in
            if request.url?.path == "/v1/life/captures" {
                let after = URLComponents(url: request.url!, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "after" }?.value
                if after == "3" {
                    if attempts.increment() == 1 { return .init(status: 409, json: #"{"error":{"code":"LIFE_CURSOR_STALE","message":"stale"}}"#) }
                    return .init(json: pageTwo)
                }
                return .init(json: pageOne)
            }
            return Self.empty(request)
        }
        let model = LifeModel(api: api(), origin: origin, outbox: LifeOutbox(directory: directory), now: { 2_000 })
        model.activate(accountID: "a", token: "synthetic-a")
        try await waitForLife { model.lastSyncedAt != nil }
        #expect(model.captures.map(\.id) == ["capture-1"] && attempts.value == 2)
        model.deactivate()
    }

    @Test
    func aFailedRefreshKeepsTheLastConfirmedList() async throws {
        let directory = try temporary()
        defer { try? FileManager.default.removeItem(at: directory) }
        let one = Self.fixture("capturePages", index: 0)
        let two = Self.fixture("capturePages", index: 1)
        LifeURLProtocol.respond = { request, _ in
            if request.url?.path == "/v1/life/captures" {
                return .init(json: request.url?.query?.contains("after=3") == true ? two : one)
            }
            return Self.empty(request)
        }
        let model = LifeModel(api: api(), origin: origin, outbox: LifeOutbox(directory: directory), now: { 2_000 })
        model.activate(accountID: "a", token: "synthetic-a")
        try await waitForLife { model.lastSyncedAt != nil }
        let old = model.captures
        LifeURLProtocol.respond = { _, _ in .init(status: 503, json: #"{"error":{"code":"UNAVAILABLE","message":"unavailable"}}"#) }
        await model.refresh()
        #expect(model.captures == old && model.lastSyncedAt == 2_000 && model.problem != nil)
        model.deactivate()
    }

    @Test
    func anExpiredQueuedReminderIsNotCreatedLateOrForgotten() async throws {
        let directory = try temporary()
        defer { try? FileManager.default.removeItem(at: directory) }
        let requests = LifeRequests()
        LifeURLProtocol.respond = { request, body in requests.add(request, body); return Self.empty(request) }
        let box = LifeOutbox(directory: directory)
        let scope = LifeOutboxScope(origin: origin, accountID: "a")
        _ = try await box.enqueue(.reminder(title: "已经错过", dueAt: WireTime(millis: 500), notes: nil), in: scope, at: 1)
        let model = LifeModel(api: api(), origin: origin, outbox: box, now: { 1_000 })
        model.activate(accountID: "a", token: "synthetic-a")
        try await waitForLife { model.lastSyncedAt != nil }
        #expect(model.pending.count == 1 && model.pending[0].failure == .expiredReminder)
        await model.refresh()
        #expect(requests.posts.isEmpty && model.pending.count == 1)
        model.deactivate()
    }

    @Test
    func revokedSourceReadsReturnToTheExistingSessionFailureFlow() async throws {
        let directory = try temporary()
        defer { try? FileManager.default.removeItem(at: directory) }
        LifeURLProtocol.respond = { request, _ in
            if request.url?.path == "/v1/life/captures/one" {
                return .init(status: 401, json: #"{"error":{"code":"UNAUTHORIZED","message":"unauthorized"}}"#)
            }
            return Self.empty(request)
        }
        let model = LifeModel(api: api(), origin: origin, outbox: LifeOutbox(directory: directory), now: { 1_000 })
        var rejected = false
        model.authenticationFailed = { rejected = true; model.deactivate() }
        model.activate(accountID: "a", token: "synthetic-a")
        try await waitForLife { model.lastSyncedAt != nil }
        do { _ = try await model.capture("one"); Issue.record("revoked reads must fail") }
        catch { #expect(error as? APIError == .unauthorized) }
        #expect(rejected && model.captures.isEmpty && model.pending.isEmpty)
    }
}

private final class LockedLifeCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    func increment() -> Int { lock.lock(); defer { lock.unlock() }; count += 1; return count }
    var value: Int { lock.lock(); defer { lock.unlock() }; return count }
}

private final class AppModelBundle {}

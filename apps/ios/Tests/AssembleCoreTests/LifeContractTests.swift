import Foundation
import Testing
@testable import AssembleCore

struct LifeFixture: Decodable {
    let captureCreate: LifeCaptureCreate
    let captureUpdate: LifeCaptureUpdate
    let capture: LifeCapture
    let capturePages: [LifeCapturePage]
    let reviews: LifeReviewList
    let reviewDetails: [LifeReviewDetail]
    let tasks: LifeTaskList
    let proposalApplied: LifeProposalApplied
}

enum LifeFixtures {
    static let data: Data = try! Data(contentsOf: FixtureDirectory.url.appendingPathComponent("life.json"))
    static let wire: LifeFixture = try! JSONDecoder().decode(LifeFixture.self, from: data)

    static func json(_ key: String, index: Int? = nil) throws -> String {
        let root = try JSONSerialization.jsonObject(with: data) as! [String: Any]
        let value: Any
        if let index { value = (root[key] as! [Any])[index] }
        else { value = root[key]! }
        return String(data: try JSONSerialization.data(withJSONObject: value), encoding: .utf8)!
    }
}

struct LifeContractTests {
    @Test
    func rustGeneratedLifeSamplesDecodeWithAllStatesAndActions() throws {
        let fixture = LifeFixtures.wire
        #expect(fixture.capture.version == 2 && fixture.capture.timezone == "Asia/Shanghai")
        #expect(fixture.captureCreate.text == fixture.capture.text)
        #expect(Set(fixture.reviews.items.map(\.status)) == [.queued, .running, .completed, .failed, .invalidated])
        #expect(fixture.reviews.items.contains { $0.manual })
        let detail = try #require(fixture.reviewDetails.first)
        #expect(Set(detail.proposals.map(\.status)) == [.pending, .applied, .dismissed, .invalidated])
        #expect(detail.result?.facts.first?.sourceIds == [fixture.capture.id])
        let actions = try #require(detail.result).suggestions.map(\.action)
        #expect(actions.count == 3)
        for action in actions {
            let encoded = try JSONEncoder().encode(action)
            #expect(try JSONDecoder().decode(LifeAction.self, from: encoded) == action)
        }
        #expect(fixture.tasks.items.contains { $0.dueAt == nil })
        #expect(fixture.proposalApplied.proposal.status == .applied)
    }

    @Test
    func aCompleteFixedWatermarkFeedDoesNotRestoreTombstoneText() throws {
        var accumulator = LifeCaptureAccumulator()
        let pages = LifeFixtures.wire.capturePages
        try accumulator.append(pages[0])
        #expect(!accumulator.complete && accumulator.after == 3 && accumulator.through == 4)
        try accumulator.append(pages[1])
        #expect(accumulator.complete)
        #expect(accumulator.captures.map(\.id) == [LifeFixtures.wire.capture.id])
        #expect(accumulator.captures.allSatisfy { $0.deletedAt == nil })
    }

    @Test
    func malformedOrRepeatedPaginationIsRefusedWithoutBecomingComplete() throws {
        var accumulator = LifeCaptureAccumulator()
        try accumulator.append(LifeFixtures.wire.capturePages[0])
        do {
            try accumulator.append(LifeFixtures.wire.capturePages[0])
            Issue.record("a repeated page must not loop or silently become complete")
        } catch { #expect(error as? APIError == .badResponse) }
        #expect(!accumulator.complete)
        var json = try JSONSerialization.jsonObject(with: Data(LifeFixtures.json("capturePages", index: 1).utf8)) as! [String: Any]
        json["through"] = 99
        let changed = try JSONDecoder().decode(LifeCapturePage.self, from: JSONSerialization.data(withJSONObject: json))
        do {
            try accumulator.append(changed)
            Issue.record("pages from different watermarks must not be combined")
        } catch { #expect(error as? APIError == .badResponse) }
    }
}

/// 同属既有串行 API suite，避免两个测试同时改变 URLProtocol 的假服务端。
extension APITests {
    @Test
    func lifeCaptureCreateAndFixedCursorUseTheRustContract() async throws {
        let api = api(token: "synthetic-life-token")
        let json = try LifeFixtures.json("capture")
        StubServer.answer = { _, _ in .json(200, json) }
        let content = LifeFixtures.wire.captureCreate
        let capture = try await api.createLifeCapture(content)
        #expect(capture == LifeFixtures.wire.capture)
        let posted = try #require(StubServer.last())
        #expect(posted.url?.path == "/v1/life/captures" && posted.method == "POST")
        let input = try JSONDecoder().decode(LifeCaptureCreate.self, from: #require(posted.body))
        #expect(input == content)
        #expect(posted.headers["Authorization"] == "Bearer synthetic-life-token")
        let pageJSON = try LifeFixtures.json("capturePages", index: 1)
        StubServer.answer = { _, _ in .json(200, pageJSON) }
        let page = try await api.lifeCaptures(after: 3, through: 4, pageSize: 20)
        #expect(page.nextAfter == nil)
        let requested = try #require(StubServer.last())
        let query = URLComponents(url: requested.url!, resolvingAgainstBaseURL: false)?.queryItems
        #expect(query?.first { $0.name == "after" }?.value == "3")
        #expect(query?.first { $0.name == "through" }?.value == "4")
        #expect(query?.first { $0.name == "pageSize" }?.value == "20")
    }

    @Test
    func lifeDeletesUseObservedVersionAndReceiveATombstone() async throws {
        let api = api()
        let deleted = LifeFixtures.wire.capturePages[1].items[0]
        let body = String(data: try JSONEncoder().encode(deleted), encoding: .utf8)!
        StubServer.answer = { _, _ in .json(200, body) }
        let result = try await api.removeLifeCapture(deleted.id, version: 2)
        #expect(result.deletedAt != nil && result.text.isEmpty)
        let request = try #require(StubServer.last())
        #expect(request.method == "DELETE")
        let input = try JSONSerialization.jsonObject(with: #require(request.body)) as? [String: Int]
        #expect(input == ["version": 2])
    }

    @Test
    func immediateReminderCarriesTheStableHeaderWithoutPuttingItInTheBody() async throws {
        let api = api()
        let json = String(data: try JSONEncoder().encode(Fixtures.planner.reminders[0]), encoding: .utf8)!
        StubServer.answer = { _, _ in .json(200, json) }
        let content = LifeReminderContent(title: "十分钟后出门", dueAt: WireTime(millis: 600_000), notes: nil)
        _ = try await api.createImmediateReminder(content, requestId: "life-ios-stable")
        let request = try #require(StubServer.last())
        #expect(request.method == "POST" && request.url?.path == "/v1/reminders")
        #expect(request.headers["Idempotency-Key"] == "life-ios-stable")
        let input = try JSONSerialization.jsonObject(with: #require(request.body)) as! [String: Any]
        #expect(input["title"] as? String == content.title && input["requestId"] == nil)
        #expect(input["Authorization"] == nil)
    }

    @Test
    func proposalActionsAreExplicitAndBoundToVersionAndRequest() async throws {
        let api = api()
        let appliedJSON = try LifeFixtures.json("proposalApplied")
        StubServer.answer = { _, _ in .json(200, appliedJSON) }
        _ = try await api.applyLifeProposal("proposal-1", version: 2, requestId: "apply-stable")
        let request = try #require(StubServer.last())
        #expect(request.url?.path == "/v1/life/proposals/proposal-1/apply")
        let input = try JSONSerialization.jsonObject(with: #require(request.body)) as! [String: Any]
        #expect(input["version"] as? Int == 2 && input["requestId"] as? String == "apply-stable")
        let proposal = LifeFixtures.wire.reviewDetails[0].proposals.first { $0.status == .dismissed }!
        let dismissedJSON = String(data: try JSONEncoder().encode(proposal), encoding: .utf8)!
        StubServer.answer = { _, _ in .json(200, dismissedJSON) }
        let dismissed = try await api.dismissLifeProposal(proposal.id, version: proposal.version, requestId: "dismiss-stable")
        #expect(dismissed.status == .dismissed)
        #expect(StubServer.last()?.url?.path.hasSuffix("/dismiss") == true)
    }

    @Test
    func lifeTasksRetainOptionalDateInsteadOfCreatingMidnightTime() async throws {
        let api = api()
        let task = LifeFixtures.wire.tasks.items.first { $0.dueAt == nil }!
        let json = String(data: try JSONEncoder().encode(task), encoding: .utf8)!
        StubServer.answer = { _, _ in .json(200, json) }
        _ = try await api.updateLifeTask(task.id, content: LifeTaskUpdate(task: task, status: .done))
        let input = try JSONSerialization.jsonObject(with: #require(StubServer.last()?.body)) as! [String: Any]
        #expect(input["content"] == nil && input["dueAt"] == nil)
        #expect(input["title"] as? String == task.title && input["status"] as? String == "done")
    }

    @Test
    func lifeIdentifiersCannotChangeTheEndpointAndUnknownStatesFailDecoding() async throws {
        let api = api()
        do {
            _ = try await api.lifeCapture("../other-account")
            Issue.record("unsafe identifiers must be refused before network access")
        } catch { #expect(error as? APIError == .invalidRequest) }
        #expect(StubServer.received.isEmpty)
        let bad = try LifeFixtures.json("reviews").replacingOccurrences(of: "completed", with: "unknown-state")
        StubServer.answer = { _, _ in .json(200, bad) }
        do {
            _ = try await api.lifeReviews()
            Issue.record("unknown work states cannot be mistaken for success")
        } catch { #expect(error as? APIError == .badResponse) }
    }
}

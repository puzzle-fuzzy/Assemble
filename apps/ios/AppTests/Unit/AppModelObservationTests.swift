import AssembleCore
import Foundation
import Observation
import Testing
@testable import Assemble

/// 闸门只决定交错，不用睡眠推测异步工作到了哪一步。
private actor ModelGate {
    private var entered = false
    private var released = false
    private var entering: [CheckedContinuation<Void, Never>] = []
    private var paused: [CheckedContinuation<Void, Never>] = []

    func signal() {
        entered = true
        entering.forEach { $0.resume() }
        entering = []
    }

    func pause() async {
        signal()
        if !released {
            await withCheckedContinuation { paused.append($0) }
        }
    }

    func waitUntilEntered() async {
        if !entered {
            await withCheckedContinuation { entering.append($0) }
        }
    }

    func release() {
        released = true
        paused.forEach { $0.resume() }
        paused = []
    }
}

/// 回应在进闸门之前确定：后来改了服务端回答，也不能悄悄把旧请求变成新请求。
private actor ModelServer {
    private var answer: @Sendable (String, Data?) -> StubServer.Reply = { _, _ in .json(503, "{}") }
    private var gates: [String: [ModelGate]] = [:]
    private var paths: [String] = []

    func configure(_ answer: @escaping @Sendable (String, Data?) -> StubServer.Reply) {
        self.answer = answer
        gates = [:]
        paths = []
    }

    func gateNext(_ path: String, with gate: ModelGate) {
        gates[path, default: []].append(gate)
    }

    func reply(_ path: String, body: Data?) async -> StubServer.Reply {
        paths.append(path)
        let reply = answer(path, body)
        if var waiting = gates[path], !waiting.isEmpty {
            let gate = waiting.removeFirst()
            gates[path] = waiting
            await gate.pause()
        }
        return reply
    }

    func count(_ path: String) -> Int {
        paths.filter { $0 == path }.count
    }
}

private final class ModelURLProtocol: URLProtocol, @unchecked Sendable {
    static let server = ModelServer()
    private var loading: Task<Void, Never>?

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        let url = request.url!
        let path = url.path
        let body = request.httpBody
        loading = Task { @Sendable [self, url, path, body] in
            let reply = await Self.server.reply(path, body: body)
            guard !Task.isCancelled else { return }
            let response = HTTPURLResponse(
                url: url, statusCode: reply.status, httpVersion: "HTTP/1.1", headerFields: reply.headers
            )!
            client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
            client?.urlProtocol(self, didLoad: reply.body)
            client?.urlProtocolDidFinishLoading(self)
        }
    }

    override func stopLoading() { loading?.cancel() }
}

private enum ModelFailure: Error { case refused }

@MainActor
private final class ObservedScheduler: NotificationScheduling {
    var state = NotificationSettingsState(authorization: .authorized, alert: .enabled, sound: .enabled)
    var afterRequest = NotificationSettingsState(authorization: .authorized, alert: .enabled, sound: .enabled)
    var requestFails = false
    var failing: Set<String> = []
    var requests: [String: PendingSystemNotification] = [:]
    var presented: [String] = []
    var events: [String] = []
    var settingsCalls = 0
    var authorizationRequests = 0
    var nextSettingsGate: ModelGate?
    var nextPendingGate: ModelGate?
    var nextScheduleGate: ModelGate?
    var nextClearGate: ModelGate?
    var acceptedSignals: [String: ModelGate] = [:]
    let cleared = ModelGate()

    func settings() async -> NotificationSettingsState {
        settingsCalls += 1
        let observed = state
        let gate = nextSettingsGate
        nextSettingsGate = nil
        await gate?.pause()
        return observed
    }

    func requestAuthorization() async throws {
        authorizationRequests += 1
        if requestFails { throw ModelFailure.refused }
        state = afterRequest
    }

    func pending() async -> [PendingSystemNotification] {
        let observed = requests.values.sorted { $0.id < $1.id }
        let gate = nextPendingGate
        nextPendingGate = nil
        await gate?.pause()
        return observed
    }

    func schedule(_ notification: PlannedNotification, body: String) async throws {
        events.append("add-start:\(notification.id)")
        let gate = nextScheduleGate
        nextScheduleGate = nil
        await gate?.pause()
        if failing.contains(notification.id) { throw ModelFailure.refused }
        requests[notification.id] = PendingSystemNotification(id: notification.id, nextTriggerAt: notification.fireAt)
        events.append("add-accepted:\(notification.id)")
        await acceptedSignals[notification.id]?.signal()
    }

    func present(id: String, title: String, body: String) async throws {
        if failing.contains(id) { throw ModelFailure.refused }
        presented.append(id)
    }

    func remove(_ ids: [String]) async {
        for id in ids { requests[id] = nil }
    }

    func removeAll() async {
        events.append("clear-start")
        let gate = nextClearGate
        nextClearGate = nil
        await gate?.pause()
        requests = [:]
        events.append("clear-complete")
        await cleared.signal()
    }
}

private struct ObservedStore: SessionStoring {
    let base: MemorySessionStore
    let cleared = ModelGate()
    func load() throws -> SignedInSession? { try base.load() }
    func save(_ session: SignedInSession) throws { try base.save(session) }
    func clear() throws {
        try base.clear()
        Task { await cleared.signal() }
    }
}

@MainActor
private final class ModelWatch {
    private var completed = false
    private let ready: @MainActor () -> Bool
    private let continuation: CheckedContinuation<Void, Never>

    init(ready: @escaping @MainActor () -> Bool, continuation: CheckedContinuation<Void, Never>) {
        self.ready = ready
        self.continuation = continuation
    }

    func observe() {
        guard !completed else { return }
        let satisfied = withObservationTracking { ready() } onChange: {
            Task { @MainActor in self.observe() }
        }
        if satisfied {
            completed = true
            continuation.resume()
        }
    }
}

@MainActor
private func waitForModel(_ ready: @escaping @MainActor () -> Bool) async {
    if ready() { return }
    await withCheckedContinuation { ModelWatch(ready: ready, continuation: $0).observe() }
}

extension AppModelTests {
    private func observedModel(_ scheduler: ObservedScheduler, store: (any SessionStoring)? = nil) -> AppModel {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [ModelURLProtocol.self]
        return AppModel(
            origin: origin,
            api: AssembleAPI(origin: origin, session: AssembleAPI.makeSession(configuration: configuration)),
            store: store ?? self.store,
            scheduler: scheduler,
            deviceName: "测试的手机",
            now: { [clock] in clock.now },
            defaults: nil
        )
    }

    private func saveObservedSession() throws {
        let outcome = try JSONDecoder().decode(PairingOutcome.self, from: Data(Self.sessionJSON.utf8))
        try store.save(outcome.signedIn!)
    }

    private func serveObservedPlanner(_ planner: Planner = Sample.planner) async {
        let json = Sample.json(planner)
        await ModelURLProtocol.server.configure { path, _ in
            path == "/v1/planner" ? .json(200, json) : StubServer.Reply(status: 204)
        }
    }

    @Test
    func coldRestoreObservesPermissionAndPendingBeforeTheHeldHTTPResponseArrives() async throws {
        try saveObservedSession()
        await serveObservedPlanner()
        let scheduler = ObservedScheduler()
        scheduler.state = NotificationSettingsState(authorization: .denied, alert: .disabled, sound: .disabled)
        scheduler.requests["existing"] = PendingSystemNotification(id: "existing", nextTriggerAt: clock.now + 1_000)
        let http = ModelGate()
        await ModelURLProtocol.server.gateNext("/v1/planner", with: http)
        let model = observedModel(scheduler)
        let restoring = Task { await model.restore() }
        await http.waitUntilEntered()
        #expect(model.planner == nil && model.plannerSync.lastAppliedAt == nil)
        #expect(model.plannerSync.refreshing)
        #expect(model.permissionObservation?.settings.authorization == .denied)
        #expect(model.permissionObservation?.observedAt == clock.now)
        #expect(model.pendingObservation?.count == 1)
        #expect(model.pendingObservation?.observedAt == clock.now)
        #expect(scheduler.authorizationRequests == 0)
        await http.release()
        await restoring.value
    }

    @Test
    func syncObservationKeepsTheListOnFailureAndDatesEveryAcceptedResponseLocally() async throws {
        try saveObservedSession()
        await serveObservedPlanner()
        let scheduler = ObservedScheduler()
        let model = observedModel(scheduler)
        await model.restore()
        let old = model.planner
        let first = clock.now
        #expect(model.plannerSync == PlannerSyncObservation(lastAppliedAt: first))
        clock.now += 5_000
        await ModelURLProtocol.server.configure { _, _ in .json(503, "{}") }
        await model.refresh()
        #expect(model.planner == old)
        #expect(model.plannerSync == PlannerSyncObservation(lastAppliedAt: first, lastError: .fetchFailed))
        #expect(model.problem == nil, "名单读取错误只由同步观察呈现")
        #expect(model.permissionObservation?.observedAt == clock.now)
        #expect(model.pendingObservation?.observedAt == clock.now)
        #expect(!model.notificationsRefreshing)
        clock.now += 5_000
        await serveObservedPlanner()
        await model.refresh()
        #expect(model.planner == old)
        #expect(model.plannerSync == PlannerSyncObservation(lastAppliedAt: clock.now), "相同内容也有新的接收时间")
    }

    @Test
    func everyForegroundRechecksRealSettingsEvenWhenTheNetworkFailsWithoutRequestingPermission() async throws {
        try saveObservedSession()
        await serveObservedPlanner()
        let scheduler = ObservedScheduler()
        let model = observedModel(scheduler)
        await model.setReminders(enabled: true)
        await model.restore()
        scheduler.state = NotificationSettingsState(authorization: .denied)
        clock.now += 1_000
        let before = scheduler.settingsCalls
        await ModelURLProtocol.server.configure { _, _ in .json(503, "{}") }
        await model.didBecomeActive()
        model.didEnterBackground()
        #expect(scheduler.settingsCalls == before + 2)
        #expect(model.permissionObservation?.settings.authorization == .denied)
        #expect(model.remindersEnabled, "系统设置变化保留用户的开关意图")
        #expect(!model.notificationsAllowed && model.remindersDenied)
        for authorization in [NotificationAuthorization.provisional, .ephemeral] {
            scheduler.state = NotificationSettingsState(authorization: authorization)
            clock.now += 1_000
            await model.didBecomeActive()
            model.didEnterBackground()
            #expect(model.permissionObservation?.settings.authorization == authorization)
            #expect(model.notificationsAllowed && !model.remindersDenied && model.remindersEnabled)
        }
        #expect(scheduler.authorizationRequests == 0)
    }

    @Test
    func onlyAnExplicitUserOnRequestsPermissionAndAnExceptionIsNotReportedAsDenial() async throws {
        try saveObservedSession()
        await serveObservedPlanner()
        let scheduler = ObservedScheduler()
        scheduler.state = NotificationSettingsState(authorization: .notDetermined)
        let model = observedModel(scheduler)
        await model.restore()
        #expect(scheduler.authorizationRequests == 0)
        scheduler.requestFails = true
        let before = scheduler.settingsCalls
        await model.setReminders(enabled: true)
        #expect(scheduler.authorizationRequests == 1)
        #expect(scheduler.settingsCalls == before + 2, "异常后也重读实际设置")
        #expect(model.permissionObservation?.settings.authorization == .notDetermined)
        #expect(model.problem == Words.notificationPermissionRequestFailed)
        #expect(!model.remindersEnabled)
        scheduler.requestFails = false
        scheduler.afterRequest = NotificationSettingsState(authorization: .provisional)
        await model.setReminders(enabled: true)
        #expect(scheduler.authorizationRequests == 2)
        #expect(model.permissionObservation?.settings.authorization == .provisional)
        #expect(model.notificationsAllowed && model.remindersEnabled)
        #expect(model.problem == nil)
    }

    @Test
    func schedulingReportsPartialAddAndImmediateRequestFailuresWithoutInferringQueueCoverage() async throws {
        try saveObservedSession()
        await serveObservedPlanner()
        let scheduler = ObservedScheduler()
        let model = observedModel(scheduler)
        await model.restore()
        scheduler.failing = ["n-r-soon", "n-late"]
        await model.setReminders(enabled: true)
        let count = NotificationPlan.summary(in: Sample.planner, now: clock.now).items.count
        #expect(model.schedulingObservation?.plannedCount == count)
        #expect(model.schedulingObservation?.acceptedCount == count - 1)
        #expect(model.schedulingObservation?.failedCount == 1)
        #expect(model.pendingObservation?.count == scheduler.requests.count)
        await serveObservedPlanner(Sample.plannerWithAFreshNotification)
        clock.now += 1_000
        await model.refresh()
        #expect(model.schedulingObservation?.failedCount == 2, "重试失败的未来请求和补弹请求都计入")
        #expect(model.schedulingObservation?.acceptedCount == 0, "既有待发请求不算本次新接受")
        #expect(model.plannerSync.lastError == nil, "排程失败不是名单同步失败")
    }

    @Test
    func pendingObservationKeepsUndatedAndRepeatingRequestsAndCanShrinkNaturally() async throws {
        try saveObservedSession()
        await serveObservedPlanner()
        let scheduler = ObservedScheduler()
        scheduler.state = NotificationSettingsState(authorization: .denied)
        scheduler.requests = [
            "one": PendingSystemNotification(id: "one", nextTriggerAt: clock.now + 1_000),
            "unknown": PendingSystemNotification(id: "unknown", nextTriggerAt: nil),
            "repeat": PendingSystemNotification(id: "repeat", nextTriggerAt: clock.now + 2_000, repeats: true),
        ]
        let model = observedModel(scheduler)
        await model.restore()
        #expect(model.pendingObservation?.count == 3)
        #expect(model.pendingObservation?.undatedCount == 1)
        #expect(model.pendingObservation?.repeatingCount == 1)
        #expect(model.pendingObservation?.latestTriggerAt == clock.now + 2_000)
        scheduler.requests["repeat"] = nil
        clock.now += 3_000
        await model.refresh()
        #expect(model.pendingObservation?.count == 2)
        #expect(model.pendingObservation?.observedAt == clock.now)
        #expect(model.schedulingObservation == nil, "待发减少不伪造排程失败或交付结果")
    }

    @Test
    func staleSettingsAndPendingCompletionsCannotRestoreObservationsAfterLogout() async throws {
        for pauseSettings in [true, false] {
            try saveObservedSession()
            await serveObservedPlanner()
            let scheduler = ObservedScheduler()
            let recordingStore = ObservedStore(base: store)
            let model = observedModel(scheduler, store: recordingStore)
            await model.restore()
            let gate = ModelGate()
            if pauseSettings { scheduler.nextSettingsGate = gate } else { scheduler.nextPendingGate = gate }
            let old = Task { await model.refresh() }
            await gate.waitUntilEntered()
            let logout = Task { await model.signOut() }
            await recordingStore.cleared.waitUntilEntered()
            #expect(model.phase == .signedOut)
            #expect(model.plannerSync == PlannerSyncObservation())
            #expect(model.permissionObservation == nil && model.pendingObservation == nil)
            await gate.release()
            await old.value
            await logout.value
            #expect(model.permissionObservation == nil && model.pendingObservation == nil && model.schedulingObservation == nil)
            #expect(!model.notificationsRefreshing)
        }
    }

    @Test
    func logoutWaitsForTheOldAddAndCleanupBeforeReturning() async throws {
        try saveObservedSession()
        await serveObservedPlanner()
        let scheduler = ObservedScheduler()
        let recordingStore = ObservedStore(base: store)
        let model = observedModel(scheduler, store: recordingStore)
        await model.setReminders(enabled: true)
        let add = ModelGate()
        scheduler.nextScheduleGate = add
        let restoring = Task { await model.restore() }
        await add.waitUntilEntered()
        let clear = ModelGate()
        scheduler.nextClearGate = clear
        var returned = false
        let logout = Task { await model.signOut(); returned = true }
        await recordingStore.cleared.waitUntilEntered()
        #expect(!returned, "服务端确认后还必须等本机通知清理")
        #expect(model.phase == .signedOut)
        await add.release()
        await clear.waitUntilEntered()
        #expect(!returned)
        #expect(!scheduler.requests.isEmpty, "旧add确实已经被系统接受，测试不能靠丢弃结果蒙混")
        let readback = ModelGate()
        scheduler.nextPendingGate = readback
        await clear.release()
        await readback.waitUntilEntered()
        #expect(!returned, "移除返回后仍等本次队列读回结束")
        await readback.release()
        await logout.value
        await restoring.value
        #expect(returned && scheduler.requests.isEmpty)
        #expect(scheduler.events.last == "clear-complete")
        #expect(model.schedulingObservation == nil && model.pendingObservation == nil)
    }

    @Test
    func aNormalRefreshCannotDropAnExplicitOffWaitingForSettings() async throws {
        try saveObservedSession()
        await serveObservedPlanner()
        let scheduler = ObservedScheduler()
        let model = observedModel(scheduler)
        await model.restore()
        await model.setReminders(enabled: true)
        #expect(!scheduler.requests.isEmpty)
        clock.now += 1_000
        let http = ModelGate()
        await ModelURLProtocol.server.gateNext("/v1/planner", with: http)
        let refreshing = Task { await model.refresh() }
        await http.waitUntilEntered()
        let settings = ModelGate()
        scheduler.nextSettingsGate = settings
        let off = Task { await model.setReminders(enabled: false) }
        await settings.waitUntilEntered()
        await http.release()
        let applied = clock.now
        await waitForModel { model.plannerSync.lastAppliedAt == applied && !model.plannerSync.refreshing }
        await settings.release()
        await off.value
        await refreshing.value
        #expect(!model.remindersEnabled)
        #expect(scheduler.requests.isEmpty, "较新的普通观察不能取消明确关闭的系统清理")
        #expect(model.pendingObservation?.count == 0)
    }

    @Test
    func oldAddThenLogoutCleanupThenNewOwnerScheduleAreSerialized() async throws {
        try saveObservedSession()
        await serveObservedPlanner()
        let scheduler = ObservedScheduler()
        let recordingStore = ObservedStore(base: store)
        let model = observedModel(scheduler, store: recordingStore)
        await model.setReminders(enabled: true)
        let add = ModelGate()
        scheduler.nextScheduleGate = add
        let restoring = Task { await model.restore() }
        await add.waitUntilEntered()
        let logout = Task { await model.signOut() }
        await recordingStore.cleared.waitUntilEntered()

        let source = try #require(Sample.planner.reminders.first { $0.id == "r-soon" })
        var row = try #require(try JSONSerialization.jsonObject(with: JSONEncoder().encode(source)) as? [String: Any])
        row["id"] = "new-owner"
        row["title"] = "新账户的提醒"
        let reminder = try JSONDecoder().decode(Reminder.self, from: JSONSerialization.data(withJSONObject: row))
        let fresh = Sample.json(Planner(revision: Sample.planner.revision, schedules: [], reminders: [reminder], notifications: []))
        let session = Self.sessionJSON.replacingOccurrences(of: "\"u1\"", with: "\"u2\"")
            .replacingOccurrences(of: "\"d1\"", with: "\"d2\"")
        await ModelURLProtocol.server.configure { path, _ in
            switch path {
            case "/v1/pairing/claim": .json(200, #"{"confirmationCode":"123456","expiresAt":"2026-11-27T01:03:00.000Z"}"#)
            case "/v1/pairing/finish": .json(200, session)
            case "/v1/planner": .json(200, fresh)
            default: StubServer.Reply(status: 204)
            }
        }
        let accepted = ModelGate()
        scheduler.acceptedSignals["n-new-owner"] = accepted
        model.beginPairing(with: "assemble://pair?ticket=abcdefghijklmnopqrstuvwxyz0123456789-_ABCDE")
        await waitForModel { model.account?.id == "u2" }
        #expect(!scheduler.events.contains("clear-complete"), "旧add还在途，清理不能越过它")
        await add.release()
        await accepted.waitUntilEntered()
        await logout.value
        await restoring.value
        await waitForModel { model.pendingObservation?.count == 1 && !model.notificationsRefreshing }
        model.didEnterBackground()
        let clear = try #require(scheduler.events.firstIndex(of: "clear-complete"))
        let newAdd = try #require(scheduler.events.firstIndex(of: "add-start:n-new-owner"))
        #expect(clear < newAdd)
        #expect(Set(scheduler.requests.keys) == ["n-new-owner"])
        #expect(model.account?.id == "u2")
        #expect(model.plannerSync.lastError == nil)
    }

    @Test
    func aWriteThatSucceededKeepsItsResultWhenTheRequiredReadFails() async throws {
        try saveObservedSession()
        await serveObservedPlanner()
        let scheduler = ObservedScheduler()
        let model = observedModel(scheduler)
        await model.restore()
        let old = model.planner
        let before = model.plannerSync.lastAppliedAt
        await ModelURLProtocol.server.configure { path, _ in
            path == "/v1/planner" ? .json(503, "{}") : StubServer.Reply(status: 204)
        }
        await model.markAllRead()
        #expect(await ModelURLProtocol.server.count("/v1/notifications/read-all") == 1)
        #expect(model.problem == nil)
        #expect(model.planner == old)
        #expect(model.plannerSync.lastAppliedAt == before && model.plannerSync.lastError == .fetchFailed)
    }
}

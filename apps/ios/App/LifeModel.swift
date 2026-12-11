import AssembleCore
import Foundation
import Observation

/// 生活记录独立编排。会话代次阻止旧账户的请求更新新账户，待传资料始终使用原作用域。
@MainActor
@Observable
final class LifeModel {
    private let api: AssembleAPI
    private let origin: URL
    private let outbox: LifeOutbox?
    private let now: @Sendable () -> Int64
    private var client: AssembleAPI?
    private var scope: LifeOutboxScope?
    private var generation = UUID()
    private var revision = 0
    private var refreshTask: Task<Void, Never>?
    private var retryTask: Task<Void, Never>?
    private var retryAttempt = 0
    private var refreshQueued = false
    private var foreground = true

    var authenticationFailed: (@MainActor () async -> Void)?
    var plannerChanged: (@MainActor () async -> Void)?
    private(set) var captures: [LifeCapture] = []
    private(set) var pending: [LifeOutboxItem] = []
    private(set) var reviews: [LifeReview] = []
    private(set) var tasks: [LifeTask] = []
    private(set) var refreshing = false
    private(set) var changing = false
    private(set) var problem: String?
    private(set) var lastSyncedAt: Int64?
    private(set) var contentRevision = 0

    var available: Bool { outbox != nil }

    init(api: AssembleAPI, origin: URL, outbox: LifeOutbox?, now: @escaping @Sendable () -> Int64) {
        self.api = api
        self.origin = origin
        self.outbox = outbox
        self.now = now
    }

    func activate(accountID: String, token: String) {
        deactivate()
        foreground = true
        client = api.signedIn(as: token)
        scope = LifeOutboxScope(origin: origin, accountID: accountID)
        refreshSoon()
    }

    func deactivate() {
        generation = UUID()
        retryTask?.cancel()
        retryTask = nil
        retryAttempt = 0
        refreshTask?.cancel()
        refreshTask = nil
        client = nil
        scope = nil
        captures = []
        pending = []
        reviews = []
        tasks = []
        problem = nil
        refreshing = false
        changing = false
        lastSyncedAt = nil
        refreshQueued = false
    }

    func pause() {
        foreground = false
        retryTask?.cancel()
        retryTask = nil
        refreshTask?.cancel()
        refreshTask = nil
    }

    func resume() {
        foreground = true
        refreshSoon()
    }

    func refreshSoon() {
        guard foreground, available, client != nil else { return }
        retryTask?.cancel()
        retryTask = nil
        if refreshing || refreshTask != nil {
            refreshQueued = true
            return
        }
        let mine = generation
        refreshTask = Task { [weak self] in
            await self?.refresh()
            guard let self, mine == self.generation else { return }
            self.refreshTask = nil
            if self.refreshQueued { self.refreshSoon() }
            else if self.problem != nil { self.retryRefresh(mine: mine) }
            else { self.retryAttempt = 0 }
        }
    }

    private func retryRefresh(mine: UUID) {
        guard foreground, mine == generation else { return }
        let delay = min(pow(2, Double(retryAttempt)), 30)
        retryAttempt = min(retryAttempt + 1, 5)
        retryTask = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(delay)) } catch { return }
            guard let self, mine == self.generation, self.foreground else { return }
            self.retryTask = nil
            self.refreshSoon()
        }
    }

    /// 刷新先尝试待传，再取同一固定水位的完整记录。失败时保留旧视图和待传原件。
    func refresh() async {
        guard foreground, let client, let scope, let outbox else { return }
        guard !refreshing else { refreshQueued = true; return }
        let mine = generation
        refreshing = true
        defer { if mine == generation { refreshing = false } }
        repeat {
            refreshQueued = false
            let readRevision = revision
            do {
                let savedPending = try await outbox.items(in: scope)
                guard mine == generation else { return }
                pending = savedPending
                await flush(pending, client: client, scope: scope, box: outbox, mine: mine)
                guard mine == generation else { return }
                var accumulator = LifeCaptureAccumulator()
                var staleRetries = 0
                while !accumulator.complete {
                    do {
                        let page = try await client.lifeCaptures(after: accumulator.after, through: accumulator.through)
                        guard mine == generation else { return }
                        try accumulator.append(page)
                    } catch let error as APIError where error == .http(status: 409, code: "LIFE_CURSOR_STALE") && staleRetries < 2 {
                        staleRetries += 1
                        accumulator = LifeCaptureAccumulator()
                    }
                }
                let reviewList = try await client.lifeReviews()
                let taskList = try await client.lifeTasks()
                guard mine == generation else { return }
                guard readRevision == revision else { refreshQueued = true; continue }
                captures = accumulator.captures
                reviews = reviewList.items.sorted { $0.dueAt > $1.dueAt }
                tasks = taskList.items.sorted {
                    $0.status == $1.status ? $0.createdAt > $1.createdAt : $0.status == .open
                }
                lastSyncedAt = now()
                contentRevision &+= 1
                if pending.isEmpty { problem = nil }
            } catch {
                guard mine == generation else { return }
                await handle(error)
                return
            }
        } while refreshQueued && mine == generation && !Task.isCancelled
    }

    /// 只回执本机落盘；真正创建成功由服务器回读确认。
    func saveCapture(_ text: String) async -> Bool {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard LifeOutbox.validText(clean), let scope, let outbox, client != nil else {
            problem = Words.lifeInvalidText
            return false
        }
        let mine = generation
        do {
            let instant = now()
            _ = try await outbox.enqueue(.capture(text: clean, recordedAt: WireTime(millis: instant), timezone: "Asia/Shanghai"), in: scope, at: instant)
            let items = try await outbox.items(in: scope)
            guard mine == generation else { return false }
            pending = items
            problem = nil
            refreshSoon()
            return true
        } catch {
            guard mine == generation else { return false }
            problem = Words.lifeLocalStorageFailed
            return false
        }
    }

    func saveImmediateReminder(title: String, dueAt: Date, notes: String) async -> Bool {
        let clean = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let detail = notes.trimmingCharacters(in: .whitespacesAndNewlines)
        let due = Int64(dueAt.timeIntervalSince1970 * 1000)
        guard LifeOutbox.validSingleLine(clean), due > now(), detail.isEmpty || LifeOutbox.validText(detail, limit: 4000),
              let scope, let outbox, client != nil else {
            problem = Words.lifeInvalidReminder
            return false
        }
        let mine = generation
        do {
            _ = try await outbox.enqueue(.reminder(title: clean, dueAt: WireTime(millis: due), notes: detail.isEmpty ? nil : detail), in: scope, at: now())
            let items = try await outbox.items(in: scope)
            guard mine == generation else { return false }
            pending = items
            problem = nil
            refreshSoon()
            return true
        } catch {
            guard mine == generation else { return false }
            problem = Words.lifeLocalStorageFailed
            return false
        }
    }

    private func flush(_ items: [LifeOutboxItem], client: AssembleAPI, scope: LifeOutboxScope, box: LifeOutbox, mine: UUID) async {
        for item in items {
            guard mine == generation, !Task.isCancelled else { return }
            do {
                switch item.payload {
                case let .capture(text, recordedAt, timezone):
                    _ = try await client.createLifeCapture(LifeCaptureCreate(requestId: item.id, text: text, recordedAt: recordedAt, timezone: timezone))
                case let .reminder(title, dueAt, notes):
                    if dueAt.millis <= now() {
                        if item.failure != .expiredReminder {
                            try await box.failed(item.id, with: .expiredReminder, in: scope)
                        }
                        continue
                    }
                    // 到期前用同一个键对账；过点后保留待核对，不补建过时提醒。
                    _ = try await client.createImmediateReminder(LifeReminderContent(title: title, dueAt: dueAt, notes: notes), requestId: item.id)
                }
                guard mine == generation else { return }
                try await box.acknowledge(item.id, in: scope)
                guard mine == generation else { return }
                if case .reminder = item.payload { await plannerChanged?() }
            } catch APIError.cancelled {
                return
            } catch {
                let rejected = (error as? APIError)?.isAuthenticationFailure == true
                try? await box.failed(item.id, with: rejected ? .authenticationRequired : .requestFailed, in: scope)
                guard mine == generation else { return }
                if rejected { await handle(error); return }
                problem = Words.lifePendingUpload
            }
        }
        do {
            let items = try await box.items(in: scope)
            guard mine == generation else { return }
            pending = items
        } catch {
            guard mine == generation else { return }
            problem = Words.lifeLocalStorageFailed
        }
    }

    func capture(_ id: String) async throws -> LifeCapture {
        guard let client else { throw APIError.unauthorized }
        let mine = generation
        do {
            let value = try await client.lifeCapture(id)
            guard mine == generation else { throw APIError.cancelled }
            return value
        } catch {
            guard mine == generation else { throw APIError.cancelled }
            if (error as? APIError)?.isAuthenticationFailure == true { await authenticationFailed?() }
            throw error
        }
    }

    func review(_ id: String) async throws -> LifeReviewDetail {
        guard let client else { throw APIError.unauthorized }
        let mine = generation
        do {
            let value = try await client.lifeReview(id)
            guard mine == generation else { throw APIError.cancelled }
            return value
        } catch {
            guard mine == generation else { throw APIError.cancelled }
            if (error as? APIError)?.isAuthenticationFailure == true { await authenticationFailed?() }
            throw error
        }
    }

    func update(_ capture: LifeCapture, text: String) async -> Bool {
        await change { client in
            _ = try await client.updateLifeCapture(capture.id, content: LifeCaptureUpdate(version: capture.version, text: text.trimmingCharacters(in: .whitespacesAndNewlines), occurredAt: capture.occurredAt))
        }
    }

    func remove(_ capture: LifeCapture) async -> Bool {
        await change { client in _ = try await client.removeLifeCapture(capture.id, version: capture.version) }
    }

    func setTask(_ task: LifeTask, status: LifeTaskStatus) async -> Bool {
        await change { client in _ = try await client.updateLifeTask(task.id, content: LifeTaskUpdate(task: task, status: status)) }
    }

    func apply(_ proposal: LifeProposal) async -> Bool {
        await change(planner: true) { client in
            _ = try await client.applyLifeProposal(proposal.id, version: proposal.version, requestId: "ios-apply-" + proposal.id)
        }
    }

    func dismiss(_ proposal: LifeProposal) async -> Bool {
        await change { client in
            _ = try await client.dismissLifeProposal(proposal.id, version: proposal.version, requestId: "ios-dismiss-" + proposal.id)
        }
    }

    /// 只移除用户已核对过的本机待传意图，不撤销服务器可能已创建的提醒。
    func discardPending(_ item: LifeOutboxItem) async {
        guard let scope, let outbox else { return }
        let mine = generation
        do {
            try await outbox.acknowledge(item.id, in: scope)
            let remaining = try await outbox.items(in: scope)
            guard mine == generation else { return }
            pending = remaining
        } catch {
            guard mine == generation else { return }
            problem = Words.lifeLocalStorageFailed
        }
    }

    private func change(planner: Bool = false, action: (AssembleAPI) async throws -> Void) async -> Bool {
        guard !changing, let client else { return false }
        let mine = generation
        changing = true
        defer { if mine == generation { changing = false } }
        do {
            try await action(client)
            guard mine == generation else { return false }
            revision += 1
            problem = nil
            refreshSoon()
            if planner { await plannerChanged?() }
            return true
        } catch {
            guard mine == generation else { return false }
            await handle(error)
            refreshSoon()
            return false
        }
    }

    private func handle(_ error: Error) async {
        if (error as? APIError)?.isAuthenticationFailure == true {
            await authenticationFailed?()
            return
        }
        if error is LifeOutboxError { problem = Words.lifeLocalStorageFailed }
        else { problem = Words.describe(error) }
    }
}

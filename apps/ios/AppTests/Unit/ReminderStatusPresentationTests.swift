import AssembleCore
import Foundation
import Testing
@testable import Assemble

@Suite("本机提醒状态文案")
struct ReminderStatusPresentationTests {
    private let utc = TimeZone(secondsFromGMT: 0)!

    private func instant(_ text: String) -> Int64 {
        Int64(ISO8601DateFormatter().date(from: text)!.timeIntervalSince1970 * 1000)
    }

    @Test("尚未同步与取得空名单不是同一个状态")
    func initialAndApplied() {
        let initial = PlannerSyncObservation()
        let applied = PlannerSyncObservation(lastAppliedAt: 0)
        #expect(Words.plannerSyncStatus(initial) == "尚未同步名单")
        #expect(Words.plannerSyncStatus(applied) == "名单已取得")
        #expect(Words.plannerSyncFailure(initial) == nil)
        #expect(Words.plannerSyncFailure(applied) == nil)
    }

    @Test("首次失败不假造更新时间，重试期间不继续播报旧失败")
    func firstFailureAndRetry() {
        let failed = PlannerSyncObservation(lastError: .fetchFailed)
        #expect(Words.plannerSyncStatus(failed) == "同步失败，尚未取得名单")
        #expect(Words.plannerSyncFailure(failed) == "名单同步失败，尚未取得名单。下拉可重试。")
        let retrying = PlannerSyncObservation(refreshing: true, lastError: .fetchFailed)
        #expect(Words.plannerSyncStatus(retrying) == "正在同步名单…")
        #expect(Words.plannerSyncFailure(retrying) == nil)
    }

    @Test("跨日旧名单保留完整日期、时间和当前显示时区")
    func retainedListHasAnUnambiguousTime() {
        let old = instant("2026-11-29T14:30:20Z")
        let failed = PlannerSyncObservation(lastAppliedAt: old, lastError: .fetchFailed)
        #expect(Words.plannerSyncStatus(failed) == "同步失败，保留上次名单")
        #expect(Words.plannerSyncFailure(failed, timeZone: utc) == "名单同步失败，仍显示 2026年11月29日 14:30:20 取得的名单。下拉可重试。")
        #expect(Words.plannerLastApplied(old, timeZone: TimeZone(secondsFromGMT: 8 * 3600)!) == "最近取得：2026年11月29日 22:30:20")
    }

    @Test("真实权限的临时、短时和未知状态不能冒充一般授权")
    func allPermissionStates() {
        let cases: [(NotificationAuthorization, String)] = [
            (.notDetermined, "尚未申请"),
            (.denied, "未允许"),
            (.authorized, "已允许"),
            (.provisional, "临时允许（安静通知）"),
            (.ephemeral, "短时允许"),
            (.unknown, "未能识别当前权限"),
        ]
        for (authorization, text) in cases {
            #expect(Words.notificationPermissionDescription(NotificationSettingsState(authorization: authorization)) == text)
        }
        #expect(Words.permissionNotObserved == "尚未查询系统通知设置")
    }

    @Test("允许提交请求和横幅、声音、摘要各自设置分开描述")
    func permissionFeatures() {
        let quiet = NotificationSettingsState(authorization: .authorized, alert: .disabled, sound: .disabled, scheduledDelivery: .enabled)
        #expect(Words.notificationPermissionDescription(quiet) == "已允许")
        #expect(Words.notificationFeatures(quiet) == "系统提示：已关闭 · 声音：已关闭 · 定时摘要：已开启")
        let unreadable = NotificationSettingsState(authorization: .unknown, alert: .notSupported)
        #expect(Words.notificationFeatures(unreadable) == "系统提示：不支持 · 声音：未能读取 · 定时摘要：未能读取")
    }

    @Test("有待发但无法读取时刻不能显示成没有待发")
    func pendingWithUnknownTime() {
        let observation = NotificationPendingObservation(observedAt: 0, requests: [PendingSystemNotification(id: "unknown", nextTriggerAt: nil)])
        #expect(Words.pendingLatestDescription(observation, timeZone: utc) == "未能读取触发时间")
        #expect(Words.pendingQualification(observation) == "1 条未能读取触发时间；已知最晚时间不代表全部待发安排。")
        let empty = NotificationPendingObservation(observedAt: 0, requests: [])
        #expect(Words.pendingLatestDescription(empty, timeZone: utc) == "没有待发通知")
        #expect(Words.pendingQualification(empty) == nil)
        #expect(Words.pendingNotObserved == "尚未查询系统待发队列")
    }

    @Test("最晚时间明确仅为已知触发时间，不声称覆盖重复与未知请求")
    func pendingWithMixedTimes() {
        let latest = instant("2026-12-04T09:15:00Z")
        let observation = NotificationPendingObservation(observedAt: 0, requests: [
            PendingSystemNotification(id: "known", nextTriggerAt: latest),
            PendingSystemNotification(id: "repeating", nextTriggerAt: latest - 60_000, repeats: true),
            PendingSystemNotification(id: "unknown", nextTriggerAt: nil),
        ])
        #expect(Words.pendingLatest == "其中已知最晚触发时间")
        #expect(Words.pendingLatestDescription(observation, timeZone: utc) == "2026年12月4日 09:15:00")
        #expect(Words.pendingQualification(observation) == "1 条未能读取触发时间，1 条为重复通知；已知最晚时间不代表全部待发安排。")
    }

    @Test("实际请求失败独立于未来规划条目，补发请求也能如实显示")
    func requestResultsAreIndependentCounts() {
        let observation = NotificationSchedulingObservation(completedAt: 0, plannedCount: 0, acceptedCount: 2, failedCount: 1, limited: false)
        #expect(Words.plannedNotifications(observation.plannedCount) == "当前名单未来三十天，规划 0 条")
        #expect(Words.schedulingFailure(observation, timeZone: utc) == "1970年1月1日 00:00:00 整理提醒时，1 次通知请求失败。下拉可重试。")
        #expect(Words.acceptedRequests == "本次系统接受通知请求")
        #expect(Words.failedRequests == "本次明确失败的通知请求")
        #expect(Words.observationHint.contains("不代表通知已经显示"))
        #expect(Words.observationHint.contains("已在队列中的安排不计入本次接受数"))
        let noNewRequests = NotificationSchedulingObservation(completedAt: 0, plannedCount: 60, acceptedCount: 0, failedCount: 0, limited: false)
        #expect(Words.schedulingFailure(noNewRequests) == nil)
    }

    @Test("限量说明只描述当前名单和未来窗口")
    func limitedScopeIsExplicit() {
        #expect(Words.planningLimited == "当前名单未来三十天超过 60 条，本次只规划最近 60 条。")
        #expect(Words.observedAt(0, timeZone: utc) == "查询于 1970年1月1日 00:00:00")
        #expect(Words.schedulingCompleted(0, timeZone: utc) == "最近整理于 1970年1月1日 00:00:00")
    }
}

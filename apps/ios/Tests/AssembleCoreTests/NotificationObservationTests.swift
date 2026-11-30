import Foundation
import Testing
@testable import AssembleCore

struct NotificationObservationTests {
    @Test
    func queueObservationIncludesUnknownAndRepeatingRequestsWithoutInventingDelivery() {
        let observed = NotificationPendingObservation(observedAt: 100, requests: [
            PendingSystemNotification(id: "early", nextTriggerAt: 200),
            PendingSystemNotification(id: "last-known", nextTriggerAt: 400, repeats: true),
            PendingSystemNotification(id: "unknown", nextTriggerAt: nil),
        ])
        #expect(observed.observedAt == 100)
        #expect(observed.count == 3)
        #expect(observed.latestTriggerAt == 400)
        #expect(observed.undatedCount == 1)
        #expect(observed.repeatingCount == 1)

        let later = NotificationPendingObservation(observedAt: 300, requests: [
            PendingSystemNotification(id: "last-known", nextTriggerAt: 400, repeats: true),
        ])
        #expect(later.count == 1)
        #expect(later.latestTriggerAt == 400)
        // 队列自然变小只改变观察，不生成“失败”或“已送达”数据。
        #expect(later.undatedCount == 0)
    }

    @Test
    func anEmptyQueueAndAnUndatedQueueAreDifferentObservations() {
        let empty = NotificationPendingObservation(observedAt: 100, requests: [])
        let unknown = NotificationPendingObservation(observedAt: 100, requests: [
            PendingSystemNotification(id: "location", nextTriggerAt: nil, repeats: true),
        ])
        #expect(empty.count == 0 && empty.latestTriggerAt == nil)
        #expect(unknown.count == 1 && unknown.latestTriggerAt == nil)
        #expect(unknown.undatedCount == 1 && unknown.repeatingCount == 1)
    }

    @Test
    func requestAuthorizationIsSeparateFromAlertAndSoundFeatures() {
        for authorization in [NotificationAuthorization.authorized, .provisional, .ephemeral] {
            let settings = NotificationSettingsState(authorization: authorization, alert: .disabled, sound: .disabled)
            #expect(settings.allowsRequests)
            #expect(settings.alert == .disabled && settings.sound == .disabled)
        }
        for authorization in [NotificationAuthorization.notDetermined, .denied, .unknown] {
            #expect(!NotificationSettingsState(authorization: authorization).allowsRequests)
        }
    }

    @Test
    func exactlySixtyIsNotTruncatedButTheSixtyFirstDistinctCandidateIs() {
        let instant = NotificationPlanTests.now
        let reminders = (0..<61).map { index in
            NotificationPlanTests.reminder("r-\(index)", dueAt: instant + Int64(index + 1) * 60_000)
        }
        let sixty = NotificationPlan.summary(
            in: NotificationPlanTests.planner(reminders: Array(reminders.prefix(60))), now: instant
        )
        #expect(sixty.items.count == 60)
        #expect(!sixty.limited)

        let sixtyOne = NotificationPlan.summary(in: NotificationPlanTests.planner(reminders: reminders), now: instant)
        #expect(sixtyOne.items == sixty.items)
        #expect(sixtyOne.limited)
    }

    @Test
    func duplicatesAndOutOfWindowRecordsCannotPretendToBeTheSixtyFirstCandidate() {
        let instant = NotificationPlanTests.now
        let reminders = (0..<60).map { index in
            NotificationPlanTests.reminder("r-\(index)", dueAt: instant + Int64(index + 1) * 60_000)
        }
        let records = reminders + [reminders[0], NotificationPlanTests.reminder("far", dueAt: instant + NotificationPlan.window + 1)]
        let summary = NotificationPlan.summary(in: NotificationPlanTests.planner(reminders: records), now: instant)
        #expect(summary.items.count == 60)
        #expect(!summary.limited)
    }
}

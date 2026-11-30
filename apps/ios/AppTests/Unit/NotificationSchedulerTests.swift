import AssembleCore
import CoreLocation
import Foundation
import Testing
import UserNotifications
@testable import Assemble

/// 只投影系统对象；不向通知中心申请权限或提交请求。
struct NotificationSchedulerTests {
    @Test
    func everyAuthorizationAndFeatureSettingKeepsItsMeaning() {
        let authorization: [(UNAuthorizationStatus, NotificationAuthorization)] = [
            (.notDetermined, .notDetermined), (.denied, .denied), (.authorized, .authorized),
            (.provisional, .provisional), (.ephemeral, .ephemeral),
        ]
        for (system, expected) in authorization {
            #expect(SystemNotificationScheduler.authorization(system) == expected)
        }
        #expect(SystemNotificationScheduler.feature(.enabled) == .enabled)
        #expect(SystemNotificationScheduler.feature(.disabled) == .disabled)
        #expect(SystemNotificationScheduler.feature(.notSupported) == .notSupported)
    }

    @Test
    func pendingProjectionRetainsRequestsWithoutKnownDatesAndTheirRepeatFlags() {
        let content = UNMutableNotificationContent()
        let immediate = SystemNotificationScheduler.pending(
            UNNotificationRequest(identifier: "immediate", content: content, trigger: nil)
        )
        #expect(immediate.id == "immediate")
        #expect(immediate.nextTriggerAt == nil)
        #expect(!immediate.repeats)

        let region = CLCircularRegion(
            center: CLLocationCoordinate2D(latitude: 0, longitude: 0), radius: 100, identifier: "projection-only"
        )
        let unknown = SystemNotificationScheduler.pending(
            UNNotificationRequest(identifier: "region", content: content, trigger: UNLocationNotificationTrigger(region: region, repeats: true))
        )
        #expect(unknown.id == "region")
        #expect(unknown.nextTriggerAt == nil)
        #expect(unknown.repeats)
    }

    @Test
    func intervalAndCalendarExposeTheActualNextDateWithoutLosingRequestIdentity() throws {
        let content = UNMutableNotificationContent()
        let interval = SystemNotificationScheduler.pending(
            UNNotificationRequest(identifier: "interval", content: content, trigger: UNTimeIntervalNotificationTrigger(timeInterval: 600, repeats: false))
        )
        #expect(interval.id == "interval")
        #expect(interval.nextTriggerAt != nil)
        #expect(!interval.repeats)

        var components = DateComponents()
        components.calendar = Calendar(identifier: .gregorian)
        components.timeZone = TimeZone(secondsFromGMT: 0)
        components.year = 2099
        components.month = 6
        components.day = 1
        components.hour = 12
        let trigger = UNCalendarNotificationTrigger(dateMatching: components, repeats: false)
        let date = try #require(trigger.nextTriggerDate())
        let calendar = SystemNotificationScheduler.pending(UNNotificationRequest(identifier: "calendar", content: content, trigger: trigger))
        #expect(calendar.id == "calendar")
        #expect(calendar.nextTriggerAt == Int64(date.timeIntervalSince1970 * 1000))
        #expect(!calendar.repeats)
    }
}

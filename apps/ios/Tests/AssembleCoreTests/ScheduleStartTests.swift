import Foundation
import Testing
@testable import AssembleCore

struct ScheduleStartTests {
    @Test func calendarDatesRoundTripAndDoNotPlanMidnightNotifications() throws {
        let data = Data("""
        {"id":"date-only","version":1,"status":"upcoming","createdBy":"fixture",
         "createdAt":"2026-01-01T00:00:00.000Z","updatedAt":"2026-01-01T00:00:00.000Z",
         "title":"出游","startAt":"2026-10-02","repeat":"daily"}
        """.utf8)
        let schedule = try JSONDecoder().decode(Schedule.self, from: data)
        #expect(schedule.startAt.calendarDate == "2026-10-02")
        let json = try JSONSerialization.jsonObject(with: JSONEncoder().encode(schedule)) as! [String: Any]
        #expect(json["startAt"] as? String == "2026-10-02")
        let planner = Planner(revision: .zero, schedules: [schedule], reminders: [], notifications: [])
        #expect(NotificationPlan.upcoming(in: planner, now: schedule.startAt.millis - 60_000).isEmpty)
        let noon = WireTime.parse("2026-10-02T12:00:00+08:00")!
        let from = schedule.startAt.occurrenceSearchStart(now: noon, leadMinutes: 0)
        #expect(Recurrence(schedule: schedule).upcoming(from: from, limit: 1).first == schedule.startAt.millis)
        #expect(throws: (any Error).self) {
            try JSONDecoder().decode(ScheduleStart.self, from: Data("\"2026-02-30\"".utf8))
        }
    }
}

import Foundation
import Testing
@testable import AssembleCore

struct PlannerRevisionTests {
    @Test
    func canonicalStringsKeepAllI64BitsAndEncodeAsStrings() throws {
        for text in ["0", "9007199254740993", "9223372036854775807"] {
            let data = Data("\"\(text)\"".utf8)
            let revision = try JSONDecoder().decode(PlannerRevision.self, from: data)
            #expect(String(revision.value) == text)
            #expect(try JSONEncoder().encode(revision) == data)
        }
        #expect(PlannerRevision(value: -1) == nil)
        #expect(PlannerRevision.zero.value == 0)
    }

    @Test
    func noncanonicalOrMissingRevisionsCannotBecomeAPlanner() throws {
        for raw in ["null", "0", "1", "\"\"", "\"00\"", "\"01\"", "\"+1\"", "\"-1\"", "\"1.0\"", "\"1e2\"", "\" 1\"", "\"1\\n\"", "\"9223372036854775808\""] {
            let body = "{\"revision\":\(raw),\"schedules\":[],\"reminders\":[],\"notifications\":[]}"
            #expect(throws: DecodingError.self) {
                _ = try JSONDecoder().decode(Planner.self, from: Data(body.utf8))
            }
        }
        let missing = Data(#"{"schedules":[],"reminders":[],"notifications":[]}"#.utf8)
        #expect(throws: DecodingError.self) { _ = try JSONDecoder().decode(Planner.self, from: missing) }
        let body = Data(#"{"revision":"9007199254740993","schedules":[],"reminders":[],"notifications":[]}"#.utf8)
        let planner = try JSONDecoder().decode(Planner.self, from: body)
        let rebuilt = Planner(revision: planner.revision, schedules: planner.schedules, reminders: planner.reminders, notifications: [])
        #expect(rebuilt.revision.value == 9_007_199_254_740_993)
    }
}

import Foundation
import Testing
@testable import AssembleCore

@Suite struct ContentEventsTests {
    @Test func rustProtocolFixture() throws {
        struct Fixture: Decodable { let resources: [ContentResource]; let hello: [String: String]; let events: [[String: String]] }
        let raw = try Data(contentsOf: FixtureDirectory.url.appendingPathComponent("content.json"))
        let fixture = try JSONDecoder().decode(Fixture.self, from: raw)
        #expect(fixture.resources == ContentResource.allCases)
        var decoder = ContentEventDecoder()
        var actual: [ContentChange] = []
        for item in [fixture.hello] + fixture.events {
            let bytes = Array("data: ".utf8) + Array(try JSONEncoder().encode(item)) + Array("\n\n".utf8)
            for byte in bytes { if let value = try decoder.append(byte) { actual.append(value) } }
        }
        #expect(actual == [.connected(deviceID: "phone-fixture")] + ContentResource.allCases.map(ContentChange.changed))
    }
    @Test func commentsChunksAndForwardCompatibility() throws {
        var decoder = ContentEventDecoder()
        let stream = ": ping\r\n\r\nevent: hello\ndata: {\"type\":\"hello\",\"deviceId\":\"phone\"}\n\ndata: {\"type\":\"content_changed\",\"resource\":\"life\"}\n\ndata: {\"type\":\"content_changed\",\"resource\":\"future\"}\n\ndata: {\"type\":\"planner_changed\",\"planner\":{}}\n\n"
        var received: [ContentChange] = []
        for byte in stream.utf8 { if let change = try decoder.append(byte) { received.append(change) } }
        #expect(received == [.connected(deviceID: "phone"), .changed(.life), .changed(.planner)])
    }

    @Test func unterminatedFrameIsBounded() throws {
        var decoder = ContentEventDecoder()
        for _ in 0..<ContentEventDecoder.maxFrameBytes { _ = try decoder.append(97) }
        #expect(throws: APIError.tooLarge) { _ = try decoder.append(97) }
    }
}

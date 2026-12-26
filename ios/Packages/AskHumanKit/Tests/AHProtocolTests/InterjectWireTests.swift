import XCTest
@testable import AHProtocol

final class InterjectWireTests: XCTestCase {
    private func roundTrip<T: Codable & Equatable>(_ value: T, fields: [String], present: Bool) throws {
        let data = try AHJSON.encoder.encode(value)
        let tree = try AHJSON.decoder.decode(JSONValue.self, from: data)
        for key in fields {
            XCTAssertEqual(tree[key] != nil, present, key)
        }
        XCTAssertEqual(try AHJSON.decoder.decode(T.self, from: data), value)
    }

    func testLegacyAndUpgradedQueueFields() throws {
        for upgraded in [false, true] {
            let view = AgentView(
                key: "agent", kind: "claude", kindLabel: "Claude", sessionId: "s1", title: "Task",
                project: ProjectRef(key: "app", name: "SampleApp"), state: "working",
                startedAt: 1, lastActivityAt: 2, pendingInterject: 1, editableInterject: upgraded ? 0 : nil
            )
            try roundTrip(view, fields: ["editableInterject"], present: upgraded)
            let id = upgraded ? "recall-1" : nil
            let query = InterjectQuery(agentKey: view.key, editable: upgraded, take: upgraded, clientMsgId: id)
            try roundTrip(query, fields: ["editable", "take", "clientMsgId"], present: upgraded)
            let state = InterjectState(
                agentKey: view.key, pending: 1, text: "", editable: upgraded ? 0 : nil,
                revision: upgraded ? 42 : nil, recalled: upgraded ? 0 : nil, clientMsgId: id
            )
            try roundTrip(state, fields: ["editable", "revision", "recalled", "clientMsgId"], present: upgraded)
            let send = InterjectSend(clientMsgId: "m1", agentKey: view.key, text: "Hello", expectedRevision: upgraded ? 42 : nil)
            try roundTrip(send, fields: ["expectedRevision"], present: upgraded)
        }
    }
}

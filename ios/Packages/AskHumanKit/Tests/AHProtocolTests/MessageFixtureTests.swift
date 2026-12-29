import XCTest
@testable import AHProtocol

final class MessageFixtureTests: XCTestCase {
    /// Every sample decodes into its typed model and encodes back to the same JSON value
    /// (keys unordered, absent optionals omitted).
    func testEverySampleRoundTrips() throws {
        let fx = try Fixtures.json("messages.json")
        let samples = fx["samples"] as! [[String: Any]]
        XCTAssertGreaterThanOrEqual(samples.count, 60)
        var seen = Set<String>()
        for sample in samples {
            let type = sample["type"] as! String
            let name = (sample["name"] as? String).map { "\(type)#\($0)" } ?? type
            seen.insert(type)
            let body = try AHJSON.decoder.decode(
                JSONValue.self, from: JSONSerialization.data(withJSONObject: sample["body"] as Any)
            )
            guard let result = MessageRegistry.normalize(type: type, body: body) else {
                XCTFail("unknown message type \(type)")
                continue
            }
            switch result {
            case .success(let normalized):
                XCTAssertEqual(normalized, body, name)
            case .failure(let error):
                XCTFail("\(name): \(error)")
            }
        }
        // The fixture covers the whole catalog.
        XCTAssertEqual(seen, Set(MessageRegistry.all.map { $0.type }))
    }

    func testBackgroundDeliveryAndRelayProbe() throws {
        let fx = try Fixtures.json("messages.json")
        let samples = try XCTUnwrap(fx["samples"] as? [[String: Any]])
        let states = try samples.filter { $0["type"] as? String == PushState.type }.map {
            try AHJSON.decoder.decode(PushState.self, from: JSONSerialization.data(withJSONObject: $0["body"] as Any))
        }
        XCTAssertNil(states.first?.probeStatus)
        XCTAssertEqual(Set(states.compactMap(\.probeStatus)), ["sent", "accepted", "failed"])
        for sample in samples where sample["type"] as? String == PushDeliver.type {
            let data = try JSONSerialization.data(withJSONObject: sample["body"] as Any)
            let delivery = try AHJSON.decoder.decode(PushDeliver.self, from: data)
            XCTAssertEqual(delivery.eventId, delivery.payload.eid)
        }
        let data = try JSONSerialization.data(withJSONObject: fx["probePlain"] as Any)
        let probe = try AHJSON.decoder.decode(PushPlain.self, from: data)
        XCTAssertEqual(probe.k, "probe")
        XCTAssertEqual(probe.text, "probe-1")
        XCTAssertEqual(try AHJSON.tree(probe), try AHJSON.decoder.decode(JSONValue.self, from: data))
    }

    /// `traffic.usage` is not in the registry the test above walks, so its samples are their own list: each decodes into the
    /// typed model and encodes back to the same JSON value, with `want` omitted when false.
    func testTrafficUsageSamplesRoundTrip() throws {
        let fx = try Fixtures.json("messages.json")
        let samples = try XCTUnwrap(fx["trafficUsageSamples"] as? [[String: Any]])
        XCTAssertGreaterThanOrEqual(samples.count, 3)
        var names = Set<String>()
        for sample in samples {
            let name = try XCTUnwrap(sample["name"] as? String)
            XCTAssertEqual(sample["type"] as? String, TrafficSync.type, name)
            let data = try JSONSerialization.data(withJSONObject: sample["body"] as Any)
            let body = try AHJSON.decoder.decode(JSONValue.self, from: data)
            let sync = try AHJSON.decoder.decode(TrafficSync.self, from: data)
            XCTAssertEqual(try AHJSON.tree(sync), body, name)
            switch name {
            case "update": XCTAssertTrue(!sync.want && !sync.records.isEmpty, name)
            case "update-that-asks": XCTAssertTrue(sync.want && !sync.records.isEmpty, name)
            case "request": XCTAssertTrue(sync.want && sync.records.isEmpty, name)
            default: XCTFail("a sample without an expectation: \(name)")
            }
            names.insert(name)
        }
        XCTAssertEqual(names.count, samples.count, "duplicate sample name")
    }

    func testTheAskOfATrafficUpdateIsOmittedWhenItIsNotMade() throws {
        XCTAssertEqual(try AHJSON.tree(TrafficSync(records: [])), .object(["records": .array([])]))
        XCTAssertEqual(try AHJSON.tree(TrafficSync(records: [], want: true)), .object(["records": .array([]), "want": .bool(true)]))
        let old = try AHJSON.decoder.decode(TrafficSync.self, from: Data(#"{"records":[]}"#.utf8))
        XCTAssertFalse(old.want, "an update from before the field is a plain update")
    }

    func testUnknownTypesAndBadShapesAreRejected() {
        XCTAssertNil(MessageRegistry.normalize(type: "nope", body: .object([:])))
        guard case .failure = MessageRegistry.normalize(type: "answer.ack", body: .object(["status": .string("accepted")]))! else {
            return XCTFail("a missing required field must fail")
        }
    }

    func testAgentViewLineageRoundTrips() throws {
        let fixture = try Fixtures.json("messages.json")
        let samples = try XCTUnwrap(fixture["samples"] as? [[String: Any]])
        let snapshot = samples.first { $0["type"] as? String == AgentsSnapshot.type }
        let body = try XCTUnwrap(snapshot?["body"] as? [String: Any])
        let agents = try XCTUnwrap(body["agents"] as? [[String: Any]])
        var json = try XCTUnwrap(agents.first)

        func roundTrip(_ object: [String: Any]) throws -> AgentView {
            let data = try JSONSerialization.data(withJSONObject: object)
            let view = try AHJSON.decoder.decode(AgentView.self, from: data)
            XCTAssertEqual(try AHJSON.tree(view), try AHJSON.decoder.decode(JSONValue.self, from: data))
            return view
        }

        let legacy = try roundTrip(json)
        XCTAssertNil(legacy.quiescence)
        XCTAssertNil(legacy.cwd)
        XCTAssertFalse(legacy.spawnedByCollab)
        XCTAssertNil(legacy.parentSessionId)
        XCTAssertNil(legacy.spawnLabel)
        XCTAssertNil(legacy.supervisorSessionId)
        XCTAssertFalse(legacy.waitingSupervisor)
        XCTAssertFalse(legacy.silent)
        XCTAssertNil(legacy.placementLabel)

        let supervising = samples.first { $0["name"] as? String == "supervising-quiescence" }
        let supervisingBody = try XCTUnwrap(supervising?["body"] as? [String: Any])
        let sessions = try XCTUnwrap(supervisingBody["agents"] as? [[String: Any]])
        XCTAssertEqual(try sessions.map { try roundTrip($0).quiescence }, ["waitingChildren", "parkedOnBackground", "working"])

        let worktree = try roundTrip(XCTUnwrap(fixture["worktreeAgent"] as? [String: Any]))
        XCTAssertEqual(worktree.cwd, "/work/SampleApp/tests")
        XCTAssertTrue(worktree.spawnedByCollab)

        json["parentSessionId"] = "parent"
        json["spawnLabel"] = "Review"
        json["silent"] = true
        XCTAssertTrue(try roundTrip(json).silent)
        json.removeValue(forKey: "silent")
        json["supervisorSessionId"] = "supervisor"
        json["waitingSupervisor"] = true
        json["placementLabel"] = "Split"
        let child = try roundTrip(json)
        XCTAssertEqual(child.parentSessionId, "parent")
        XCTAssertEqual(child.spawnLabel, "Review")
        XCTAssertEqual(child.supervisorSessionId, "supervisor")
        XCTAssertTrue(child.waitingSupervisor)
        XCTAssertEqual(child.placementLabel, "Split")
    }

    func testOptionalFieldsAreOmittedOnTheWire() throws {
        let ack = AnswerAck(clientMsgId: "c", requestId: "r", status: "accepted", reason: nil)
        XCTAssertEqual(
            try AHJSON.tree(ack),
            .object(["clientMsgId": .string("c"), "requestId": .string("r"), "status": .string("accepted")])
        )
        let option = OptionView(text: "a", recommended: false)
        XCTAssertEqual(try AHJSON.tree(option), .object(["text": .string("a"), "recommended": .bool(false)]))
        let todo = OptionView(text: "a", recommended: true, todo: true)
        XCTAssertEqual(try AHJSON.tree(todo)["todo"], .bool(true))
    }

    func testPlainMessagesCarryTypedBodies() throws {
        let plain = try Plain(RequestSeen(requestId: "r1"), nowMs: 1_700_000_000_000)
        XCTAssertEqual(plain.t, "request.seen")
        XCTAssertEqual(try plain.body(as: RequestSeen.self).requestId, "r1")
        XCTAssertThrowsError(try plain.body(as: RequestAck.self), "the type string must match")
    }

    func testPairCodeRoundTrip() {
        let code = PairCode(
            v: 1, h: "broker.example", p: 8883, w: 8084, u: "user1", pw: "pw", r: "https://relay.example",
            m: String(repeating: "m", count: 26), mn: "Home Mac", t: String(repeating: "t", count: 26),
            ts: Bytes.b64u(Data(repeating: 1, count: 32)), ek: Bytes.b64u(Data(repeating: 2, count: 32)), x: 1_800_000_000
        )
        let text = code.encode()
        XCTAssertTrue(text.hasPrefix("ahpair1."))
        XCTAssertEqual(PairCode.decode(text), code)
        let json = Bytes.b64uDecode(String(text.dropFirst(PairCode.prefix.count)))!
        let fields = try! JSONSerialization.jsonObject(with: json) as! [String: Any]
        XCTAssertEqual(Set(fields.keys), Set(["v", "h", "p", "w", "u", "pw", "r", "m", "mn", "t", "ts", "ek", "x"]))
        var empty = code
        empty.dm = false
        empty.dh = []
        empty.dp = 0
        empty.df = ""
        XCTAssertEqual(PairCode.decode(empty.encode()), code)
        var direct = code
        direct.dm = true
        direct.u = Wire.directUser
        direct.h = ""
        direct.dh = ["fd00::1"]
        direct.dp = 45210
        direct.df = "mac.example.invalid"
        XCTAssertTrue(direct.isDirect)
        XCTAssertEqual(PairCode.decode(direct.encode()), direct)
        XCTAssertEqual(PairCode.decode("  \(text)\n"), code)
        XCTAssertNil(PairCode.decode("ahpair1.@@@"))
        XCTAssertNil(PairCode.decode("other"))
    }

    func testTopicsAndPresence() {
        XCTAssertEqual(Wire.topicDown(user: "u1", phoneId: "p"), "ah/u1/d/p")
        XCTAssertEqual(Wire.topicUp(user: "u1", macId: "m"), "ah/u1/u/m")
        XCTAssertEqual(Wire.topicPresenceFilter(user: "u1"), "ah/u1/s/+")
        XCTAssertEqual(Wire.presenceDevice(user: "u1", topic: "ah/u1/s/x"), "x")
        XCTAssertNil(Wire.presenceDevice(user: "u1", topic: "ah/u2/s/x"))
        XCTAssertNil(Wire.presenceDevice(user: "u1", topic: "ah/u1/s/x/y"))
        for bad in ["", "+", "#", "+/#", "a/b", "a b", "名字"] {
            XCTAssertFalse(Wire.isValidBrokerUser(bad), bad)
        }
        XCTAssertTrue(Wire.isValidBrokerUser("askhuman01"))
        let presence = try? AHJSON.decoder.decode(Presence.self, from: Data(#"{"o":1,"t":5,"r":"mac","e":"abc"}"#.utf8))
        XCTAssertEqual(presence, Presence(o: 1, t: 5, r: "mac", fg: 0, e: "abc"))
    }
    func testLiveUpdatePresenceKeepsBackwardCompatibility() throws {
        let current = Presence(o: 0, t: 5, r: "mac", fg: 0, e: "abc", u: "updating")
        XCTAssertEqual(try AHJSON.tree(current)["u"], .string("updating"))
        let old = try AHJSON.decoder.decode(Presence.self, from: Data(#"{"o":1,"t":5,"r":"mac","e":"abc"}"#.utf8))
        XCTAssertNil(old.u)
    }

}

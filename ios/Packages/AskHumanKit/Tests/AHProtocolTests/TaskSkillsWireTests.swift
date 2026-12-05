import XCTest
import AHProtocol

final class TaskSkillsWireTests: XCTestCase {
    func testCapabilityDefaultsToFalseAndOnlyEncodesTrue() throws {
        let old = Data(#"{"newTask":true,"interject":true,"watch":true}"#.utf8)
        let decoded = try AHJSON.decoder.decode(Caps.self, from: old)
        XCTAssertFalse(decoded.taskSkills)
        XCTAssertNil(try AHJSON.tree(decoded)["taskSkills"])

        let current = Caps(newTask: true, interject: true, watch: true, taskSkills: true)
        let json = try AHJSON.tree(current)
        XCTAssertEqual(json["taskSkills"], .bool(true))
        XCTAssertEqual(try AHJSON.value(Caps.self, from: json), current)

        let explicitFalse = Data(#"{"newTask":true,"interject":true,"watch":true,"taskSkills":false}"#.utf8)
        XCTAssertEqual(try AHJSON.decoder.decode(Caps.self, from: explicitFalse), decoded)
    }

    func testCatalogRequestRoundTripsWithOptionalForceReload() throws {
        let request = TaskSkillsGet(reqId: "r1", workspaceId: "w1", agentKind: "codex")
        let json: JSONValue = .object(["reqId": .string("r1"), "workspaceId": .string("w1"), "agentKind": .string("codex")])
        XCTAssertEqual(try AHJSON.tree(request), json)
        XCTAssertEqual(try AHJSON.value(TaskSkillsGet.self, from: json), request)
        XCTAssertEqual(try XCTUnwrap(MessageRegistry.normalize(type: "task.skills.get", body: json)).get(), json)

        for forceReload in [true, false] {
            var reloaded = request
            reloaded.forceReload = forceReload
            let tree = try AHJSON.tree(reloaded)
            XCTAssertEqual(tree["forceReload"], .bool(forceReload))
            XCTAssertEqual(try AHJSON.value(TaskSkillsGet.self, from: tree), reloaded)
        }
    }

    func testCatalogReplyUsesTheWireNamesForScopesAndDeliveryModes() throws {
        let json = Data("""
        {
          "reqId":"r1","workspaceId":"w1","agentKind":"codex","status":"ok","deliveryMode":"nativeMulti","truncated":false,
          "skills":[{"name":"ios-testflight","displayName":"TestFlight","description":"Build a beta","scope":"project"},
                    {"name":"review","scope":"user"},{"name":"pull-request","scope":"plugin"},{"name":"skill-creator","scope":"builtin"}]
        }
        """.utf8)
        let body = try AHJSON.decoder.decode(JSONValue.self, from: json)
        let reply = try AHJSON.value(TaskSkills.self, from: body)
        XCTAssertEqual(reply.deliveryMode, .nativeMulti)
        XCTAssertEqual(reply.skills.map(\.scope), [.project, .user, .plugin, .builtin])
        XCTAssertEqual(reply.skills.map(\.id), ["ios-testflight", "review", "pull-request", "skill-creator"])
        XCTAssertEqual(reply.skills.first?.displayName, "TestFlight")
        XCTAssertEqual(reply.skills.first?.description, "Build a beta")
        XCTAssertEqual(try XCTUnwrap(MessageRegistry.normalize(type: "task.skills", body: body)).get(), body)

        for mode in [SkillDeliveryMode.firstNativeRestGuided, .guidedAll] {
            var catalog = reply
            catalog.deliveryMode = mode
            catalog.truncated = nil
            let tree = try AHJSON.tree(catalog)
            XCTAssertEqual(tree["deliveryMode"], .string(mode == .guidedAll ? "guidedAll" : "firstNativeRestGuided"))
            XCTAssertNil(tree["truncated"])
            XCTAssertEqual(try AHJSON.value(TaskSkills.self, from: tree), catalog)
        }
    }

    func testTaskCreateCarriesOrderedSkillsAndOmitsAnEmptySelection() throws {
        let json = Data(#"{"clientMsgId":"c","workspaceId":"w","agentKind":"codex","permission":"default","text":""}"#.utf8)
        var create = try AHJSON.decoder.decode(TaskCreate.self, from: json)
        XCTAssertNil(create.skills)
        XCTAssertNil(try AHJSON.tree(create)["skills"])

        create.skills = ["review", "ios-testflight"]
        let tree = try AHJSON.tree(create)
        XCTAssertEqual(tree["skills"], .array([.string("review"), .string("ios-testflight")]))
        XCTAssertEqual(try AHJSON.value(TaskCreate.self, from: tree), create)

        create.skills = []
        XCTAssertNil(create.skills)
        XCTAssertNil(try AHJSON.tree(create)["skills"])
        let empty = Data(#"{"clientMsgId":"c","workspaceId":"w","agentKind":"codex","permission":"default","text":"","skills":[]}"#.utf8)
        XCTAssertEqual(try AHJSON.decoder.decode(TaskCreate.self, from: empty), create)
    }
}

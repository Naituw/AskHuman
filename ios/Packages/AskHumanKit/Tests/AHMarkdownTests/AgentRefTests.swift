import XCTest
@testable import AHMarkdown

final class AgentRefTests: XCTestCase {
    private struct Fixture: Decodable {
        struct HrefCase: Decodable {
            let href: String
            let kind: String?
            let id: String?
            let key: String?
            let why: String
        }
        struct ShortIdCase: Decodable {
            let id: String
            let peers: [String]
            let short: String
            let why: String
        }
        struct LabelCase: Decodable {
            let text: String
            let label: String
        }
        struct FlattenCase: Decodable {
            let text: String
            let titles: [String: String]
            let plain: String
            let why: String
        }
        struct TargetCase: Decodable {
            let raw: String
            let target: String?
            let why: String
        }

        let hrefs: [HrefCase]
        let shortIds: [ShortIdCase]
        let labels: [LabelCase]
        let flatten: [FlattenCase]
        let targets: [TargetCase]
    }

    private func fixture() throws -> Fixture {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { url.deleteLastPathComponent() } // AHMarkdownTests, Tests, AskHumanKit, Packages, ios
        let data = try Data(contentsOf: url.appendingPathComponent("Fixtures/wire-v1/agent_refs.json"))
        return try JSONDecoder().decode(Fixture.self, from: data)
    }

    func testSharedFixtureHrefs() throws {
        let cases = try fixture().hrefs
        XCTAssertFalse(cases.isEmpty)
        for item in cases {
            let parsed = AgentRefLink.parseHref(item.href)
            if let expectedKey = item.key {
                let unwrapped = try XCTUnwrap(parsed, "expected valid href \(item.href): \(item.why)")
                XCTAssertEqual(unwrapped.kind.rawValue, item.kind, item.why)
                XCTAssertEqual(unwrapped.id, item.id, item.why)
                XCTAssertEqual(unwrapped.key, expectedKey, item.why)
            } else {
                XCTAssertNil(parsed, "expected invalid href \(item.href): \(item.why)")
            }
        }
        // Unicode Kelvin sign U+212A must not fold to ASCII 'k'.
        XCTAssertNil(AgentRefLink.parseHref("as\u{212A}human://agent/codex:abcd1234"))
        XCTAssertFalse(AgentRefLink.isAgentTarget("as\u{212A}human://agent/codex:abcd1234"))
    }

    func testSharedFixtureShortIds() throws {
        let cases = try fixture().shortIds
        XCTAssertFalse(cases.isEmpty)
        for item in cases {
            XCTAssertEqual(AgentRefLink.shortId(item.id, peers: item.peers), item.short, item.why)
        }
    }

    func testSharedFixtureLabels() throws {
        let cases = try fixture().labels
        XCTAssertFalse(cases.isEmpty)
        for item in cases {
            XCTAssertEqual(AgentRefLink.labelFor(item.text), item.label, item.text)
        }
    }

    func testSharedFixtureFlatten() throws {
        let cases = try fixture().flatten
        XCTAssertFalse(cases.isEmpty)
        for item in cases {
            let actual = AgentRefLink.flatten(item.text) { target in
                item.titles[target.key]
            }
            XCTAssertEqual(actual, item.plain, item.why)
        }
    }

    func testSharedFixtureTargets() throws {
        let cases = try fixture().targets
        XCTAssertFalse(cases.isEmpty)
        for item in cases {
            XCTAssertEqual(AgentRefLink.targetOfReference(item.raw), item.target, item.why)
        }
    }

    func testParseKeyAndLinkHelpers() {
        XCTAssertEqual(
            AgentRefLink.parseKey("  Codex:AbCd1234  "),
            AgentRefLink.Target(kind: .codex, id: "AbCd1234")
        )
        XCTAssertNil(AgentRefLink.parseKey("codex:ab"))
        XCTAssertNil(AgentRefLink.parseKey("unknown:abcd1234"))
        XCTAssertEqual(
            AgentRefLink.link(kind: .codex, id: "0195a1b2-3c4d-7e8f", title: "Fix [login]"),
            "[Fix (login)](askhuman://agent/codex:0195a1b2-3c4d-7e8f)"
        )
        XCTAssertNil(AgentRefLink.tryLink(kind: .codex, id: "a:b", title: "bad"))
    }

    func testBackslashBeforeNewlineOrMultibyteUtf8() {
        let multiline = "[line one\\\nline two](askhuman://agent/codex:abcd1234)"
        XCTAssertTrue(AgentRefLink.find(in: multiline).isEmpty)

        let utf8Text = "前\\中 [ok](askhuman://agent/codex:abcd1234) 和 [\\文](askhuman://agent/codex:1234)"
        let found = AgentRefLink.find(in: utf8Text)
        XCTAssertEqual(found.map(\.label), ["ok", "\\文"])
        XCTAssertEqual(found.map(\.target.key), ["codex:abcd1234", "codex:1234"])
    }

    func testLinkPolicyRoutesValidAgentRefsAndIgnoresMalformedOnes() {
        let valid = URL(string: "ASKHUMAN://AGENT/Codex:0195a1b2-3c4d-7e8f")!
        XCTAssertEqual(
            LinkPolicy.action(for: valid),
            .agent(AgentRefLink.Target(kind: .codex, id: "0195a1b2-3c4d-7e8f"))
        )
        for bad in [
            "askhuman://agent/",
            "askhuman://agent/unknown:abcd1234",
            "askhuman://agent/codex:abc",
            "askhuman://agent/codex:a..b",
            "askhuman://agent/codex:abcd/efgh",
        ] {
            guard let url = URL(string: bad) else { continue }
            XCTAssertEqual(LinkPolicy.action(for: url), .ignore, bad)
        }
    }
}

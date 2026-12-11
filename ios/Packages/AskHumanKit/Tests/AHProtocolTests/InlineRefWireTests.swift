import Foundation
import Testing
@testable import AHProtocol

@Suite("InlineRef wire compatibility")
struct InlineRefWireTests {
    private struct FixtureFile: Decodable {
        let cases: [FixtureCase]
    }

    private struct FixtureLineRange: Decodable {
        let start: Int
        let end: Int
    }

    private struct FixtureCase: Decodable {
        let raw: String
        let canonical: String
        let ref_key: String
        let line_range: FixtureLineRange?
    }

    @Test("Matches every case in ios/Fixtures/wire-v1/inline_ref_keys.json")
    func matchesWireFixture() throws {
        let thisFile = URL(fileURLWithPath: #filePath)
        let repoRoot = thisFile
            .deletingLastPathComponent() // AHProtocolTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // AskHumanKit
            .deletingLastPathComponent() // Packages
            .deletingLastPathComponent() // ios
            .deletingLastPathComponent() // repo root
        let fixtureURL = repoRoot.appendingPathComponent("ios/Fixtures/wire-v1/inline_ref_keys.json")
        let data = try Data(contentsOf: fixtureURL)
        let fixture = try JSONDecoder().decode(FixtureFile.self, from: data)
        #expect(!fixture.cases.isEmpty)

        for item in fixture.cases {
            let norm = InlineRef.normalize(item.raw)
            #expect(norm != nil, "expected non-nil for \(item.raw)")
            #expect(norm?.canonical == item.canonical, "canonical mismatch for \(item.raw)")
            #expect(norm?.refKey == item.ref_key, "refKey mismatch for \(item.raw)")
            let expectedRange = item.line_range.map { LineRange(start: $0.start, end: $0.end) }
            #expect(norm?.lineRange == expectedRange, "lineRange mismatch for \(item.raw)")
        }
    }

    @Test("InlineAssetRef round-trips camelCase JSON")
    func roundTripsInlineAssetRef() throws {
        let ref = InlineAssetRef(
            refKeys: ["abcd1234efgh5678ijkl"],
            status: .tooLarge,
            asset: nil,
            name: "huge.bin"
        )
        let encoded = try JSONEncoder().encode(ref)
        let json = try JSONSerialization.jsonObject(with: encoded) as? [String: Any]
        #expect(json?["status"] as? String == "too_large")
        #expect(json?["refKeys"] as? [String] == ["abcd1234efgh5678ijkl"])
        let decoded = try JSONDecoder().decode(InlineAssetRef.self, from: encoded)
        #expect(decoded == ref)
    }
}

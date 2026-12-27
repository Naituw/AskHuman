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

    @Test("Absolute document links require projectFileLinks and keep the host's reference key")
    func absoluteAttachmentLinks() throws {
        for (href, path) in [
            ("/docs/report.md", "/docs/report.md"),
            ("C:/docs/report.md", "C:/docs/report.md"),
            (#"C:\work\.env"#, #"C:\work\.env"#),
            ("d:%5Cwork%5C.github%5Cfoo", #"d:\work\.github\foo"#),
            ("C:%5Cwork%5C%2520.md", #"C:\work\%20.md"#),
        ] {
            let dest = href + "#L5-L9"
            #expect(InlineRef.attachmentLink(dest, projectFileLinks: false) == nil)
            let link = try #require(InlineRef.attachmentLink(dest, projectFileLinks: true))
            #expect(link.canonical == path)
            #expect(link.refKey == InlineRef.refKey(forCanonical: path))
            #expect(link.lineRange == LineRange(start: 5, end: 9))
        }
    }

    @Test("Relative links remain available, schemes and network paths stay out of document resolution")
    func relativeAttachmentLinks() {
        for enabled in [false, true] {
            #expect(InlineRef.attachmentLink("../guide.md", projectFileLinks: enabled)?.canonical == "../guide.md")
            for href in [
                "C:relative.md", "x://host/file", "https://example.invalid/file", "tel:123", "file:///docs/a",
                "//host/share", #"\\host\share"#, "%5C%5Chost%5Cshare", "~/file",
            ] {
                #expect(InlineRef.attachmentLink(href, projectFileLinks: enabled) == nil, "\(href)")
            }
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

import Foundation

/// Reads an attachment for in-app preview under `PreviewLimits`: its complete text, or nothing.
public enum PreviewText {
    public enum Outcome: Equatable, Sendable {
        /// The complete text and how to show it: `.rich` with the format's own renderer, `.source`
        /// as plain text (for a format that has a renderer, because it is too large to render).
        case text(String, tier: PreviewLimits.Tier)
        /// Too large for the app, or unreadable: hand the file to the system viewer.
        case external
    }

    public static func load(url: URL, kind: PreviewLimits.Kind) -> Outcome {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return .external }
        defer { try? handle.close() }
        // One byte past the limit tells a file that is exactly at it from one that is over it.
        guard let data = try? handle.read(upToCount: PreviewLimits.sourceBytes + 1) else { return .external }
        return outcome(for: data, kind: kind)
    }

    public static func outcome(for data: Data, kind: PreviewLimits.Kind) -> Outcome {
        let body = data.starts(with: [0xEF, 0xBB, 0xBF]) ? data.dropFirst(3) : data
        let tier = PreviewLimits.decide(kind, PreviewLimits.Measure(kind: kind, utf8: body))
        if tier == .external { return .external }
        return .text(String(decoding: body, as: UTF8.self), tier: tier)
    }

    /// Mark a one-based inclusive line range, preserving the exact text and escaping every part.
    public static func escapedForPre(_ text: String, highlighting lines: LineRange?) -> String {
        guard let lines else { return escapedForPre(text) }
        var start: String.Index?
        var end = text.endIndex
        var number = 0
        text.enumerateSubstrings(in: text.startIndex..., options: [.byLines, .substringNotRequired]) { _, range, _, stop in
            number += 1
            if number == lines.start { start = range.lowerBound }
            if number == lines.end {
                end = range.upperBound
                stop = true
            }
        }
        guard let start else { return escapedForPre(text) }
        return escapedForPre(String(text[..<start]))
            + "<mark>" + escapedForPre(String(text[start..<end])) + "</mark>"
            + escapedForPre(String(text[end...]))
    }

    /// `text` made safe to place inside `<pre>`, where only `&` and `<` are special.
    public static func escapedForPre(_ text: String) -> String {
        var output = [UInt8]()
        output.reserveCapacity(text.utf8.count + text.utf8.count / 32)
        for byte in text.utf8 {
            switch byte {
            case 0x26: output.append(contentsOf: [0x26, 0x61, 0x6D, 0x70, 0x3B])  // &amp;
            case 0x3C: output.append(contentsOf: [0x26, 0x6C, 0x74, 0x3B])  // &lt;
            default: output.append(byte)
            }
        }
        return String(decoding: output, as: UTF8.self)
    }
}

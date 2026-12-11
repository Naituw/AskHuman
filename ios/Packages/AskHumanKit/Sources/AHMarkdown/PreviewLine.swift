import Foundation

/// The one-line preview of a Markdown text that a list row leads with: the text flattened to one plain line, cut
/// after `maxChars` characters. It is not the first line on purpose. An Agent often opens a report with a heading
/// of two or four characters ("Summary"), which says nothing on a row by itself; flattened, the heading is
/// followed by the words under it.
///
/// The same rule runs in Rust (`src-tauri/src/preview_line.rs`), in TypeScript (`src/lib/previewLine.ts`) and
/// here, and all three pass `ios/Fixtures/preview-line/cases.json` (`docs/architecture-invariants.md`). Change the
/// fixture first, then the three implementations.
public enum PreviewLine {
    /// The longest preview a row carries, in Unicode scalar values (not `Character`s: the other two languages
    /// count scalar values and code points).
    public static let maxChars = 100

    /// The one-line preview of `raw`: flattened, then cut after `max` characters. Empty when the text has no words.
    public static func make(_ raw: String, max: Int = maxChars) -> String {
        clip(flatten(raw, stopAfter: max), max: max)
    }

    /// Flattens Markdown to one plain line: the words of every line, without the marks around them, joined by a
    /// space. `stopAfter` bounds the work, not the result: once more than `stopAfter` characters are collected the
    /// rest of the text is not read, so the result is cut at a line, and its first `stopAfter` characters are those
    /// of the whole.
    static func flatten(_ raw: String, stopAfter: Int = .max) -> String {
        var parts: [String] = []
        var length = 0
        var rest = raw.unicodeScalars[...]
        // Lines end at `\n` and at `\r` alone, scalar by scalar: `Character` would hold `\r\n` together, and would
        // end a line at a few more scalars than the other languages do. The empty piece a `\r\n` leaves between
        // its two scalars is blank and skipped.
        while !rest.isEmpty {
            let end = rest.firstIndex { $0 == "\n" || $0 == "\r" } ?? rest.endIndex
            let line = String(rest[..<end]).trimmingCharacters(in: .whitespacesAndNewlines)
            rest = rest[end...].dropFirst()
            if line.isEmpty || isNoise(line) { continue }
            let stripped = markup.reduce(line) { $1.apply(to: $0) }
            let words = stripped.split(whereSeparator: \.isWhitespace).joined(separator: " ")
            if words.isEmpty { continue }
            length += words.unicodeScalars.count + (parts.isEmpty ? 0 : 1)
            parts.append(words)
            if length > stopAfter { break }
        }
        return parts.joined(separator: " ")
    }

    /// Cuts `text` after `max` characters and marks the cut with an ellipsis. A space the cut lands on goes with
    /// it, so there is never one in front of the ellipsis.
    static func clip(_ text: String, max: Int) -> String {
        let scalars = text.unicodeScalars
        guard let cut = scalars.index(scalars.startIndex, offsetBy: max, limitedBy: scalars.endIndex),
              cut < scalars.endIndex else { return text }
        var head = String(scalars[..<cut])
        while let last = head.unicodeScalars.last, CharacterSet.whitespacesAndNewlines.contains(last) {
            head.unicodeScalars.removeLast()
        }
        return head + "…"
    }

    // MARK: the rule

    /// Lines that carry no words: a code fence delimiter, a thematic break and the divider row of a table.
    private static func isNoise(_ line: String) -> Bool {
        if line.unicodeScalars.starts(with: "```".unicodeScalars) { return true }
        let range = NSRange(line.startIndex..., in: line)
        return noiseLines.contains { $0.firstMatch(in: line, range: range) != nil }
    }

    private static let noiseLines = [
        #"^(?:[-*_]\s*){3,}\z"#,
        #"^\|?(?:\s*:?-{3,}:?\s*\|)+\s*(?::?-{3,}:?\s*\|?)?\z"#,
    ].map { try! NSRegularExpression(pattern: $0) }

    /// What Markdown puts around the words of a line, taken off in this order. An underscore only marks emphasis
    /// at the edge of a word, so `feature_flag` keeps its underscore. The classes are spelled out (`[A-Za-z0-9_]`)
    /// because `\w` is Unicode here and ASCII only in JavaScript, and `\z` is the end of the text, which `$`
    /// is not when a line terminator follows.
    private static let markup: [Markup] = [
        Markup(#"^(?:>\s*)+"#, ""),
        Markup(#"^#{1,6}\s+"#, ""),
        Markup(#"^[-*+]\s+(?:\[[ xX]\]\s+)?"#, ""),
        Markup(#"!\[([^\]]*)\]\([^)]*\)"#, "$1"),
        Markup(#"\[([^\]]+)\]\([^)]*\)"#, "$1"),
        Markup(#"`([^`]+)`"#, "$1"),
        Markup(#"~~([^~]+)~~"#, "$1"),
        Markup(#"\*\*([^*]+)\*\*"#, "$1"),
        Markup(#"(^|[^A-Za-z0-9_])__([^_]+)__(?=[^A-Za-z0-9_]|\z)"#, "$1$2"),
        Markup(#"\*([^*]+)\*"#, "$1"),
        Markup(#"(^|[^A-Za-z0-9_])_([^_]+)_(?=[^A-Za-z0-9_]|\z)"#, "$1$2"),
        Markup(#"[`*]"#, ""),
    ]

    private struct Markup {
        let pattern: NSRegularExpression
        let template: String

        init(_ pattern: String, _ template: String) {
            self.pattern = try! NSRegularExpression(pattern: pattern)
            self.template = template
        }

        func apply(to text: String) -> String {
            pattern.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..., in: text), withTemplate: template)
        }
    }
}

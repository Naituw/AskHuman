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
        var fence = ""
        var rest = raw.unicodeScalars[...]
        // Lines end at `\n` and at `\r` alone, scalar by scalar: `Character` would hold `\r\n` together, and would
        // end a line at a few more scalars than the other languages do. The empty piece a `\r\n` leaves between
        // its two scalars is blank and skipped.
        while !rest.isEmpty {
            let end = rest.firstIndex { $0 == "\n" || $0 == "\r" } ?? rest.endIndex
            let line = String(rest[..<end]).trimmingCharacters(in: .whitespacesAndNewlines)
            rest = rest[end...].dropFirst()
            if line.isEmpty { continue }
            if line.hasPrefix("```") || line.hasPrefix("~~~") {
                let marker = line.prefix { $0 == line.first }
                if fence.isEmpty {
                    fence = String(marker)
                    continue
                }
                if marker.hasPrefix(fence), marker == line {
                    fence = ""
                    continue
                }
            }
            if fence.isEmpty && isNoise(line) { continue }
            let stripped = fence.isEmpty ? plainLine(line) : line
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

    /// A thematic break and the divider row of a table.
    private static func isNoise(_ line: String) -> Bool {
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
        Markup(#"~~([^~]+)~~"#, "$1"),
        Markup(#"\*\*([^*]+)\*\*"#, "$1"),
        Markup(#"(^|[^A-Za-z0-9_])__([^_]+)__(?=[^A-Za-z0-9_]|\z)"#, "$1$2"),
        Markup(#"\*([^*]+)\*"#, "$1"),
        Markup(#"(^|[^A-Za-z0-9_])_([^_]+)_(?=[^A-Za-z0-9_]|\z)"#, "$1$2"),
        Markup(#"\*"#, ""),
    ]

    // Match code and escapes before layout breaks. Other angle-bracketed text stays literal.
    private static let inline = try! NSRegularExpression(
        pattern: #"`+([^`]+)`+|`+|\\<|&lt;([Bb][Rr]\s*/?)&gt;|<[Bb][Rr](?:\s(?:[^"'<>]|"[^"]*"|'[^']*')*)?/?>"#
    )
    private static let index = try! NSRegularExpression(pattern: #"`([0-9]+)`"#)

    private static func plainLine(_ line: String) -> String {
        // All source backticks are consumed here. Indexed spans keep their contents out of the markup rules.
        var code: [String] = []
        let masked = replacing(inline, in: line) { source, match in
            if match.range(at: 1).location != NSNotFound {
                code.append(source.substring(with: match.range(at: 1)))
                return "`\(code.count - 1)`"
            }
            if match.range(at: 2).location != NSNotFound {
                return "<\(source.substring(with: match.range(at: 2)))>"
            }
            let token = source.substring(with: match.range)
            if token.hasPrefix("\\") { return String(token.dropFirst()) }
            return token.hasPrefix("`") ? "" : " "
        }
        let text = markup.reduce(masked) { $1.apply(to: $0) }
        if code.isEmpty { return text }
        return replacing(index, in: text) { source, match in
            code[Int(source.substring(with: match.range(at: 1)))!]
        }
    }

    private static func replacing(
        _ pattern: NSRegularExpression, in line: String, with replacement: (NSString, NSTextCheckingResult) -> String
    ) -> String {
        let source = line as NSString
        let matches = pattern.matches(in: line, range: NSRange(location: 0, length: source.length))
        if matches.isEmpty { return line }
        var result = ""
        var start = 0
        for match in matches {
            result += source.substring(with: NSRange(location: start, length: match.range.location - start))
            result += replacement(source, match)
            start = NSMaxRange(match.range)
        }
        return result + source.substring(from: start)
    }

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

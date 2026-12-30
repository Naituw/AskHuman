import Foundation

/// A link to an Agent session inside message text: an ordinary Markdown link whose target is
/// `askhuman://agent/<kind>:<id_or_prefix>` (docs/specs/agent-refs.md §2).
///
/// The same rules live in `src-tauri/src/agent_refs.rs` and `ios/AskHuman/Resources/WebMarkdown/render.js`,
/// and every side is checked against the shared fixture `ios/Fixtures/wire-v1/agent_refs.json`.
/// Named `AgentRefLink` to avoid clashing with `AHProtocol.AgentRef` (`{ kind, label }`).
public enum AgentRefLink {
    /// The start of every inline agent session reference target.
    public static let prefix = "askhuman://agent/"
    /// Shortest accepted `<id_or_prefix>` length.
    public static let minIdChars = 4
    /// Longest accepted `<id_or_prefix>` length.
    public static let maxIdChars = 128
    /// Longest label `labelFor` makes from a session title (Unicode scalar values).
    public static let labelChars = 30
    /// Starting unique prefix length for standard / UUIDv4 session IDs.
    public static let shortIdDefaultChars = 8
    /// Starting unique prefix length for UUIDv7 session IDs (`xxxxxxxx-xxxx-7xxx`).
    public static let shortIdUuidV7Chars = 18

    private static let maxKindChars = 16
    private static let maxLabelBytes = 500
    private static let maxTargetBytes = prefix.utf8.count + maxKindChars + 1 + maxIdChars + 16

    /// The 7 supported Agent kinds allowed in an inline session reference.
    public enum Kind: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
        case claude
        case codex
        case cursor
        case grok
        case pi
        case antigravity
        case dsh

        public var label: String {
            switch self {
            case .claude: "Claude Code"
            case .codex: "Codex"
            case .cursor: "Cursor"
            case .grok: "Grok"
            case .pi: "Pi"
            case .antigravity: "Antigravity"
            case .dsh: "DeepSeek Harness"
            }
        }

        /// Strict ASCII case-insensitive match without trimming internal whitespace.
        public static func parseStrict(_ raw: String) -> Kind? {
            guard !raw.isEmpty, raw.utf8.allSatisfy({ $0 < 0x80 }) else { return nil }
            return Kind(rawValue: AgentRefLink.asciiLower(raw))
        }
    }

    /// Parsed target of an `askhuman://agent/<kind>:<id_or_prefix>` link.
    public struct Target: Equatable, Hashable, Sendable {
        public let kind: Kind
        /// Full session ID or prefix, preserving original case as written.
        public let id: String

        public init(kind: Kind, id: String) {
            self.kind = kind
            self.id = id
        }

        /// Canonical normalized key `"<kind>:<id>"` with lowercase `<kind>`.
        public var key: String { "\(kind.rawValue):\(id)" }
    }

    /// One `[label](askhuman://agent/...)` reference located in Markdown text.
    public struct Found: Equatable, Sendable {
        /// What the author wrote between `[` and `]`, with CommonMark ASCII-punctuation escapes removed.
        public let label: String
        public let target: Target
        /// Range of the whole `[label](askhuman://agent/...)` link in the source string.
        public let range: Range<String.Index>
    }

    // MARK: validation & parsing

    /// Whether `id` is a valid session ID or prefix: 4..=128 ASCII chars in `[A-Za-z0-9_.-]`, rejecting `..`.
    public static func isValidId(_ id: String) -> Bool {
        let bytes = Array(id.utf8)
        guard bytes.count >= minIdChars, bytes.count <= maxIdChars else { return false }
        var prevDot = false
        for b in bytes {
            let ok = (b >= 0x30 && b <= 0x39)
                || (b >= 0x41 && b <= 0x5A)
                || (b >= 0x61 && b <= 0x7A)
                || b == 0x5F // _
                || b == 0x2E // .
                || b == 0x2D // -
            if !ok { return false }
            if b == 0x2E {
                if prevDot { return false }
                prevDot = true
            } else {
                prevDot = false
            }
        }
        return true
    }

    /// Whether a link target aims at `askhuman://agent/` at all (valid or invalid), matched ASCII case-insensitively.
    public static func isAgentTarget(_ target: String) -> Bool {
        let trimmed = target.trimmingCharacters(in: .whitespacesAndNewlines)
        return hasAsciiPrefix(trimmed, prefix)
    }

    /// Parse a bare `"<kind>:<id_or_prefix>"` key with strict validation.
    public static func parseKey(_ raw: String) -> Target? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let colon = trimmed.firstIndex(of: ":") else { return nil }
        let kindRaw = String(trimmed[..<colon])
        let id = String(trimmed[trimmed.index(after: colon)...])
        guard let kind = Kind.parseStrict(kindRaw), isValidId(id) else { return nil }
        return Target(kind: kind, id: id)
    }

    /// Parse an `askhuman://agent/<kind>:<id_or_prefix>` href target.
    public static func parseHref(_ target: String) -> Target? {
        let trimmed = target.trimmingCharacters(in: .whitespacesAndNewlines)
        guard hasAsciiPrefix(trimmed, prefix) else { return nil }
        let rest = String(trimmed.dropFirst(prefix.count))
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let kindRaw = String(rest[..<colon])
        let id = String(rest[rest.index(after: colon)...])
        guard let kind = Kind.parseStrict(kindRaw), isValidId(id) else { return nil }
        return Target(kind: kind, id: id)
    }

    public static func parseHref(_ url: URL) -> Target? {
        parseHref(url.absoluteString)
    }

    /// Build the href target for `(kind, id)`.
    public static func href(kind: Kind, id: String) -> String {
        "\(prefix)\(kind.rawValue):\(id)"
    }

    // MARK: formatting

    /// Sanitize a session's title into a single-line Markdown link label (capped at 30 Unicode scalars, defaulting to `"session"`).
    public static func labelFor(_ text: String) -> String {
        var label = ""
        var count = 0
        var pendingSpace = false
        for scalar in text.unicodeScalars {
            if scalar.properties.isWhitespace {
                pendingSpace = !label.isEmpty
                continue
            }
            if count + (pendingSpace ? 1 : 0) + 1 > labelChars {
                label.append("…")
                return label
            }
            if pendingSpace {
                label.append(" ")
                count += 1
                pendingSpace = false
            }
            switch scalar {
            case "[": label.append("(")
            case "]": label.append(")")
            case "\\": label.append("/")
            case "`": label.append("'")
            default: label.unicodeScalars.append(scalar)
            }
            count += 1
        }
        return label.isEmpty ? "session" : label
    }

    /// Build `[label](askhuman://agent/<kind>:<id>)` when `id` satisfies `isValidId`.
    public static func tryLink(kind: Kind, id: String, title: String? = nil) -> String? {
        guard isValidId(id) else { return nil }
        return link(kind: kind, id: id, title: title)
    }

    /// Build `[label](askhuman://agent/<kind>:<id>)`.
    public static func link(kind: Kind, id: String, title: String? = nil) -> String {
        "[\(labelFor(title ?? ""))](\(href(kind: kind, id: id)))"
    }

    /// Whether `id` is a hyphenated RFC 9562 UUIDv7 (`xxxxxxxx-xxxx-7xxx-yxxx-xxxxxxxxxxxx`).
    public static func isUuidV7(_ id: String) -> Bool {
        let b = Array(id.utf8)
        guard b.count == 36,
              b[8] == 0x2D, b[13] == 0x2D, b[18] == 0x2D, b[23] == 0x2D,
              b[14] == 0x37 else { return false }
        let v = b[19]
        guard v == 0x38 || v == 0x39 || v == 0x61 || v == 0x62 || v == 0x41 || v == 0x42 else { return false }
        for i in 0..<36 where i != 8 && i != 13 && i != 18 && i != 23 {
            let c = b[i]
            let isHex = (c >= 0x30 && c <= 0x39) || (c >= 0x41 && c <= 0x46) || (c >= 0x61 && c <= 0x66)
            if !isHex { return false }
        }
        return true
    }

    /// Compute a UUIDv7-aware shortest unique prefix for `sessionId` among `peers` of the same kind.
    public static func shortId(_ sessionId: String, peers: [String]) -> String {
        let minLen = isUuidV7(sessionId) ? shortIdUuidV7Chars : shortIdDefaultChars
        let scalars = Array(sessionId.unicodeScalars)
        if scalars.count <= minLen { return sessionId }
        let others = peers.filter { $0 != sessionId && !$0.isEmpty }
        var len = minLen
        while len < scalars.count {
            let candidate = String(String.UnicodeScalarView(scalars[..<len]))
            if others.contains(where: { $0.hasPrefix(candidate) }) {
                len += 1
            } else {
                break
            }
        }
        return String(String.UnicodeScalarView(scalars[..<len]))
    }

    // MARK: scanning & flattening

    /// Cheap ASCII case-insensitive substring pre-check before scanning Markdown.
    public static func mayContain(_ text: String) -> Bool {
        let needle = Array(prefix.utf8)
        let haystack = Array(text.utf8)
        guard haystack.count >= needle.count else { return false }
        let limit = haystack.count - needle.count
        for i in 0...limit {
            var matched = true
            for j in 0..<needle.count {
                var b = haystack[i + j]
                if b >= 0x41 && b <= 0x5A { b &+= 32 }
                if b != needle[j] {
                    matched = false
                    break
                }
            }
            if matched { return true }
        }
        return false
    }

    /// Find every inline agent session reference in `text`, in order, skipping fenced code blocks,
    /// inline code spans, and images (`![...]`).
    public static func find(in text: String) -> [Found] {
        guard mayContain(text) else { return [] }
        let utf8 = text.utf8
        let bytes = Array(utf8)
        var results: [Found] = []
        var i = 0
        while i < bytes.count {
            let atLineStart = i == 0 || bytes[i - 1] == 0x0A
            if atLineStart, let end = fencedBlockEnd(bytes: bytes, start: i) {
                i = end
                continue
            }
            switch bytes[i] {
            case 0x5C: // '\\'
                i += (i + 1 < bytes.count && isAsciiPunctuation(bytes[i + 1])) ? 2 : 1
            case 0x60: // '`'
                i = codeSpanEnd(bytes: bytes, start: i)
            case 0x5B where i > 0 && bytes[i - 1] == 0x21: // '!['
                i += 1
            case 0x5B: // '['
                if let match = referenceAt(text: text, bytes: bytes, open: i) {
                    i = match.endOffset
                    results.append(match.found)
                } else {
                    i += 1
                }
            default:
                i += 1
            }
        }
        return results
    }

    /// Extract normalized `"<kind>:<id>"` from a bare `kind:id`, bare `askhuman://agent/...` URL,
    /// or a whole Markdown link `[label](askhuman://agent/...)`.
    public static func targetOfReference(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if let parsed = parseHref(trimmed) { return parsed.key }
        if let parsed = parseKey(trimmed) { return parsed.key }
        let found = find(in: trimmed)
        guard found.count == 1, let only = found.first,
              only.range.lowerBound == trimmed.startIndex,
              only.range.upperBound == trimmed.endIndex else { return nil }
        return only.target.key
    }

    /// Plain-text representation for IM channels and legacy peers:
    /// `[<AgentLabel>] <liveTitle>`, falling back to `[<AgentLabel>] <authorLabel>`, or `[<AgentLabel>]`.
    public static func plain(kind: Kind, authorLabel: String, liveTitle: String? = nil) -> String {
        let agentLabel = kind.label
        let title = liveTitle.flatMap(cleanSingleLine) ?? {
            let trimmed = authorLabel.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        }()
        if let title {
            return "[\(agentLabel)] \(title)"
        }
        return "[\(agentLabel)]"
    }

    /// Flatten all inline agent session references using `resolveTitle` for live title lookup.
    public static func flatten(_ text: String, resolveTitle: (Target) -> String? = { _ in nil }) -> String {
        let found = find(in: text)
        guard !found.isEmpty else { return text }
        var out = ""
        out.reserveCapacity(text.count)
        var cursor = text.startIndex
        for item in found {
            out.append(contentsOf: text[cursor..<item.range.lowerBound])
            out.append(plain(kind: item.target.kind, authorLabel: item.label, liveTitle: resolveTitle(item.target)))
            cursor = item.range.upperBound
        }
        out.append(contentsOf: text[cursor...])
        return out
    }

    // MARK: private helpers

    private static func asciiLower(_ s: String) -> String {
        var bytes = Array(s.utf8)
        for i in bytes.indices where bytes[i] >= 0x41 && bytes[i] <= 0x5A {
            bytes[i] &+= 32
        }
        return String(decoding: bytes, as: UTF8.self)
    }

    private static func hasAsciiPrefix(_ s: String, _ lowercaseAsciiPrefix: String) -> Bool {
        let sb = Array(s.utf8)
        let pb = Array(lowercaseAsciiPrefix.utf8)
        guard sb.count >= pb.count else { return false }
        for i in 0..<pb.count {
            var b = sb[i]
            if b >= 0x41 && b <= 0x5A { b &+= 32 }
            if b != pb[i] { return false }
        }
        return true
    }

    private static func isAsciiPunctuation(_ b: UInt8) -> Bool {
        (b >= 0x21 && b <= 0x2F)
            || (b >= 0x3A && b <= 0x40)
            || (b >= 0x5B && b <= 0x60)
            || (b >= 0x7B && b <= 0x7E)
    }

    private static func unescape(_ label: String) -> String {
        let scalars = Array(label.unicodeScalars)
        var out = String.UnicodeScalarView()
        var i = 0
        while i < scalars.count {
            if scalars[i] == "\\", i + 1 < scalars.count,
               scalars[i + 1].value < 0x80, isAsciiPunctuation(UInt8(scalars[i + 1].value)) {
                out.append(scalars[i + 1])
                i += 2
            } else {
                out.append(scalars[i])
                i += 1
            }
        }
        return String(out)
    }

    private static func cleanSingleLine(_ raw: String) -> String? {
        let mapped = String(raw.unicodeScalars.map { scalar -> Character in
            CharacterSet.controlCharacters.contains(scalar) ? " " : Character(scalar)
        })
        let collapsed = mapped.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return collapsed.isEmpty ? nil : collapsed
    }

    private static func fencedBlockEnd(bytes: [UInt8], start: Int) -> Int? {
        var i = start
        var indent = 0
        while i < bytes.count, bytes[i] == 0x20 {
            indent += 1
            i += 1
        }
        if indent > 3 || i >= bytes.count { return nil }
        let marker = bytes[i]
        guard marker == 0x60 || marker == 0x7E else { return nil } // '`' or '~'
        var length = 0
        while i < bytes.count, bytes[i] == marker {
            length += 1
            i += 1
        }
        if length < 3 { return nil }
        // Advance past opening fence line.
        while i < bytes.count, bytes[i] != 0x0A { i += 1 }
        if i < bytes.count { i += 1 }
        // Search for closing fence line.
        while i < bytes.count {
            var lineEnd = i
            while lineEnd < bytes.count, bytes[lineEnd] != 0x0A { lineEnd += 1 }
            let nextLine = lineEnd < bytes.count ? lineEnd + 1 : bytes.count
            var p = i
            while p < lineEnd, bytes[p] == 0x20 { p += 1 }
            var run = 0
            while p < lineEnd, bytes[p] == marker {
                run += 1
                p += 1
            }
            if run >= length {
                var restOnlyWhitespace = true
                while p < lineEnd {
                    let b = bytes[p]
                    if b != 0x20 && b != 0x09 && b != 0x0D {
                        restOnlyWhitespace = false
                        break
                    }
                    p += 1
                }
                if restOnlyWhitespace { return nextLine }
            }
            i = nextLine
        }
        return bytes.count
    }

    private static func codeSpanEnd(bytes: [UInt8], start: Int) -> Int {
        var length = 0
        while start + length < bytes.count, bytes[start + length] == 0x60 { length += 1 }
        var i = start + length
        while i < bytes.count {
            if bytes[i] != 0x60 {
                i += 1
                continue
            }
            var run = 0
            while i + run < bytes.count, bytes[i + run] == 0x60 { run += 1 }
            if run == length { return i + run }
            i += run
        }
        return start + length
    }

    private static func referenceAt(text: String, bytes: [UInt8], open: Int) -> (found: Found, endOffset: Int)? {
        var i = open + 1
        let labelStart = i
        while true {
            if i - labelStart > maxLabelBytes || i >= bytes.count { return nil }
            let b = bytes[i]
            if b == 0x5C { // '\\'
                i += (i + 1 < bytes.count && isAsciiPunctuation(bytes[i + 1])) ? 2 : 1
            } else if b == 0x5D { // ']'
                break
            } else if b == 0x5B || b == 0x0A { // '[' or '\n'
                return nil
            } else {
                i += 1
            }
        }
        let labelEnd = i
        i += 1
        guard i < bytes.count, bytes[i] == 0x28 else { return nil } // '('
        i += 1
        let targetStart = i
        let reach = min(bytes.count, targetStart + maxTargetBytes)
        var close: Int?
        var j = targetStart
        while j < reach {
            if bytes[j] == 0x29 { // ')'
                close = j
                break
            }
            j += 1
        }
        guard let closeIndex = close else { return nil }
        let rawTarget = String(decoding: bytes[targetStart..<closeIndex], as: UTF8.self)
        guard let target = parseHref(rawTarget) else { return nil }
        let rawLabel = String(decoding: bytes[labelStart..<labelEnd], as: UTF8.self)
        let utf8 = text.utf8
        let startIdx = utf8.index(utf8.startIndex, offsetBy: open)
        let endIdx = utf8.index(utf8.startIndex, offsetBy: closeIndex + 1)
        return (
            Found(label: unescape(rawLabel), target: target, range: startIdx..<endIdx),
            closeIndex + 1
        )
    }
}

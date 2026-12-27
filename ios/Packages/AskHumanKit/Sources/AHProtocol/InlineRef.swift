import CryptoKit
import Foundation

/// One-based inclusive line range parsed from `#L10-L20` fragments or `:10-20` suffixes.
public struct LineRange: Equatable, Hashable, Sendable {
    public let start: Int
    public let end: Int

    public init(start: Int, end: Int) {
        self.start = start
        self.end = max(start, end)
    }
}

/// Canonicalized local Markdown destination, deterministic 20-char base32 `refKey`, and optional line range.
public struct NormalizedInlineHref: Equatable, Hashable, Sendable {
    public let canonical: String
    public let refKey: String
    public let lineRange: LineRange?

    public init(canonical: String, refKey: String, lineRange: LineRange?) {
        self.canonical = canonical
        self.refKey = refKey
        self.lineRange = lineRange
    }
}

/// Cross-language local Markdown reference normalization and `refKey` hashing
/// (`docs/specs/remote-inline-assets.md`), verified against `ios/Fixtures/wire-v1/inline_ref_keys.json`.
public enum InlineRef {
    private static let base32Alphabet = Array("abcdefghijklmnopqrstuvwxyz234567")

    public static func parseLineRange(fromFragment fragment: String) -> LineRange? {
        let trimmed = fragment.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        var rest = trimmed
        if rest.first == "L" || rest.first == "l" {
            rest.removeFirst()
        }
        if let dash = rest.firstIndex(of: "-") {
            let aStr = String(rest[..<dash])
            var bStr = String(rest[rest.index(after: dash)...])
            if bStr.first == "L" || bStr.first == "l" {
                bStr.removeFirst()
            }
            guard !aStr.isEmpty, !bStr.isEmpty,
                  aStr.allSatisfy(\.isASCII), aStr.allSatisfy(\.isNumber),
                  bStr.allSatisfy(\.isASCII), bStr.allSatisfy(\.isNumber),
                  let start = Int(aStr), let end = Int(bStr), start >= 1 else {
                return nil
            }
            return LineRange(start: start, end: max(start, end))
        } else {
            guard !rest.isEmpty, rest.allSatisfy(\.isASCII), rest.allSatisfy(\.isNumber),
                  let start = Int(rest), start >= 1 else {
                return nil
            }
            return LineRange(start: start, end: start)
        }
    }

    public static func stripTrailingLineCol(_ input: String) -> (String, LineRange?) {
        guard let lastColon = input.lastIndex(of: ":") else { return (input, nil) }
        let tail = String(input[input.index(after: lastColon)...])
        guard !tail.isEmpty else { return (input, nil) }

        if tail.allSatisfy(\.isASCII) && tail.allSatisfy(\.isNumber) {
            let beforeLast = String(input[..<lastColon])
            if let prevColon = beforeLast.lastIndex(of: ":") {
                let mid = String(beforeLast[beforeLast.index(after: prevColon)...])
                if !mid.isEmpty && mid.allSatisfy(\.isASCII) && mid.allSatisfy(\.isNumber),
                   let line = Int(mid) {
                    let range = line >= 1 ? LineRange(start: line, end: line) : nil
                    return (String(beforeLast[..<prevColon]), range)
                }
            }
            let range = Int(tail).flatMap { $0 >= 1 ? LineRange(start: $0, end: $0) : nil }
            return (beforeLast, range)
        }

        if let dash = tail.firstIndex(of: "-") {
            let a = String(tail[..<dash])
            let b = String(tail[tail.index(after: dash)...])
            if !a.isEmpty && !b.isEmpty &&
                a.allSatisfy(\.isASCII) && a.allSatisfy(\.isNumber) &&
                b.allSatisfy(\.isASCII) && b.allSatisfy(\.isNumber),
               let start = Int(a), let end = Int(b) {
                let range = start >= 1 ? LineRange(start: start, end: max(start, end)) : nil
                return (String(input[..<lastColon]), range)
            }
        }

        return (input, nil)
    }

    public static func percentDecodeLossy(_ input: String) -> String {
        let bytes = Array(input.utf8)
        var out = String()
        out.reserveCapacity(input.count)
        var i = 0
        while i < bytes.count {
            if bytes[i] == 0x25, i + 2 < bytes.count,
               let hi = hexVal(bytes[i + 1]), let lo = hexVal(bytes[i + 2]) {
                let runStart = i
                var decoded: [UInt8] = []
                decoded.append((hi << 4) | lo)
                i += 3
                while i + 2 < bytes.count, bytes[i] == 0x25,
                      let h = hexVal(bytes[i + 1]), let l = hexVal(bytes[i + 2]) {
                    decoded.append((h << 4) | l)
                    i += 3
                }
                if let valid = String(bytes: decoded, encoding: .utf8) {
                    out.append(valid)
                } else {
                    out.append(String(decoding: bytes[runStart..<i], as: UTF8.self))
                }
                continue
            }
            // Copy next valid UTF-8 scalar run up to next `%`.
            let scalarStart = i
            i += 1
            while i < bytes.count && bytes[i] != 0x25 {
                i += 1
            }
            out.append(String(decoding: bytes[scalarStart..<i], as: UTF8.self))
        }
        return out
    }

    public static func normalize(_ rawDest: String) -> NormalizedInlineHref? {
        let trimmed = rawDest.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let beforeHash: String
        let frag: String?
        if let hashIdx = trimmed.firstIndex(of: "#") {
            beforeHash = String(trimmed[..<hashIdx])
            frag = String(trimmed[trimmed.index(after: hashIdx)...])
        } else {
            beforeHash = trimmed
            frag = nil
        }
        let beforeQuery: String
        if let qIdx = beforeHash.firstIndex(of: "?") {
            beforeQuery = String(beforeHash[..<qIdx])
        } else {
            beforeQuery = beforeHash
        }
        let fragRange = frag.flatMap(parseLineRange(fromFragment:))
        let (noLine, suffixRange) = stripTrailingLineCol(beforeQuery)
        guard !noLine.isEmpty else { return nil }
        let canonical = percentDecodeLossy(noLine)
        guard !canonical.isEmpty else { return nil }
        return NormalizedInlineHref(
            canonical: canonical,
            refKey: refKey(forCanonical: canonical),
            lineRange: fragRange ?? suffixRange
        )
    }

    /// Only eligible project documents can resolve absolute paths. Foundation treats a Windows
    /// drive as a URL scheme, and WebMarkdown can send a backslash as %5C.
    public static func attachmentLink(_ href: String, projectFileLinks: Bool) -> NormalizedInlineHref? {
        guard let link = normalize(href) else { return nil }
        let path = link.canonical
        guard !path.hasPrefix("//"), !path.hasPrefix("\\"), !path.hasPrefix("~") else { return nil }
        if path.hasPrefix("/") || path.range(of: #"^[A-Za-z]:[\\/](?![\\/])"#, options: .regularExpression) != nil {
            return projectFileLinks ? link : nil
        }
        return URL(string: href)?.scheme == nil ? link : nil
    }

    public static func refKey(forCanonical canonical: String) -> String {
        var input = Data("askhuman.inline.ref\0".utf8)
        input.append(contentsOf: canonical.utf8)
        let digest = Array(SHA256.hash(data: input))
        return base32Lower(Array(digest.prefix(12)))
    }

    private static func hexVal(_ b: UInt8) -> UInt8? {
        switch b {
        case 0x30...0x39: return b - 0x30
        case 0x61...0x66: return b - 0x61 + 10
        case 0x41...0x46: return b - 0x41 + 10
        default: return nil
        }
    }

    private static func base32Lower(_ bytes: [UInt8]) -> String {
        var out = String()
        out.reserveCapacity((bytes.count * 8 + 4) / 5)
        var acc: UInt32 = 0
        var bits: UInt32 = 0
        for b in bytes {
            acc = (acc << 8) | UInt32(b)
            bits += 8
            while bits >= 5 {
                bits -= 5
                out.append(base32Alphabet[Int((acc >> bits) & 31)])
            }
        }
        if bits > 0 {
            out.append(base32Alphabet[Int((acc << (5 - bits)) & 31)])
        }
        return out
    }
}

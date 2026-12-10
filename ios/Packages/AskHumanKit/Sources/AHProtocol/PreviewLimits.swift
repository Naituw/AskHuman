import Foundation

/// The preview-limit table shared by every surface that shows an attachment: the Mac popup and
/// history window (local files and the Mac interconnect) and this app.
///
/// The Mac mirror is `src-tauri/src/attachment_preview/limits.rs`. Both implementations are pinned
/// by `ios/Fixtures/preview-limits/cases.json`, so a limit cannot change on one platform without
/// the other.
///
/// The rule they share: a file that can be delivered is always shown in full, either rendered or
/// as its complete source. A prefix of a file is never shown, and a file that fits neither tier is
/// opened with the system viewer instead.
public enum PreviewLimits {
    /// Largest text shown in the app. It equals `Wire.maxAssetBytes`, so a file that reaches this
    /// device can always be read here.
    public static let sourceBytes = 10 * 1024 * 1024
    /// Most lines of complete source still shown; a longer file goes to the system viewer.
    public static let sourceLines = 200_000
    /// Markdown and diffs are rendered only up to this many bytes ...
    public static let renderBytes = 2 * 1024 * 1024
    /// ... and this many lines; a larger file falls back to its source.
    public static let renderLines = 20_000
    /// A diff with a line longer than this falls back to its source.
    public static let diffLineBytes = 16 * 1024
    /// HTML is limited by layout cost, which follows the element count rather than the byte size.
    public static let htmlElements = 100_000

    public enum Kind: String, Sendable, CaseIterable {
        case html, markdown, diff, text
    }

    public enum Tier: String, Sendable {
        /// The format's own renderer.
        case rich
        /// The complete file as plain text.
        case source
        /// Too large to show in the app.
        case external
    }

    /// What `decide` needs to know about a file; `bytes` is the length of the text actually shown.
    public struct Measure: Equatable, Sendable {
        public var bytes: Int
        public var lines: Int
        public var elements: Int
        public var longestLine: Int

        public init(bytes: Int = 0, lines: Int = 0, elements: Int = 0, longestLine: Int = 0) {
            self.bytes = bytes
            self.lines = lines
            self.elements = elements
            self.longestLine = longestLine
        }

        /// Measures only what `kind` is gated on.
        public init(kind: Kind, utf8 data: Data) {
            self.init(
                bytes: data.count,
                lines: PreviewLimits.countLines(in: data),
                elements: kind == .html ? PreviewLimits.countElements(in: data) : 0,
                longestLine: kind == .diff ? PreviewLimits.longestLine(in: data) : 0
            )
        }
    }

    public static func decide(_ kind: Kind, _ measure: Measure) -> Tier {
        if measure.bytes > sourceBytes { return .external }
        let rich: Bool
        switch kind {
        case .text: rich = false
        case .markdown: rich = measure.bytes <= renderBytes && measure.lines <= renderLines
        case .diff:
            rich = measure.bytes <= renderBytes && measure.lines <= renderLines
                && measure.longestLine <= diffLineBytes
        case .html: rich = measure.elements <= htmlElements
        }
        if rich { return .rich }
        return measure.lines > sourceLines ? .external : .source
    }

    /// Lines as `String.split` on newlines counts them: an unterminated last line counts, and a
    /// trailing newline does not add an empty one.
    public static func countLines(in data: Data) -> Int {
        data.withUnsafeBytes { bytes in
            var newlines = 0
            for byte in bytes where byte == 0x0A { newlines += 1 }
            let unterminated = bytes.last.map { $0 != 0x0A } ?? false
            return newlines + (unterminated ? 1 : 0)
        }
    }

    /// Approximate element count: every `<` followed by an ASCII letter opens a tag. Comments and
    /// script bodies can skew it slightly, which is fine for a gate that only needs the magnitude.
    public static func countElements(in data: Data) -> Int {
        data.withUnsafeBytes { bytes in
            var count = 0
            var index = 0
            let end = bytes.count - 1
            while index < end {
                if bytes[index] == 0x3C, isASCIILetter(bytes[index + 1]) { count += 1 }
                index += 1
            }
            return count
        }
    }

    /// Longest line in bytes, not counting a trailing carriage return.
    public static func longestLine(in data: Data) -> Int {
        data.withUnsafeBytes { bytes in
            var longest = 0
            var start = 0
            func close(at end: Int) {
                var length = end - start
                if length > 0, bytes[end - 1] == 0x0D { length -= 1 }
                longest = max(longest, length)
            }
            for index in 0..<bytes.count where bytes[index] == 0x0A {
                close(at: index)
                start = index + 1
            }
            close(at: bytes.count)
            return longest
        }
    }

    private static func isASCIILetter(_ byte: UInt8) -> Bool {
        (byte >= 0x41 && byte <= 0x5A) || (byte >= 0x61 && byte <= 0x7A)
    }
}

import Foundation
import AHProtocol

// What a person may put on a session, and what the editor does before it asks (docs/specs/session-marks.md §2, §6.4).
// The Mac that owns the session decides in the end; these rules only keep the editor from sending what it would refuse.
// They answer as `src/lib/sessionMarks.ts` and the daemon do: `sessionMarkCases.json` holds all three to the same answers.

public enum SessionMarkRules {
    public static let iconPrefix = "i:"
    /// The glyph of a mark that only has a colour.
    public static let defaultGlyph = iconPrefix + "circle"
    public static let maxLabelChars = SessionMarkVocab.maxLabelChars

    public static func isIcon(_ glyph: String) -> Bool { glyph.hasPrefix(iconPrefix) }

    public static func iconName(of glyph: String) -> String { String(glyph.dropFirst(iconPrefix.count)) }

    public static func iconGlyph(_ name: String) -> String { iconPrefix + name }

    public static func isColor(_ id: String) -> Bool { SessionMarkVocab.colorHex[id] != nil }

    private static func inRanges(_ ranges: [ClosedRange<UInt32>], _ scalar: Unicode.Scalar) -> Bool {
        ranges.contains { $0.contains(scalar.value) }
    }

    /// The glyph as it is stored, or `nil` when it is not one: exactly one text character (letters in upper case) that is
    /// not an invisible mark, a lone combining mark or a colour emoji, or the name of a built-in icon.
    public static func normalizeGlyph(_ raw: String) -> String? {
        if raw.hasPrefix(iconPrefix) { return SessionMarkVocab.icons.contains(iconName(of: raw)) ? raw : nil }
        let scalars = Array(raw.unicodeScalars)
        guard scalars.count == 1, let only = scalars.first else { return nil }
        if inRanges(SessionMarkVocab.blockedRanges, only) || inRanges(SessionMarkVocab.emojiRanges, only) { return nil }
        let upper = String(only).uppercased()
        // `ß` becomes two letters: keep the character as it was typed.
        return upper.unicodeScalars.count == 1 ? upper : String(only)
    }

    /// The label as it is stored (white space collapsed, may be empty), or `nil` when it is too long or holds an invisible
    /// mark or a colour emoji.
    public static func normalizeLabel(_ raw: String) -> String? {
        var words: [String] = []
        var word = ""
        for scalar in raw.unicodeScalars {
            if inRanges(SessionMarkVocab.separatorRanges, scalar) {
                if !word.isEmpty { words.append(word) }
                word = ""
            } else if inRanges(SessionMarkVocab.blockedRanges, scalar) || inRanges(SessionMarkVocab.emojiRanges, scalar) {
                return nil
            } else {
                word.unicodeScalars.append(scalar)
            }
        }
        if !word.isEmpty { words.append(word) }
        let label = words.joined(separator: " ")
        return label.unicodeScalars.count <= maxLabelChars ? label : nil
    }

    /// What a draft shows and saves as its glyph: the one typed, else the label's first character, else the plain dot, so a
    /// mark that only has a colour still has a face.
    public static func draftGlyph(glyphInput: String, labelInput: String) -> String {
        let trimmedGlyph = glyphInput.trimmingCharacters(in: .whitespacesAndNewlines)
        if let typed = normalizeGlyph(trimmedGlyph) { return typed }
        let trimmedLabel = labelInput.trimmingCharacters(in: .whitespacesAndNewlines)
        if let first = trimmedLabel.unicodeScalars.first, let glyph = normalizeGlyph(String(first)) { return glyph }
        return defaultGlyph
    }
}

/// A mark as the fields of its editor hold it, before it is a mark.
public struct MarkDraft: Equatable, Sendable {
    public var glyph: String
    public var color: String
    /// A colour nobody picked is only a suggestion: with nothing else typed there is no mark.
    public var colorTouched: Bool
    public var label: String

    public init(glyph: String = "", color: String, colorTouched: Bool = false, label: String = "") {
        self.glyph = glyph
        self.color = color
        self.colorTouched = colorTouched
        self.label = label
    }

    /// The draft of a session's mark, or of no mark yet: `suggested` is the colour offered then.
    public init(of mark: MarkView?, suggested: String) {
        if let mark {
            self.init(glyph: mark.glyph, color: mark.color, colorTouched: true, label: mark.label)
        } else {
            self.init(color: suggested)
        }
    }

    /// The mark this draft comes to, `nil` when nothing was typed or picked.
    public var mark: MarkView? {
        let trimmedLabel = label.trimmingCharacters(in: .whitespacesAndNewlines)
        if glyph.isEmpty && trimmedLabel.isEmpty && !colorTouched { return nil }
        return MarkView(
            glyph: SessionMarkRules.draftGlyph(glyphInput: glyph, labelInput: label), color: color,
            label: SessionMarkRules.normalizeLabel(label) ?? trimmedLabel
        )
    }

    /// Whether the label is one the Mac would take (the editor says so before it sends).
    public var labelIsValid: Bool { SessionMarkRules.normalizeLabel(label) != nil }

    /// Whether the glyph field is empty or holds one the Mac would take.
    public var glyphIsValid: Bool {
        let typed = glyph.trimmingCharacters(in: .whitespacesAndNewlines)
        return typed.isEmpty || SessionMarkRules.normalizeGlyph(typed) != nil
    }
}

/// The marks a phone knows of, Mac by Mac: the last table each Mac sent (docs/specs/session-marks.md §4). The owner Mac is
/// the only writer; the phone shows a copy and asks for changes.
public struct MarkBook: Sendable, Equatable {
    /// Mac id → session key (`{kind}:{sessionId}`) → entry.
    public private(set) var tables: [String: [String: MarkEntry]] = [:]

    public init() {}

    public init(tables: [String: [String: MarkEntry]]) { self.tables = tables }

    public var isEmpty: Bool { tables.values.allSatisfy(\.isEmpty) }

    public func mark(macId: String, agentKey: String?) -> MarkView? {
        guard let agentKey, !agentKey.isEmpty else { return nil }
        return tables[macId]?[agentKey]?.mark
    }

    public func entries(macId: String) -> [MarkEntry] {
        (tables[macId] ?? [:]).values.sorted { $0.key < $1.key }
    }

    public mutating func set(macId: String, entries: [MarkEntry]) {
        if entries.isEmpty {
            tables[macId] = nil
        } else {
            tables[macId] = Dictionary(entries.map { ($0.key, $0) }, uniquingKeysWith: { _, later in later })
        }
    }

    public mutating func remove(macId: String) { tables[macId] = nil }

    /// The marks in use on a Mac, most used first (the most recently written first among equals), without `skip`.
    public func commonMarks(macId: String, skip: MarkView? = nil, limit: Int = 6) -> [MarkView] {
        struct Group {
            var mark: MarkView
            var uses: Int
            var latest: UInt64
        }
        var groups: [Group] = []
        for entry in (tables[macId] ?? [:]).values.sorted(by: { $0.key < $1.key }) {
            let mark = entry.mark
            if let skip, skip == mark { continue }
            if let index = groups.firstIndex(where: { $0.mark == mark }) {
                groups[index].uses += 1
                groups[index].latest = max(groups[index].latest, entry.updatedAtMs)
            } else {
                groups.append(Group(mark: mark, uses: 1, latest: entry.updatedAtMs))
            }
        }
        // `sorted` is not stable, and equals must not shuffle between two refreshes of the same table.
        let ordered = groups.enumerated().sorted { a, b in
            if a.element.uses != b.element.uses { return a.element.uses > b.element.uses }
            if a.element.latest != b.element.latest { return a.element.latest > b.element.latest }
            return a.offset < b.offset
        }
        return ordered.prefix(limit).map(\.element.mark)
    }

    /// A colour no session of the Mac uses yet; the least used one when every colour is taken.
    public func nextFreeColor(macId: String) -> String {
        var uses: [String: Int] = Dictionary(uniqueKeysWithValues: SessionMarkVocab.colors.map { ($0, 0) })
        for entry in (tables[macId] ?? [:]).values { uses[entry.color, default: 0] += 1 }
        var best = SessionMarkVocab.colors[0]
        for color in SessionMarkVocab.colors where (uses[color] ?? 0) < (uses[best] ?? 0) { best = color }
        return best
    }
}

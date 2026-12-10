import Foundation

/// Looks for the words of a search in a run of text, the way the pages of the app do (the desktop popup's find and the
/// web pages of the phone): the case is ignored unless asked for, and a line break or a run of spaces in the text is
/// one space, which is what a reader sees of it. Positions are offsets in `Character`s of the text, which is what an
/// `AttributedString` counts in.
public enum FindMatcher {
    /// A search that finds more than this is cut off, so that a one-letter word in a huge file stays an answer.
    public static let limit = 50_000

    /// Where `query` is in `text`: ranges of character offsets, in order, not overlapping.
    public static func ranges(
        of query: String, in text: String, caseSensitive: Bool, collapsesWhitespace: Bool = true
    ) -> [Range<Int>] {
        let needle = fold(Array(normalized(query)), caseSensitive: caseSensitive)
        guard !needle.isEmpty, !text.isEmpty else { return [] }
        let source = Array(text)
        // The text as it is read: the letters to compare, and where each of them is in the text.
        var hay: [Character] = []
        var origin: [Int] = []
        hay.reserveCapacity(source.count)
        origin.reserveCapacity(source.count)
        var inSpace = false
        for (offset, character) in source.enumerated() {
            if collapsesWhitespace, isSpace(character) {
                if inSpace { continue }
                inSpace = true
                hay.append(" ")
            } else {
                inSpace = false
                hay.append(caseSensitive ? character : lowered(character))
            }
            origin.append(offset)
        }
        guard hay.count >= needle.count else { return [] }
        var found: [Range<Int>] = []
        var index = 0
        let last = hay.count - needle.count
        let first = needle[0]
        while index <= last, found.count < limit {
            if hay[index] == first, matches(hay, at: index, needle: needle) {
                let end = index + needle.count - 1
                // The end of a match that ends in a space that stands for several is where that run ends.
                found.append(origin[index] ..< (origin[end] + runLength(source, from: origin[end], collapsing: collapsesWhitespace && hay[end] == " ")))
                index += needle.count
            } else {
                index += 1
            }
        }
        return found
    }

    private static func matches(_ hay: [Character], at index: Int, needle: [Character]) -> Bool {
        var offset = 1
        while offset < needle.count {
            if hay[index + offset] != needle[offset] { return false }
            offset += 1
        }
        return true
    }

    /// How many characters of the text a read letter stands for: a space that is a run stands for the whole run.
    private static func runLength(_ source: [Character], from start: Int, collapsing: Bool) -> Int {
        guard collapsing else { return 1 }
        var end = start
        while end < source.count, isSpace(source[end]) { end += 1 }
        return max(1, end - start)
    }

    private static func isSpace(_ character: Character) -> Bool {
        character.isWhitespace || character == "\u{00A0}"
    }

    /// The query as the pages take it: no-break spaces are spaces, and a run of spaces is one.
    private static func normalized(_ query: String) -> String {
        var out = ""
        var inSpace = false
        for character in query {
            if isSpace(character) {
                if !inSpace { out.append(" ") }
                inSpace = true
            } else {
                out.append(character)
                inSpace = false
            }
        }
        return out
    }

    private static func fold(_ characters: [Character], caseSensitive: Bool) -> [Character] {
        caseSensitive ? characters : characters.map(lowered)
    }

    /// Lower-cases one character; one that would turn into several keeps its own shape, so that offsets stay aligned.
    private static func lowered(_ character: Character) -> Character {
        let lower = character.lowercased()
        return lower.count == 1 ? lower[lower.startIndex] : character
    }
}

import Foundation
import AHProtocol

enum SkillSlashHelper {
    struct Query {
        let range: NSRange
        let text: String
    }

    // Match the desktop editor's whitespace boundary, including the zero-width no-break space.
    private static let whitespace = CharacterSet.whitespacesAndNewlines
        .union(CharacterSet(charactersIn: "\u{FEFF}"))
        .subtracting(CharacterSet(charactersIn: "\u{0085}\u{200B}"))

    static func query(in text: String, selection: NSRange, hasMarkedText: Bool) -> Query? {
        let text = text as NSString
        let end = selection.location
        guard !hasMarkedText, selection.length == 0, end > 0, end <= text.length else { return nil }

        var start = end
        while start > 0 {
            if let scalar = Unicode.Scalar(text.character(at: start - 1)), whitespace.contains(scalar) { break }
            start -= 1
        }
        guard start < end, text.character(at: start) == 0x2F else { return nil }
        return Query(
            range: NSRange(location: start, length: end - start),
            text: text.substring(with: NSRange(location: start + 1, length: end - start - 1))
        )
    }

    struct Group: Identifiable {
        var id: SkillScope { scope }
        let scope: SkillScope
        let skills: [SkillOption]
    }

    static func groups(in skills: [SkillOption], matching query: String) -> [Group] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let matches = needle.isEmpty ? skills : skills.filter {
            $0.name.localizedCaseInsensitiveContains(needle)
                || $0.displayName?.localizedCaseInsensitiveContains(needle) == true
                || $0.description?.localizedCaseInsensitiveContains(needle) == true
        }
        let grouped = Dictionary(grouping: matches, by: \.scope)
        return [SkillScope.project, .user, .plugin, .builtin].compactMap { scope in
            grouped[scope].map { Group(scope: scope, skills: $0) }
        }
    }
}

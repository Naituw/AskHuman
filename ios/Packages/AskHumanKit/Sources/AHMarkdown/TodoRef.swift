import Foundation

/// A link to a todo inside message text: an ordinary Markdown link whose target is `askhuman://todo/<id>`
/// (docs/specs/todo-collaboration.md §6). The label is the author's own words; the id is the only part a machine reads.
///
/// The same rules are written in `src-tauri/src/todo_refs.rs` and `src/lib/todoRefs.ts` and in `render.js` for the web
/// page, and are checked against the shared fixture `ios/Fixtures/wire-v1/todo_refs.json` on every side.
public enum TodoRef {
    /// The start of every reference target.
    public static let prefix = "askhuman://todo/"
    /// The longest id a reference may carry; real ids are UUIDs.
    static let maxIdChars = 64

    /// Whether `id` can be the id of a reference: letters, digits, `-` and `_`.
    public static func isValidId(_ id: String) -> Bool {
        let bytes = id.utf8
        return !bytes.isEmpty && bytes.count <= maxIdChars && bytes.allSatisfy {
            ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x41 && $0 <= 0x5a) || ($0 >= 0x61 && $0 <= 0x7a) || $0 == 0x2d || $0 == 0x5f
        }
    }

    /// Whether a link target is aimed at a todo at all, valid id or not. The scheme and host are matched without
    /// regard to case.
    public static func isTodoTarget(_ target: String) -> Bool {
        let trimmed = target.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.lowercased().hasPrefix(prefix)
    }

    /// The id a link target names, if the target is a todo reference. The id is returned as written.
    public static func id(ofHref target: String) -> String? {
        let trimmed = target.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.lowercased().hasPrefix(prefix) else { return nil }
        let id = String(trimmed.dropFirst(prefix.count))
        return isValidId(id) ? id : nil
    }

    public static func id(of url: URL) -> String? { id(ofHref: url.absoluteString) }
}

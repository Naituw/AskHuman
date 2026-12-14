import Foundation

public enum WideBlockHeuristic {
    private static let textLanguages: Set<String> = [
        "text", "txt", "plain", "plaintext", "markdown", "md", "log", "output", "prompt", "quote", "note", "doc",
    ]
    private static let border = try! NSRegularExpression(pattern: #"^\s*\+[-=+]+\+\s*$"#)
    private static let pipeRow = try! NSRegularExpression(pattern: #"^\s*\|.*\|\s*$"#)
    // East Asian Wide and Fullwidth BMP scalars occupy a second display column. Supplementary
    // ideographs already occupy two UTF-16 positions in both regex engines.
    private static let wideCharacter = try! NSRegularExpression(pattern: #"[[\p{ea=W}\p{ea=F}]&[\u0000-\uFFFF]]"#)
    private static let gap = try! NSRegularExpression(pattern: #"(?<=\S) {3,}(?=\S)"#)

    public static func shouldDefaultWrap(language: String?, text: String) -> Bool {
        if let token = language?.split(whereSeparator: \.isWhitespace).first,
           !textLanguages.contains(token.lowercased()) { return false }
        if text.unicodeScalars.contains(where: { (0x2500...0x257F).contains($0.value) }) { return false }

        var borders = 0
        var pipeRows = 0
        var counts: [Int: Int] = [:]
        for line in text.split(whereSeparator: \.isNewline) {
            let string = String(line)
            let range = NSRange(string.startIndex..., in: string)
            if border.firstMatch(in: string, range: range) != nil {
                borders += 1
                if borders == 2 { return false }
            }
            if pipeRow.firstMatch(in: string, range: range) != nil {
                pipeRows += 1
                if pipeRows == 2 { return false }
            }
            guard line.contains("   ") else { continue }
            let columns = wideCharacter.stringByReplacingMatches(in: string, range: range, withTemplate: "$0$0")
            // Count distinct lines within two display columns of a common center (as in render.js).
            var centers = Set<Int>()
            for match in gap.matches(in: columns, range: NSRange(columns.startIndex..., in: columns)) {
                for center in (NSMaxRange(match.range) - 2)...(NSMaxRange(match.range) + 2) {
                    if centers.insert(center).inserted {
                        counts[center, default: 0] += 1
                        if counts[center] == 3 { return false }
                    }
                }
            }
        }
        return true
    }

    public static func markdownTable(from table: MarkdownTable) -> String {
        guard !table.header.isEmpty else { return "" }
        func row(_ cells: [String]) -> String { "| " + cells.joined(separator: " | ") + " |" }
        let separators = table.header.indices.map { index in
            switch table.alignments.indices.contains(index) ? table.alignments[index] : .leading {
            case .leading: return "---"
            case .center: return ":---:"
            case .trailing: return "---:"
            }
        }
        let body = table.rows.map { cells in
            row(table.header.indices.map { cells.indices.contains($0) ? markdownCell(cells[$0]) : "" })
        }
        return ([row(table.header.map(markdownCell)), row(separators)] + body).joined(separator: "\n")
    }

    private static func markdownCell(_ cell: AttributedString) -> String {
        var result = ""
        for run in cell.runs {
            var text = String(cell[run.range].characters)
            let intent = run[AttributeScopes.FoundationAttributes.InlinePresentationIntentAttribute.self] ?? []
            if intent.contains(.code) {
                let longest = text.split(whereSeparator: { $0 != "`" }).map(\.count).max() ?? 0
                let fence = String(repeating: "`", count: longest + 1)
                let spacesAtBothEnds = text.hasPrefix(" ") && text.hasSuffix(" ") && text.contains { $0 != " " }
                let pad = text.hasPrefix("`") || text.hasSuffix("`") || spacesAtBothEnds ? " " : ""
                text = fence + pad + text + pad + fence
            } else {
                text = text.replacingOccurrences(of: #"&(?=[#A-Za-z][A-Za-z0-9]*;)"#, with: "&amp;", options: .regularExpression)
                for literal in ["\\", "*", "_", "`", "[", "]", "<", "~"] {
                    text = text.replacingOccurrences(of: literal, with: "\\" + literal)
                }
            }
            text = text.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).joined(separator: "<br>")
            if intent.contains(.stronglyEmphasized) { text = "**" + text + "**" }
            if intent.contains(.emphasized) { text = "*" + text + "*" }
            if intent.contains(.strikethrough) { text = "~~" + text + "~~" }
            if let url = run[AttributeScopes.FoundationAttributes.LinkAttribute.self] { text = "[" + text + "](<" + url.absoluteString + ">)" }
            result += text.replacingOccurrences(of: "|", with: "\\|")
        }
        return result
    }
}

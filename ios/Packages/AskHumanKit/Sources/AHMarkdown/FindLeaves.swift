import Foundation

/// Where a run of text is in a rendered document: the index of the block (a list item, a table row and cell) at each
/// level of the tree, from the outside in. A view draws the leaf it is at, and the search of the document says which
/// words of it to mark.
public typealias FindPath = [Int]

/// A run of a document's text that a search looks through, whole.
public struct FindLeaf: Equatable, Sendable {
    public let path: FindPath
    public let text: String
    /// Whether the line breaks and runs of spaces in the text are one space to the reader (a paragraph) or are as
    /// they are (code).
    public let collapsesWhitespace: Bool

    public init(path: FindPath, text: String, collapsesWhitespace: Bool = true) {
        self.path = path
        self.text = text
        self.collapsesWhitespace = collapsesWhitespace
    }
}

extension MarkdownBlock {
    /// The text of the blocks that a reader can read, as leaves in reading order.
    ///
    /// The path of a leaf follows how the blocks are drawn: a block of the document is `[index]`; a list item's blocks
    /// are `[list, item, block]`; a quote's, `[quote, block]`; a table's cells are `[table, 0, column]` for the header
    /// and `[table, 1 + row, column]` for a row. The drawing code builds the same paths, so that a leaf finds its marks.
    public static func findLeaves(of blocks: [MarkdownBlock]) -> [FindLeaf] {
        var leaves: [FindLeaf] = []
        collect(blocks, prefix: [], into: &leaves)
        return leaves
    }

    private static func collect(_ blocks: [MarkdownBlock], prefix: FindPath, into leaves: inout [FindLeaf]) {
        for (index, block) in blocks.enumerated() {
            let path = prefix + [index]
            switch block {
            case .heading(_, let text), .paragraph(let text):
                append(String(text.characters), at: path, to: &leaves)
            case .list(_, _, let items):
                for (itemIndex, item) in items.enumerated() {
                    collect(item.blocks, prefix: path + [itemIndex], into: &leaves)
                }
            case .quote(let inner):
                collect(inner, prefix: path, into: &leaves)
            case .code(_, let text):
                append(text, at: path, to: &leaves, collapsesWhitespace: false)
            case .table(let table):
                for (column, cell) in table.header.enumerated() {
                    append(String(cell.characters), at: path + [0, column], to: &leaves)
                }
                for (row, cells) in table.rows.enumerated() {
                    for (column, cell) in cells.enumerated() {
                        append(String(cell.characters), at: path + [1 + row, column], to: &leaves)
                    }
                }
            case .image(_, let alt):
                append(alt, at: path, to: &leaves)
            case .rule:
                break
            }
        }
    }

    private static func append(_ text: String, at path: FindPath, to leaves: inout [FindLeaf], collapsesWhitespace: Bool = true) {
        guard !text.isEmpty else { return }
        leaves.append(FindLeaf(path: path, text: text, collapsesWhitespace: collapsesWhitespace))
    }
}

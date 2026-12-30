import SwiftUI
import AHCore
import AHMarkdown

/// Renders Markdown as native SwiftUI blocks.
struct MarkdownView: View {
    let text: String
    var baseFont: Font = .body

    @Environment(LinkPresenter.self) private var links
    @Environment(\.todoRefs) private var todoRefs
    @Environment(\.agentRefContext) private var agentRefContext
    @Environment(AppStore.self) private var store: AppStore?
    /// The search of the screen, which the text takes part in (see `Find/`).
    @Environment(\.findSession) private var session
    @Environment(\.inlineFiles) private var inlineFiles
    @State private var find = TextFind()

    var body: some View {
        // Isolate `.id(text)` inside a concrete container so MarkdownView never exposes an explicit
        // ViewList ID to parent containers like `ViewThatFits`, which asserts unique child IDs.
        VStack(alignment: .leading, spacing: 0) {
            MarkdownBlocks(blocks: MarkdownCache.blocks(for: text), baseFont: baseFont)
                .id(text)
        }
        .environment(\.textFind, session == nil ? nil : find)
        .modifier(WideBlockPresentation())
        .textSelection(.enabled)
        .environment(\.openURL, OpenURLAction { url in
            if inlineFiles?.open(url.absoluteString) == true { return .handled }
            let resolvedAgents = agentRefContext.map { ctx in
                AgentRefs(macId: ctx.macId, refs: ctx.refs, liveAgents: store?.agentItems(filter: .mac(ctx.macId)) ?? [])
            }
            return links.request(url, todoRefs: todoRefs, agentRefs: resolvedAgents)
        })
        .frame(maxWidth: .infinity, alignment: .leading)
        .onAppear { syncFind() }
        .onChange(of: text) { syncFind() }
        .onChange(of: session.map(ObjectIdentifier.init)) { syncFind() }
        .onDisappear { find.leave() }
    }

    private func syncFind() {
        find.setLeaves(session == nil ? [] : MarkdownBlock.findLeaves(of: MarkdownCache.blocks(for: text)))
        find.join(session)
    }
}

private extension AttributedString {
    /// Inline code gets the light background it has in the Mac popup (the monospaced font is the system's).
    var withCodeBackground: AttributedString {
        // (Looked up by attribute type: the key-path form of these lookups warns under strict concurrency.)
        var copy = self
        for run in runs where run[AttributeScopes.FoundationAttributes.InlinePresentationIntentAttribute.self]?.contains(.code) == true {
            copy[run.range][AttributeScopes.SwiftUIAttributes.BackgroundColorAttribute.self] = Color(.tertiarySystemFill)
        }
        return copy
    }
}

/// Parsed documents, so that scrolling and redraws do not parse again.
enum MarkdownCache {
    private final class Box {
        let blocks: [MarkdownBlock]
        init(_ blocks: [MarkdownBlock]) { self.blocks = blocks }
    }

    // NSCache is thread-safe.
    nonisolated(unsafe) private static let cache: NSCache<NSString, Box> = {
        let cache = NSCache<NSString, Box>()
        cache.countLimit = 200
        return cache
    }()

    static func blocks(for text: String) -> [MarkdownBlock] {
        let key = text as NSString
        if let hit = cache.object(forKey: key) { return hit.blocks }
        let blocks = MarkdownParser.parse(text)
        cache.setObject(Box(blocks), forKey: key)
        return blocks
    }
}

private struct MarkdownBlocks: View {
    let blocks: [MarkdownBlock]
    let baseFont: Font
    /// Where the blocks are in the document (`MarkdownBlock.findLeaves`): what each leaf looks for to mark its hits.
    var path: FindPath = []

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { index, block in
                MarkdownBlockView(block: block, baseFont: baseFont, path: path + [index])
            }
        }
    }
}

private struct MarkdownBlockView: View {
    let block: MarkdownBlock
    let baseFont: Font
    /// The block's own place in the document.
    let path: FindPath

    var body: some View {
        switch block {
        case .heading(let level, let text):
            FindLeafText(text: text.withCodeBackground, path: path)
                .font(Self.headingFont(level))
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, level <= 2 ? 4 : 0)
                .accessibilityAddTraits(.isHeader)
        case .paragraph(let text):
            FindLeafText(text: text.withCodeBackground, path: path)
                .font(baseFont)
                .fixedSize(horizontal: false, vertical: true)
        case .list(let ordered, let start, let items):
            MarkdownList(ordered: ordered, start: start, items: items, baseFont: baseFont, path: path)
        case .quote(let blocks):
            HStack(alignment: .top, spacing: 10) {
                RoundedRectangle(cornerRadius: 1.5).fill(Color(.tertiaryLabel)).frame(width: 3)
                MarkdownBlocks(blocks: blocks, baseFont: baseFont, path: path)
                    .foregroundStyle(.secondary)
            }
            .fixedSize(horizontal: false, vertical: true)
        case .code(let language, let text):
            CodeBlock(language: language, text: text, path: path)
        case .table(let table):
            MarkdownTableView(table: table, path: path)
        case .image(_, let alt):
            ImagePlaceholder(alt: alt, path: path)
        case .rule:
            Divider()
        }
    }

    static func headingFont(_ level: Int) -> Font {
        switch level {
        case 1: .title2.weight(.bold)
        case 2: .title3.weight(.bold)
        case 3: .headline
        default: .subheadline.weight(.semibold)
        }
    }
}

private struct MarkdownList: View {
    let ordered: Bool
    let start: Int
    let items: [MarkdownListItem]
    let baseFont: Font
    let path: FindPath

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(Array(items.enumerated()), id: \.offset) { index, item in
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(ordered ? "\(start + index)." : "•")
                        .font(baseFont)
                        .foregroundStyle(.secondary)
                        .frame(minWidth: ordered ? 22 : 10, alignment: .trailing)
                    MarkdownBlocks(blocks: item.blocks, baseFont: baseFont, path: path + [index])
                }
            }
        }
    }
}

private struct CodeBlock: View {
    let language: String?
    let text: String
    let path: FindPath
    @Environment(\.expandMarkdownBlock) private var expand
    @State private var wrapped: Bool

    init(language: String?, text: String, path: FindPath) {
        self.language = language
        self.text = text
        self.path = path
        _wrapped = State(initialValue: WideBlockHeuristic.shouldDefaultWrap(language: language, text: text))
    }

    private var code: some View {
        CodeText(text: text, path: path)
    }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            code.fixedSize()
                .frame(maxWidth: .infinity, alignment: .leading)
                .overlay(alignment: .topTrailing) { BlockCopyButton(label: Text("Copy code")) { text } }
            VStack(alignment: .leading, spacing: 6) {
                BlockBar(title: language ?? "", isMonospaceTitle: true, copyLabel: Text("Copy code"), copy: { text }, expand: {
                    expand(WideBlockItem(.code(language: language, text: text, initialWrap: wrapped)), nil, false)
                }) {
                    Button { wrapped.toggle() } label: {
                        Label("Wrap", systemImage: "arrow.turn.down.left")
                    }
                    .modifier(BlockBarIconButton(active: wrapped))
                    .accessibilityAddTraits(wrapped ? .isSelected : [])
                }
                if wrapped {
                    code.fixedSize(horizontal: false, vertical: true)
                } else {
                    ScrollView(.horizontal) { code.fixedSize() }
                }
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(.tertiarySystemFill), in: RoundedRectangle(cornerRadius: 10))
    }
}

/// The code of a block, in its monospaced font, with the hits of a search marked.
private struct CodeText: View {
    let text: String
    let path: FindPath
    @Environment(\.textFind) private var find

    var body: some View {
        Group {
            if let find {
                Text(AttributedString(text).marked(find.hits[path]))
                    .background(FindProbe(find: find, path: path))
            } else {
                Text(verbatim: text)
            }
        }
        .font(.system(.footnote, design: .monospaced))
    }
}

private struct BlockBar<Mode: View>: View {
    let title: String
    var isMonospaceTitle = false
    let copyLabel: Text
    let copy: () -> String
    let expand: () -> Void
    @ViewBuilder let mode: () -> Mode

    var body: some View {
        HStack(spacing: 4) {
            Text(verbatim: title)
                .font(isMonospaceTitle ? .system(.caption, design: .monospaced).weight(.medium) : .caption.weight(.medium))
                .monospacedDigit()
                .lineLimit(1)
            Spacer(minLength: 4)
            mode()
            Button(action: expand) { Label("Expand", systemImage: "arrow.up.left.and.arrow.down.right") }
                .modifier(BlockBarIconButton())
            BlockCopyButton(label: copyLabel, text: copy)
        }
        .foregroundStyle(.secondary)
        .frame(minHeight: 32)
    }
}

private struct BlockBarIconButton: ViewModifier {
    var active = false
    var tint: Color = .accentColor

    func body(content: Content) -> some View {
        content
            .labelStyle(.iconOnly)
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(active ? tint : .secondary)
            .frame(width: 28, height: 28)
            .background(
                active ? tint.opacity(0.16) : .clear,
                in: RoundedRectangle(cornerRadius: 6, style: .continuous)
            )
            .overlay {
                if active {
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .strokeBorder(tint.opacity(0.32), lineWidth: 1)
                }
            }
            .contentShape(Rectangle())
            .buttonStyle(.plain)
    }
}

private struct BlockCopyButton: View {
    let label: Text
    let text: () -> String
    @State private var copied = false

    var body: some View {
        Button {
            UIPasteboard.general.string = text()
            copied = true
        } label: {
            Label { label } icon: { Image(systemName: copied ? "checkmark" : "doc.on.doc") }
        }
        .modifier(BlockBarIconButton(active: copied, tint: .green))
        .task(id: copied) {
            guard copied else { return }
            try? await Task.sleep(for: .seconds(1.5))
            copied = false
        }
    }
}

private struct MarkdownTableView: View {
    let table: MarkdownTable
    let path: FindPath
    @Environment(\.expandMarkdownBlock) private var expand
    @State private var card = false
    @State private var viewport: CGFloat = 0

    private var markdown: String { WideBlockHeuristic.markdownTable(from: table) }

    var body: some View {
        if card {
            VStack(alignment: .leading, spacing: 6) {
                controls
                MarkdownTableCards(table: table, path: path)
            }
        } else {
            ViewThatFits(in: .horizontal) {
                FittingTableWidth {
                    MarkdownTableGrid(table: table).hidden()
                    MarkdownTableGrid(table: table, uncapped: true, path: path)
                }
                VStack(alignment: .leading, spacing: 0) {
                    controls
                    ScrollView(.horizontal) { MarkdownTableGrid(table: table, viewport: viewport, path: path) }
                        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { viewport = $0 }
                }
            }
        }
    }

    private var controls: some View {
        BlockBar(title: String(localized: "\(table.header.count) × \(table.rows.count)"), copyLabel: Text("Copy table"), copy: { markdown }, expand: {
            expand(WideBlockItem(.table(
                title: String(localized: "Table"), content: .native(table), initialCard: card
            )), nil, false)
        }) {
            if !table.rows.isEmpty {
                // Keep the Cards symbol constant so the active highlight always matches Card mode.
                Button { card.toggle() } label: {
                    Label(card ? String(localized: "Table") : String(localized: "Card"), systemImage: "rectangle.grid.1x2")
                }
                .modifier(BlockBarIconButton(active: card))
                .accessibilityAddTraits(card ? .isSelected : [])
            }
        }
        .padding(.horizontal, 8)
    }
}

/// Measures natural width with capped cells so `ViewThatFits` decides whether the table fits
/// horizontally, then lays out the uncapped grid across the available container width.
private struct FittingTableWidth: Layout {
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard subviews.count == 2 else { return .zero }
        let natural = subviews[0].sizeThatFits(.unspecified)
        guard let width = proposal.width else { return natural }
        return subviews[1].sizeThatFits(ProposedViewSize(width: width, height: proposal.height))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard subviews.count == 2 else { return }
        subviews[0].place(at: bounds.origin, proposal: .zero)
        subviews[1].place(at: bounds.origin, proposal: ProposedViewSize(width: bounds.width, height: bounds.height))
    }
}

/// The text of a table cell, with its hits marked when the cell takes part in a search.
private struct FindCellText: View {
    let text: AttributedString
    let path: FindPath?

    var body: some View {
        if let path {
            FindLeafText(text: text, path: path)
        } else {
            Text(text)
        }
    }
}

struct MarkdownTableGrid: View {
    let table: MarkdownTable
    var viewport: CGFloat = 0
    var uncapped = false
    /// Where the table is in the document, when its cells take part in a search (a copy that is only measured has none).
    var path: FindPath?

    var body: some View {
        Grid(alignment: .topLeading, horizontalSpacing: 0, verticalSpacing: 0) {
            row(table.header, header: true, number: 0)
            ForEach(table.rows.indices, id: \.self) { index in
                Divider().gridCellUnsizedAxes(.horizontal)
                row(table.rows[index], header: false, number: 1 + index)
            }
        }
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Color(.separator), lineWidth: 0.5))
        .clipShape(RoundedRectangle(cornerRadius: 8))
    }

    private func row(_ cells: [AttributedString], header: Bool, number: Int) -> some View {
        GridRow(alignment: .top) {
            ForEach(cells.indices, id: \.self) { column in
                let align = table.alignments.indices.contains(column) ? table.alignments[column] : .leading
                let position: Alignment = align == .leading ? .topLeading : align == .center ? .top : .topTrailing
                let cell = FindCellText(text: cells[column].withCodeBackground, path: path.map { $0 + [number, column] })
                    .font(header ? .subheadline.weight(.semibold) : .subheadline)
                    .multilineTextAlignment(align == .leading ? .leading : align == .center ? .center : .trailing)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .frame(minWidth: 64, maxWidth: uncapped ? nil : 240, maxHeight: .infinity, alignment: position)
                    .background(header ? Color(.secondarySystemBackground) : Color(.systemBackground))
                if column == 0, viewport > 0, table.header.count >= 3 {
                    cell.overlay(alignment: .trailing) { Divider() }.visualEffect { content, geometry in
                        let left = geometry.frame(in: .scrollView(axis: .horizontal)).minX
                        let pinned = geometry.size.width <= viewport * 0.35 && left < 0
                        return content.offset(x: pinned ? -left : 0)
                    }
                    .zIndex(1)
                } else {
                    cell
                }
            }
        }
    }
}

struct MarkdownTableCards: View {
    let table: MarkdownTable
    /// Where the table is in the document, when its cells take part in a search.
    var path: FindPath?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(table.rows.indices, id: \.self) { index in
                Grid(alignment: .topLeading, horizontalSpacing: 12, verticalSpacing: 6) {
                    ForEach(table.rows[index].indices, id: \.self) { column in
                        GridRow(alignment: .top) {
                            if table.header.indices.contains(column) {
                                FindCellText(text: table.header[column], path: path.map { $0 + [0, column] }).foregroundStyle(.secondary)
                            }
                            FindCellText(text: table.rows[index][column].withCodeBackground, path: path.map { $0 + [1 + index, column] })
                        }
                    }
                }
                .font(.subheadline)
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(.secondarySystemBackground), in: RoundedRectangle(cornerRadius: 8))
            }
        }
    }
}

/// Pictures in the text are not fetched yet; the alt text stands in for them.
private struct ImagePlaceholder: View {
    let alt: String
    let path: FindPath

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "photo").foregroundStyle(.secondary)
            FindLeafText(text: AttributedString(alt.isEmpty ? String(localized: "Image") : alt), path: path)
                .font(.footnote)
                .foregroundStyle(.secondary)
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(.tertiarySystemFill), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}

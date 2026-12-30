import SwiftUI
import UIKit
import AHCore
import AHMarkdown
import AHProtocol

/// The files that came with a request: the pictures as a grid of squares, the other files as rows.
/// A picture opens in a viewer that pages through all the pictures; a file opens on its own.
struct AssetList: View {
    let macId: String
    let assets: [AssetRef]
    var composer: AnswerComposer? = nil
    var allowsAnnotations: Bool = false
    @State private var shown: Shown?

    /// What the sheet holds.
    private enum Shown: Identifiable {
        case pictures(from: String)
        case file(AssetRef)

        var id: String {
            switch self {
            case .pictures(let start): "pictures-\(start)"
            case .file(let asset): "file-\(asset.assetId)"
            }
        }
    }

    private func badgeCount(for asset: AssetRef) -> Int {
        guard allowsAnnotations, let composer else { return 0 }
        return composer.annotationCount(forAsset: asset.assetId)
    }

    var body: some View {
        let images = assets.filter { $0.kind == .image }
        let files = assets.filter { $0.kind != .image }
        VStack(alignment: .leading, spacing: 8) {
            if !images.isEmpty {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 96, maximum: 140), spacing: 8)], alignment: .leading, spacing: 8) {
                    ForEach(images, id: \.assetId) { asset in
                        Button { shown = .pictures(from: asset.assetId) } label: {
                            ImageThumbnail(asset: asset, annotationCount: badgeCount(for: asset))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(asset.name)
                        .accessibilityIdentifier("asset-picture-\(asset.assetId)")
                        .attachmentDrag(macId: macId, asset: asset)
                    }
                }
            }
            ForEach(files, id: \.assetId) { asset in
                Button { shown = .file(asset) } label: {
                    FileRow(asset: asset, annotationCount: badgeCount(for: asset))
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("asset-file-\(asset.assetId)")
                .attachmentDrag(macId: macId, asset: asset)
            }
        }
        .sheet(item: $shown) { shown in
            switch shown {
            case .pictures(let start):
                ImageGalleryViewer(
                    macId: macId, images: images, start: start,
                    composer: composer, annotatable: allowsAnnotations
                )
                .coversFind()
            case .file(let asset):
                AssetViewer(
                    macId: macId, asset: asset,
                    composer: composer, allowsAnnotations: allowsAnnotations
                )
            }
        }
    }
}

extension AssetRef: @retroactive Identifiable {
    public var id: String { assetId }
}

func attachmentThumbnail(at url: URL, maxPixelSize: Int) -> UIImage? {
    guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
    let options: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceThumbnailMaxPixelSize: maxPixelSize,
    ]
    guard let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
    return UIImage(cgImage: cg)
}

/// A square cell with the picture cropped to fill it. The square alone sets the size: a picture that is
/// wide or tall only fills it and is clipped, so it can neither spill out of its cell nor cover the next.
struct ImageThumbnail: View {
    let asset: AssetRef
    var cornerRadius: CGFloat = 10
    /// A small cell (the strip of a history card) has room for the sign only: no words on its "Too large" mark.
    var compact = false
    var annotationCount: Int = 0

    @Environment(AppStore.self) private var store
    @State private var fallbackImage: UIImage?
    @State private var fallbackAssetId: String?

    var body: some View {
        let thumbnail = asset.thumbnailData.flatMap { UIImage(data: $0) }
        let cachedURL = thumbnail == nil ? store.cachedAssetURL(for: asset) : nil
        let fallback = fallbackAssetId == asset.assetId ? fallbackImage : nil
        Color(.tertiarySystemFill)
            .aspectRatio(1, contentMode: .fit)
            .overlay {
                if let image = thumbnail ?? fallback {
                    Image(uiImage: image)
                        .resizable()
                        .scaledToFill()
                } else {
                    Image(systemName: "photo").foregroundStyle(.secondary)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
            .overlay(alignment: .topTrailing) {
                if annotationCount > 0 {
                    Text("\(annotationCount)")
                        .font(.caption2.weight(.bold))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Color.purple, in: Capsule())
                        .padding(4)
                }
            }
            .overlay(alignment: .bottomLeading) {
                if asset.tooLarge {
                    if compact {
                        Image(systemName: "exclamationmark.triangle.fill").font(.caption2).foregroundStyle(.orange).padding(3)
                    } else {
                        Chip(text: "Too large", systemImage: "exclamationmark.triangle.fill", tint: .orange).padding(4)
                    }
                }
            }
            .task(id: "\(asset.assetId)|\(cachedURL?.path ?? "")") {
                guard thumbnail == nil, let cachedURL else {
                    fallbackImage = nil
                    fallbackAssetId = nil
                    // A disk hit publishes its path and starts this task again with the URL.
                    if thumbnail == nil { _ = await store.cachedAssetFile(for: asset) }
                    return
                }
                let image = await Task.detached(priority: .utility) {
                    attachmentThumbnail(at: cachedURL, maxPixelSize: 360)
                }.value
                guard !Task.isCancelled else { return }
                fallbackAssetId = asset.assetId
                fallbackImage = image
            }
    }
}

struct FileRow: View {
    let asset: AssetRef
    var annotationCount: Int = 0

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: asset.kind.symbol)
                .font(.title3)
                .foregroundStyle(.tint)
                .frame(width: 28)
            VStack(alignment: .leading, spacing: 1) {
                FindableText(text: asset.name).font(.subheadline).lineLimit(1).truncationMode(.middle)
                Text(asset.tooLarge ? String(localized: "Too large to download") : Int(asset.size).formatted(.file))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
            if annotationCount > 0 {
                Text("\(annotationCount)")
                    .font(.caption2.weight(.bold))
                    .foregroundStyle(.white)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2)
                    .background(Color.purple, in: Capsule())
            }
            Image(systemName: "chevron.right").font(.caption).foregroundStyle(.tertiary)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .background(Color(.tertiarySystemFill), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}

extension Int {
    func formatted(_ style: ByteCountFormatStyle) -> String { style.format(Int64(self)) }
}

// MARK: viewer

/// One file of any kind in a sheet of its own.
struct AssetViewer: View {
    let macId: String
    let asset: AssetRef
    var composer: AnswerComposer? = nil
    var allowsAnnotations: Bool = false

    @Environment(\.dismiss) private var dismiss
    @Environment(AppStore.self) private var store
    @State private var viewings = AssetViewings()
    @State var showRaw = false
    @State private var markdownHost = AnnotationHost()
    @State private var showNoteComposer = false
    @State private var quoteDraft = ""
    @State private var noteDraft = ""
    @State private var lineDraft = ""
    /// The search of the file (see `Find/`).
    @State private var find = FindSession()

    private var allowsHtmlRenderedAnnotations: Bool {
        guard allowsAnnotations, let composer else { return false }
        return store.allowsHtmlAnnotations(macId: macId, ask: composer.ask)
    }

    private var canAnnotateDocument: Bool {
        allowsAnnotations && composer != nil && (asset.kind == .markdown || asset.kind == .text || asset.kind == .diff || asset.kind == .html)
    }

    private var markdownNotes: MessageNotes? {
        guard allowsAnnotations, asset.kind == .markdown, let composer else { return nil }
        return MessageNotes(composer: composer, host: markdownHost, attachmentAssetId: asset.assetId)
    }

    var body: some View {
        let viewing = viewings.viewing(macId: macId, asset: asset)
        let existingNotes = composer?.textAnnotations(forAsset: asset.assetId) ?? []
        NavigationStack {
            VStack(spacing: 0) {
                if asset.kind == .markdown || asset.kind == .html {
                    Picker(String(localized: "asset.view.mode", defaultValue: "View"), selection: $showRaw) {
                        Text(asset.kind == .html ? String(localized: "Preview") : String(localized: "asset.view.rendered", defaultValue: "Rendered")).tag(false)
                        Text(String(localized: "asset.view.source", defaultValue: "Source")).tag(true)
                    }
                    .pickerStyle(.segmented)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                }
                AssetPage(
                    viewing: viewing, showRaw: showRaw, markdownNotes: markdownNotes,
                    htmlComposer: composer, allowsHtmlAnnotations: allowsHtmlRenderedAnnotations
                )
            }
            .findable(find, enabled: asset.kind.hasSearchableText)
            .navigationTitle(asset.name)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    CloseToolbarButton { dismiss() }
                        .accessibilityIdentifier("asset-close")
                }
                ToolbarItemGroup(placement: .primaryAction) {
                    if asset.kind.hasSearchableText { FindToolbarButton(session: find) }
                    if canAnnotateDocument && (showRaw || (asset.kind != .markdown && asset.kind != .html)) {
                        Button {
                            quoteDraft = ""
                            noteDraft = ""
                            lineDraft = ""
                            showNoteComposer = true
                        } label: {
                            Label(
                                existingNotes.isEmpty
                                    ? String(localized: "Add annotation")
                                    : "\(String(localized: "Add annotation")) (\(existingNotes.count))",
                                systemImage: "text.badge.plus"
                            )
                        }
                        .accessibilityIdentifier("asset-add-annotation")
                    }
                    // The file once it is on the phone.
                    if let file = viewing.file {
                        ShareLink(item: file)
                    }
                }
            }
            .sheet(item: $markdownHost.editing, onDismiss: { markdownHost.closed() }) { edit in
                if let composer {
                    AttachmentMarkdownNoteSheet(
                        edit: edit,
                        asset: asset,
                        composer: composer,
                        host: markdownHost
                    )
                    .coversFind()
                }
            }
            .sheet(isPresented: $showNoteComposer) {
                NavigationStack {
                    Form {
                        Section(String(localized: "asset.annotate.passage", defaultValue: "Passage")) {
                            TextField(
                                String(localized: "asset.annotate.quotePlaceholder", defaultValue: "Quoted text…"),
                                text: $quoteDraft,
                                axis: .vertical
                            )
                            .lineLimit(2...5)
                            if showRaw || asset.kind != .markdown {
                                TextField(
                                    String(localized: "asset.annotate.linePlaceholder", defaultValue: "Line number (optional, e.g. 42 or 42-45)"),
                                    text: $lineDraft
                                )
                                .keyboardType(.numbersAndPunctuation)
                            }
                        }
                        Section(String(localized: "Add annotation")) {
                            TextField("Write your question or comment…", text: $noteDraft, axis: .vertical)
                                .lineLimit(3...6)
                        }
                        if !existingNotes.isEmpty {
                            Section("\(String(localized: "asset.annotate.existing", defaultValue: "Existing notes")) (\(existingNotes.count))") {
                                ForEach(Array(existingNotes.enumerated()), id: \.offset) { idx, entry in
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text("“\(entry.quote)”").font(.caption).foregroundStyle(.secondary).lineLimit(2)
                                        Text(entry.note).font(.subheadline)
                                    }
                                    .swipeActions(edge: .trailing) {
                                        Button(role: .destructive) {
                                            composer?.removeTextAttachmentAnnotation(assetId: asset.assetId, entryIndex: idx)
                                        } label: {
                                            Label("Delete", systemImage: "trash")
                                        }
                                    }
                                }
                            }
                        }
                    }
                    .navigationTitle(asset.name)
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) {
                            CancelToolbarButton { showNoteComposer = false }
                        }
                        ToolbarItem(placement: .confirmationAction) {
                            ConfirmToolbarButton("Save", systemImage: "checkmark") {
                                let (lineStart, lineEnd) = Self.parseLineRange(lineDraft)
                                let viewMode: TextAnnotationViewMode = (showRaw || asset.kind == .text) ? .raw : .rendered
                                _ = composer?.addTextAttachmentAnnotation(
                                    assetId: asset.assetId, name: asset.name, viewMode: viewMode,
                                    quote: quoteDraft, note: noteDraft,
                                    lineStart: lineStart, lineEnd: lineEnd
                                )
                                showNoteComposer = false
                            }
                            .disabled(quoteDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                                || noteDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        }
                    }
                }
                .coversFind()
                .presentationDetents([.medium, .large])
            }
        }
    }

    private static func parseLineRange(_ raw: String) -> (Int?, Int?) {
        let cleaned = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "L", with: "")
            .replacingOccurrences(of: "l", with: "")
        guard !cleaned.isEmpty else { return (nil, nil) }
        let parts = cleaned.split(separator: "-", maxSplits: 1).compactMap { Int($0.trimmingCharacters(in: .whitespaces)) }
        guard let first = parts.first, first > 0 else { return (nil, nil) }
        if parts.count == 2, parts[1] >= first { return (first, parts[1]) }
        return (first, first)
    }
}

/// What a viewer shows of one attachment: it is downloaded from the Mac once it is on screen, then
/// previewed by type. A picture a Mac makes a preview of comes as that first (`AssetViewing`).
struct AssetPage: View {
    let viewing: AssetViewing
    /// Whether the page is on show or beside the one that is. Only such a page is fetched and drawn; a
    /// page further off is a placeholder (and lets go of its picture), as a gallery may hold many.
    var near = true
    /// How far the page keeps clear of the top and the sides: the bar of a viewer lies over those edges. A picture rests
    /// inside this area and, once zoomed, can be dragged out under the bar; the other states of the page stay inside it.
    var clear = EdgeInsets()
    var showRaw = false
    var markdownNotes: MessageNotes? = nil
    var htmlComposer: AnswerComposer? = nil
    var allowsHtmlAnnotations = false
    var imageMarks: [ImageMark] = []
    var imageTool: ImageAnnotationTool = .browse
    var selectedMarkNumber: Binding<Int?> = .constant(nil)
    var readonlyAnnotations = true
    var canAddAnnotation = false
    var onAddImageMark: (ImageMarkGeometry) -> Void = { _ in }
    var onUpdateImageNote: (Int, String) -> Void = { _, _ in }
    var onDeleteImageMark: (Int) -> Void = { _ in }

    @Environment(AppStore.self) private var store
    @State private var attempt = 0

    private var asset: AssetRef { viewing.asset }

    /// What starts a download: the first time the page is near, and every "Try again".
    private struct Fetch: Equatable {
        var attempt: Int
        var near: Bool
    }

    var body: some View {
        Group {
            switch viewing.phase {
            case .loading(let fraction):
                waiting(fraction).padding(clear)
            case .ready(let shown):
                if near {
                    AssetContent(
                        macId: viewing.macId, url: shown.url, asset: asset, clear: clear,
                        showRaw: showRaw, markdownNotes: markdownNotes,
                        htmlComposer: htmlComposer, allowsHtmlAnnotations: allowsHtmlAnnotations,
                        imageMarks: imageMarks, imageTool: imageTool, selectedMarkNumber: selectedMarkNumber,
                        readonlyAnnotations: readonlyAnnotations, canAddAnnotation: canAddAnnotation,
                        onAddImageMark: onAddImageMark, onUpdateImageNote: onUpdateImageNote,
                        onDeleteImageMark: onDeleteImageMark
                    )
                } else {
                    waiting(nil).padding(clear)
                }
            case .failed(let message):
                ContentUnavailableView {
                    Label("Could not open the file", systemImage: "exclamationmark.triangle")
                } description: {
                    Text(message)
                } actions: {
                    Button("Try again") { attempt += 1 }.buttonStyle(.borderedProminent)
                }
                .padding(clear)
            }
        }
        .task(id: Fetch(attempt: attempt, near: near)) {
            guard near else { return }
            await viewing.load(store: store)
        }
    }

    /// The thumbnail, and how far the download is (when it is going on).
    private func waiting(_ fraction: Double?) -> some View {
        VStack(spacing: 14) {
            if let data = asset.thumbnailData, let image = UIImage(data: data) {
                Image(uiImage: image).resizable().scaledToFit().frame(maxHeight: 160).clipShape(RoundedRectangle(cornerRadius: 12))
            }
            if let fraction {
                ProgressView(value: fraction).frame(maxWidth: 220)
                Text("Downloading from the origin device…").font(.footnote).foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

private struct AssetContent: View {
    let macId: String
    let url: URL
    let asset: AssetRef
    var clear = EdgeInsets()
    var showRaw = false
    var markdownNotes: MessageNotes? = nil
    var htmlComposer: AnswerComposer? = nil
    var allowsHtmlAnnotations = false
    var imageMarks: [ImageMark] = []
    var imageTool: ImageAnnotationTool = .browse
    var selectedMarkNumber: Binding<Int?> = .constant(nil)
    var readonlyAnnotations = true
    var canAddAnnotation = false
    var onAddImageMark: (ImageMarkGeometry) -> Void = { _ in }
    var onUpdateImageNote: (Int, String) -> Void = { _, _ in }
    var onDeleteImageMark: (Int) -> Void = { _ in }
    @Environment(AppStore.self) private var store
    @Environment(\.attachmentRequestID) private var requestID
    @Environment(\.dismiss) private var dismiss

    @ViewBuilder
    var body: some View {
        if asset.kind == .image {
            // `viewer-picture-<id>` is the picture itself (its frame moves and grows with the zoom); `viewer-zoom-<id>` is the
            // area it can be moved in, which runs under the bar of the viewer.
            PictureContent(
                url: url, name: asset.name, identifier: "viewer-picture-\(asset.assetId)", clear: clear,
                marks: imageMarks, tool: imageTool, selectedMarkNumber: selectedMarkNumber,
                readonlyAnnotations: readonlyAnnotations, canAddAnnotation: canAddAnnotation,
                onAddImageMark: onAddImageMark, onUpdateImageNote: onUpdateImageNote,
                onDeleteImageMark: onDeleteImageMark
            ) {
                AttachmentDrag.provider(store: store, macId: macId, asset: asset, requestID: requestID) { dismiss() }
            }
                .accessibilityIdentifier("viewer-zoom-\(asset.assetId)")
        } else {
            // Do not wrap full-sheet file content in `attachmentDrag`: a drag recognizer on the
            // whole page hijacks long-press text selection in Markdown, source, diff, and plain text.
            fileContent
                .accessibilityIdentifier("asset-file-preview")
        }
    }

    @ViewBuilder private var fileContent: some View {
        switch asset.kind {
        case .image:
            EmptyView()
        case .markdown:
            TextFile(url: url, kind: .markdown) { text, tier in
                if showRaw || tier == .source {
                    SourceText(text: text, url: url, fileName: asset.name, language: "markdown")
                } else {
                    ScrollView {
                        WebMarkdownView(text: text, notes: markdownNotes)
                            .attachmentLinks(macId: macId, asset: asset)
                            .agentLinks(macId: macId, refs: [])
                            .pageMargins()
                            .padding(.vertical)
                    }
                }
            }
        case .html:
            TextFile(url: url, kind: .html) { text, tier in
                if showRaw || tier == .source {
                    SourceText(text: text, url: url, fileName: asset.name, language: "html")
                } else {
                    HtmlAnnotationWorkspaceView(
                        source: text,
                        target: .attachment(assetId: asset.assetId, name: asset.name),
                        composer: htmlComposer,
                        allowsAnnotations: allowsHtmlAnnotations
                    )
                }
            }
        case .diff:
            TextFile(url: url, kind: .diff) { text, tier in
                if showRaw || tier == .source {
                    SourceText(text: text, url: url, fileName: asset.name, language: "diff")
                } else {
                    DiffView(text: text)
                }
            }
        case .text:
            TextFile(url: url, kind: .text) { text, _ in
                SourceText(text: text, url: url, fileName: asset.name)
            }
        case .pdf:
            PDFContent(url: url)
        case .other:
            QuickLookPreview(url: url).ignoresSafeArea(edges: .bottom)
        }
    }
}

/// A picture that has arrived. It is opened once and then kept, so a gallery that re-evaluates its pages
/// while it scrolls does not hand the image view a new (and so newly decoded) image each time. When the file at `url` is
/// replaced by another (a preview by the original), the picture is swapped in the same view, which keeps its zoom.
private struct PictureContent: View {
    @State private var picture: UIImage?
    @State private var displayedRect: CGRect = .zero
    let url: URL
    let name: String
    let identifier: String
    let clear: EdgeInsets
    let marks: [ImageMark]
    let tool: ImageAnnotationTool
    let selectedMarkNumber: Binding<Int?>
    let readonlyAnnotations: Bool
    let canAddAnnotation: Bool
    let onAddImageMark: (ImageMarkGeometry) -> Void
    let onUpdateImageNote: (Int, String) -> Void
    let onDeleteImageMark: (Int) -> Void
    let dragProvider: () -> NSItemProvider

    init(
        url: URL, name: String, identifier: String, clear: EdgeInsets,
        marks: [ImageMark] = [], tool: ImageAnnotationTool = .browse,
        selectedMarkNumber: Binding<Int?> = .constant(nil),
        readonlyAnnotations: Bool = true, canAddAnnotation: Bool = false,
        onAddImageMark: @escaping (ImageMarkGeometry) -> Void = { _ in },
        onUpdateImageNote: @escaping (Int, String) -> Void = { _, _ in },
        onDeleteImageMark: @escaping (Int) -> Void = { _ in },
        dragProvider: @escaping () -> NSItemProvider
    ) {
        _picture = State(initialValue: UIImage(contentsOfFile: url.path))
        self.url = url
        self.name = name
        self.identifier = identifier
        self.clear = clear
        self.marks = marks
        self.tool = tool
        self.selectedMarkNumber = selectedMarkNumber
        self.readonlyAnnotations = readonlyAnnotations
        self.canAddAnnotation = canAddAnnotation
        self.onAddImageMark = onAddImageMark
        self.onUpdateImageNote = onUpdateImageNote
        self.onDeleteImageMark = onDeleteImageMark
        self.dragProvider = dragProvider
    }

    var body: some View {
        Group {
            if let picture {
                ZoomableImage(
                    image: picture,
                    clear: NSDirectionalEdgeInsets(top: clear.top, leading: clear.leading, bottom: clear.bottom, trailing: clear.trailing),
                    label: name, identifier: identifier, dragProvider: dragProvider,
                    panEnabled: readonlyAnnotations || tool == .browse,
                    onDisplayedRectChange: { rect in displayedRect = rect }
                )
                .overlay {
                    if !readonlyAnnotations || !marks.isEmpty {
                        ImageAnnotationOverlayView(
                            imageRect: displayedRect,
                            marks: marks,
                            tool: readonlyAnnotations ? .browse : tool,
                            selectedNumber: selectedMarkNumber,
                            readonly: readonlyAnnotations,
                            canAdd: canAddAnnotation,
                            onAdd: onAddImageMark,
                            onUpdateNote: onUpdateImageNote,
                            onDelete: onDeleteImageMark
                        )
                    }
                }
                .ignoresSafeArea(edges: .bottom)
            } else {
                ContentUnavailableView("Not a readable image", systemImage: "photo.badge.exclamationmark")
            }
        }
        .onChange(of: url) { _, changed in
            picture = UIImage(contentsOfFile: changed.path)
        }
    }
}

/// Reads a text file whole and shows it under the shared `PreviewLimits`: rendered, or as its complete
/// source when it is too large to render, or in the system viewer when it is too large for either.
/// A prefix of the file is never shown.
private struct TextFile<Content: View>: View {
    let url: URL
    let kind: PreviewLimits.Kind
    @ViewBuilder let content: (String, PreviewLimits.Tier) -> Content
    @State private var loaded: PreviewText.Outcome?

    var body: some View {
        Group {
            switch loaded {
            case .text(let text, let tier):
                VStack(spacing: 0) {
                    // Plain text is the file itself; only a format that has a renderer can be "too large to render".
                    if tier == .source, kind != .text {
                        Label("Too large to render. The complete source is shown.", systemImage: "doc.plaintext")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                            .padding(8)
                            .accessibilityIdentifier("asset-degraded-notice")
                    }
                    content(text, tier)
                }
            case .external:
                QuickLookPreview(url: url).ignoresSafeArea(edges: .bottom)
            case nil:
                ProgressView()
            }
        }
        .task(id: url) {
            let url = url, kind = kind
            loaded = await Task.detached { PreviewText.load(url: url, kind: kind) }.value
        }
    }
}

struct DiffView: View {
    let text: String
    /// The search of the screen (see `Find/`): the lines are searched as data, and the rows that are drawn mark their hits.
    @Environment(\.findSession) private var session
    @State private var find = TextFind()

    var body: some View {
        let lines = text.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        ScrollViewReader { proxy in
            ScrollView([.vertical, .horizontal]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(lines.enumerated()), id: \.offset) { index, line in
                        FindLeafText(text: AttributedString(line.isEmpty ? " " : line), path: [index])
                            .font(.system(.footnote, design: .monospaced))
                            .textSelection(.enabled)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 1)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(background(for: line))
                    }
                }
                .frame(minWidth: 320, alignment: .leading)
            }
            .environment(\.textFind, session == nil ? nil : find)
            .onAppear {
                // The rows are drawn as they come near, so a hit is brought into view by the scroll view, not by a row.
                find.scroller = { path, anchor in
                    guard let row = path.first else { return }
                    withAnimation(UIAccessibility.isReduceMotionEnabled ? nil : .easeInOut(duration: 0.2)) {
                        proxy.scrollTo(row, anchor: anchor)
                    }
                }
                syncFind(lines)
            }
            .onChange(of: text) { syncFind(lines) }
            .onChange(of: session.map(ObjectIdentifier.init)) { syncFind(lines) }
            .onDisappear { find.leave() }
        }
    }

    private func syncFind(_ lines: [String]) {
        guard session != nil else {
            find.setLeaves([])
            find.join(nil)
            return
        }
        find.setLeaves(lines.enumerated().compactMap { index, line in
            line.isEmpty ? nil : FindLeaf(path: [index], text: line, collapsesWhitespace: false)
        })
        find.join(session)
    }

    private func background(for line: String) -> Color {
        if line.hasPrefix("+++") || line.hasPrefix("---") { return Color(.tertiarySystemFill) }
        if line.hasPrefix("@@") { return Color.blue.opacity(0.14) }
        if line.hasPrefix("+") { return Color.green.opacity(0.2) }
        if line.hasPrefix("-") { return Color.red.opacity(0.2) }
        return .clear
    }
}

/// Native editor sheet for annotations created by long-press selection inside a Markdown attachment,
/// matching `AnnotationEditorSheet`'s layout and controls.
private struct AttachmentMarkdownNoteSheet: View {
    let edit: AnnotationEdit
    let asset: AssetRef
    let composer: AnswerComposer
    let host: AnnotationHost

    @State private var text: String
    @State private var confirmDiscard = false
    @FocusState private var focused: Bool

    init(edit: AnnotationEdit, asset: AssetRef, composer: AnswerComposer, host: AnnotationHost) {
        self.edit = edit
        self.asset = asset
        self.composer = composer
        self.host = host
        if case .existing(let id) = edit.target {
            let entries = composer.textAnnotations(forAsset: asset.assetId)
            let idx = id - 1
            _text = State(initialValue: entries.indices.contains(idx) ? entries[idx].note : "")
        } else {
            _text = State(initialValue: "")
        }
    }

    private var existingIndex: Int? {
        guard case .existing(let id) = edit.target else { return nil }
        let idx = id - 1
        let entries = composer.textAnnotations(forAsset: asset.assetId)
        return entries.indices.contains(idx) ? idx : nil
    }

    private var quote: String {
        switch edit.target {
        case .new(let selection): return selection.quote
        case .existing(let id):
            let entries = composer.textAnnotations(forAsset: asset.assetId)
            let idx = id - 1
            return entries.indices.contains(idx) ? entries[idx].quote : ""
        }
    }

    private var trimmed: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var title: LocalizedStringKey { existingIndex == nil ? "Add annotation" : "Edit annotation" }
    private var discardQuestion: LocalizedStringKey {
        existingIndex == nil ? "Discard this annotation?" : "Discard your changes?"
    }

    private var hasUnsavedText: Bool {
        switch edit.target {
        case .new:
            return !trimmed.isEmpty
        case .existing:
            guard let idx = existingIndex else { return false }
            let entries = composer.textAnnotations(forAsset: asset.assetId)
            return trimmed != entries[idx].note
        }
    }

    private var canCommit: Bool {
        guard !trimmed.isEmpty else { return false }
        if existingIndex != nil { return true }
        return composer.canAddAttachmentAnnotation(for: .attachment(assetId: asset.assetId, name: asset.name))
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    PassageQuote(text: quote)
                    TextField("Write your question or comment…", text: $text, axis: .vertical)
                        .lineLimit(4...10)
                        .focused($focused)
                        .padding(14)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(
                            Color(.secondarySystemGroupedBackground),
                            in: RoundedRectangle(cornerRadius: 18, style: .continuous)
                        )
                        .onChange(of: text) { _, new in
                            if new.count > Wire.maxNoteChars { text = String(new.prefix(Wire.maxNoteChars)) }
                        }
                    if let idx = existingIndex {
                        Button("Delete annotation", role: .destructive) {
                            composer.removeTextAttachmentAnnotation(assetId: asset.assetId, entryIndex: idx)
                            host.editing = nil
                        }
                        .padding(.horizontal, 4)
                    }
                }
                .pageMargins()
                .padding(.top, 8)
            }
            .scrollDismissesKeyboard(.never)
            .background(Color(.systemGroupedBackground))
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    CancelToolbarButton {
                        if hasUnsavedText { confirmDiscard = true } else { host.editing = nil }
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    if existingIndex == nil {
                        ConfirmToolbarButton("Add", systemImage: "arrow.up", action: commit)
                            .disabled(!canCommit)
                    } else {
                        ConfirmToolbarButton("Save", systemImage: "checkmark", action: commit)
                            .disabled(!canCommit)
                    }
                }
            }
        }
        .presentationDetents([.medium, .large])
        .interactiveDismissDisabled(hasUnsavedText)
        .confirmationDialog(discardQuestion, isPresented: $confirmDiscard, titleVisibility: .visible) {
            Button("Discard", role: .destructive) { host.editing = nil }
            Button("Keep editing", role: .cancel) {}
        }
        .task { focused = true }
    }

    private func commit() {
        guard canCommit else { return }
        switch edit.target {
        case .new(let selection):
            _ = composer.addTextAttachmentAnnotation(
                assetId: asset.assetId,
                name: asset.name,
                viewMode: .rendered,
                quote: selection.quote,
                note: text,
                heading: host.selectionHeading,
                start: selection.start,
                end: selection.end
            )
        case .existing:
            if let idx = existingIndex {
                _ = composer.updateTextAttachmentAnnotation(assetId: asset.assetId, entryIndex: idx, note: text)
            }
        }
        host.editing = nil
    }
}

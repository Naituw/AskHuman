import AHCore
import AHProtocol
import SwiftUI

extension EnvironmentValues {
    @Entry var inlineFiles: InlineFiles?
    @Entry var allowsAttachmentLinks = false
    @Entry var sourceLines: LineRange?
}

/// Only the Mac's references for this message may open a viewer. The webpage supplies
/// the destination (including its line suffix), never a file path to fetch or an asset ID.
struct InlineFiles {
    struct Entry: Encodable {
        let status: InlineAssetStatus
        let assetId: String?
        let thumbnail: Data?
        var annotationCount: Int = 0
    }

    let refs: [InlineAssetRef]
    let counts: [String: Int]
    let present: @MainActor (InlineAssetRef, LineRange?, CGRect?) -> Void
    var projectFileLinks = false
    var thumbnail: (@MainActor (String) async -> String?)?
    var resolve: (@MainActor (NormalizedInlineHref, CGRect?) -> Void)?

    var webMap: [String: Entry] {
        var map = [String: Entry]()
        for ref in refs {
            var entry = Entry(status: ref.status, assetId: ref.asset?.assetId, thumbnail: ref.asset?.thumbnailData)
            for key in ref.refKeys {
                entry.annotationCount = counts[key, default: 0]
                map[key] = entry
            }
        }
        return map
    }

    @MainActor
    @discardableResult
    func open(_ href: String, anchor: CGRect? = nil) -> Bool {
        guard let link = InlineRef.normalize(href) else { return false }
        let eligible = !link.canonical.hasPrefix("/") || (projectFileLinks && !link.canonical.hasPrefix("//"))
        if let resolve, eligible, !link.canonical.hasPrefix("~"),
           !link.canonical.hasPrefix("\\"), URL(string: href)?.scheme == nil {
            resolve(link, anchor)
            return true
        }
        guard let ref = refs.first(where: { $0.refKeys.contains(link.refKey) }) else { return false }
        present(ref, link.lineRange, anchor)
        return true
    }
}

extension View {
    func attachmentLinks(macId: String, asset: AssetRef) -> some View {
        modifier(InlineFilePresentation(macId: macId, refs: [], composer: nil, parent: asset))
    }

    func inlineFiles(macId: String, refs: [InlineAssetRef], composer: AnswerComposer? = nil) -> some View {
        modifier(InlineFilePresentation(macId: macId, refs: refs, composer: composer))
    }
}

private struct InlineFilePresentation: ViewModifier {
    let macId: String
    let refs: [InlineAssetRef]
    let composer: AnswerComposer?
    var parent: AssetRef?
    @Environment(AppStore.self) private var store
    @Environment(\.allowsAttachmentLinks) private var allowsAttachmentLinks
    @State private var tapped: NormalizedInlineHref?
    @State private var resolved: [String: AssetRef] = [:]

    private struct Preview: Identifiable {
        let asset: AssetRef
        let lines: LineRange?
        var id: String { asset.assetId }
    }

    @State private var preview: Preview?
    @State private var reason: String?
    @State private var anchor: CGRect?

    private var counts: [String: Int] {
        guard let composer else { return [:] }
        var counts = [String: Int]()
        for ref in refs {
            guard let asset = ref.asset else { continue }
            let count = composer.annotationCount(forAsset: asset.assetId)
            if count > 0 {
                for key in ref.refKeys { counts[key] = count }
            }
        }
        return counts
    }

    private func present(_ ref: InlineAssetRef, lines: LineRange?, rect: CGRect?) {
        anchor = rect
        switch ref.status {
        case .file:
            if let asset = ref.asset { preview = Preview(asset: asset, lines: lines) }
        case .directory:
            reason = String(localized: "Folders cannot be previewed.")
        case .missing:
            reason = String(localized: "File not found on the computer.")
        case .tooLarge:
            reason = String(localized: "Too large to download")
        }
    }

    private var files: InlineFiles? {
        if let parent, allowsAttachmentLinks {
            return InlineFiles(refs: [], counts: [:], present: present, projectFileLinks: parent.projectFileLinks, thumbnail: { href in
                guard let link = InlineRef.normalize(href) else { return nil }
                if let cached = resolved[link.refKey]?.thumbnailData { return cached.base64EncodedString() }
                guard let asset = try? await store.attachmentLink(
                    macId: macId, assetId: parent.assetId, refKey: link.refKey, image: true
                ), let thumb = asset.thumbnailData else { return nil }
                resolved[link.refKey] = asset
                return thumb.base64EncodedString()
            }, resolve: { link, rect in
                anchor = rect
                tapped = link
            })
        }
        return refs.isEmpty ? nil : InlineFiles(refs: refs, counts: counts, present: present)
    }

    private func openAttachmentLink() async {
        guard let tapped, let parent else { return }
        defer { if !Task.isCancelled { self.tapped = nil } }
        do {
            let asset: AssetRef
            if let cached = resolved[tapped.refKey] {
                asset = cached
            } else {
                asset = try await store.attachmentLink(macId: macId, assetId: parent.assetId, refKey: tapped.refKey)
                guard !Task.isCancelled else { return }
                resolved[tapped.refKey] = asset
            }
            preview = Preview(asset: asset, lines: tapped.lineRange)
        } catch {
            guard !Task.isCancelled else { return }
            switch error as? BackendError {
            case .macOffline: reason = String(localized: "The computer is offline. Try again when it is back.")
            case .rejected("unsupported"): reason = String(localized: "Update AskHuman on your computer to open links in attachments.")
            case .rejected("outsideProject"): reason = String(localized: "Only files inside this project can be opened.")
            case .rejected("expired"): reason = String(localized: "This request has ended.")
            case .rejected("changed"): reason = String(localized: "The document has changed on the computer.")
            case .rejected("directory"): reason = String(localized: "Folders cannot be previewed.")
            case .rejected("notFound"): reason = String(localized: "File not found on the computer.")
            case .rejected("tooLarge"): reason = String(localized: "Too large to download")
            default: reason = String(localized: "Could not open the linked file on the computer.")
            }
        }
    }

    func body(content: Content) -> some View {
        content
            .environment(\.inlineFiles, files)
            .task(id: tapped) { await openAttachmentLink() }
            .overlay {
                if tapped != nil {
                    ProgressView().padding().background(.regularMaterial, in: .circle)
                }
            }
            .sheet(item: $preview) { selection in
                let asset = selection.asset
                if asset.kind == .image {
                    ImageGalleryViewer(
                        macId: macId, images: parent != nil ? [asset] : refs.compactMap(\.asset).filter { $0.kind == .image },
                        start: asset.assetId, composer: composer, annotatable: composer != nil
                    )
                    .coversFind()
                } else {
                    AssetViewer(
                        macId: macId, asset: asset, composer: composer, allowsAnnotations: composer != nil,
                        showRaw: selection.lines != nil
                    )
                    .environment(\.sourceLines, selection.lines)
                }
            }
            .popover(
                isPresented: Binding(get: { reason != nil }, set: { if !$0 { reason = nil } }),
                attachmentAnchor: .rect(anchor.map(Anchor<CGRect>.Source.rect) ?? .bounds)
            ) {
                Text(verbatim: reason ?? "")
                    .font(.callout)
                    .padding()
                    .presentationCompactAdaptation(.popover)
            }
    }
}

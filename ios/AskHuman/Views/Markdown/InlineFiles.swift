import AHCore
import AHProtocol
import SwiftUI

extension EnvironmentValues {
    @Entry var inlineFiles: InlineFiles?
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
        guard let link = InlineRef.normalize(href),
              let ref = refs.first(where: { $0.refKeys.contains(link.refKey) }) else { return false }
        present(ref, link.lineRange, anchor)
        return true
    }
}

extension View {
    func inlineFiles(macId: String, refs: [InlineAssetRef], composer: AnswerComposer? = nil) -> some View {
        modifier(InlineFilePresentation(macId: macId, refs: refs, composer: composer))
    }
}

private struct InlineFilePresentation: ViewModifier {
    let macId: String
    let refs: [InlineAssetRef]
    let composer: AnswerComposer?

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
            reason = String(localized: "File not found on the Mac.")
        case .tooLarge:
            reason = String(localized: "Too large to download")
        }
    }

    func body(content: Content) -> some View {
        content
            .environment(\.inlineFiles, refs.isEmpty ? nil : InlineFiles(refs: refs, counts: counts, present: present))
            .sheet(item: $preview) { selection in
                let asset = selection.asset
                if asset.kind == .image {
                    ImageGalleryViewer(
                        macId: macId, images: refs.compactMap(\.asset).filter { $0.kind == .image },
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

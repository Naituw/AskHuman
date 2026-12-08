import Foundation
import UniformTypeIdentifiers

/// Where an incoming `NSItemProvider` batch originated.
public enum AttachmentTransferSource: Equatable, Sendable {
    case drop
    case paste
}

/// Lightweight, synchronous metadata extracted from an `NSItemProvider` without loading its payload.
public struct AttachmentTransferDescriptor: Equatable, Sendable {
    public let typeIdentifiers: [String]
    public let suggestedName: String?
    public let hasFileURL: Bool
    /// True when the provider offers an open-in-place file representation (e.g. from the Files app).
    public let hasOpenInPlaceFile: Bool
    public let canLoadUIImage: Bool

    public init(
        typeIdentifiers: [String],
        suggestedName: String? = nil,
        hasFileURL: Bool = false,
        hasOpenInPlaceFile: Bool = false,
        canLoadUIImage: Bool = false
    ) {
        self.typeIdentifiers = typeIdentifiers
        self.suggestedName = suggestedName
        self.hasFileURL = hasFileURL
        self.hasOpenInPlaceFile = hasOpenInPlaceFile
        self.canLoadUIImage = canLoadUIImage
    }
}

/// How a single dropped or pasted provider should be handled.
public enum AttachmentTransferKind: Equatable, Sendable {
    case image(typeIdentifier: String)
    case video(typeIdentifier: String)
    case file(typeIdentifier: String)
    case text
    case unsupported

    public var isAttachment: Bool {
        switch self {
        case .image, .video, .file: true
        case .text, .unsupported: false
        }
    }
}

public struct AttachmentTransferItem: Equatable, Sendable {
    public let index: Int
    public let kind: AttachmentTransferKind

    public init(index: Int, kind: AttachmentTransferKind) {
        self.index = index
        self.kind = kind
    }
}

/// Outcome of classifying a full drag session or pasteboard batch.
public enum AttachmentTransferBatch: Equatable, Sendable {
    case attachments([AttachmentTransferItem])
    case text
    case none
}

/// Classifies dropped and pasted `NSItemProvider` descriptors so attachments (images, videos, files)
/// route to the attachment pipeline while plain text and rich text snippets stay native to text editors.
public enum AttachmentTransferClassifier {
    /// Type identifiers considered inline text/link snippets when not backed by a file.
    private static let textSnippetIdentifiers: Set<String> = [
        UTType.plainText.identifier,
        UTType.utf8PlainText.identifier,
        UTType.utf16PlainText.identifier,
        UTType.utf16ExternalPlainText.identifier,
        UTType.rtf.identifier,
        UTType.rtfd.identifier,
        UTType.flatRTFD.identifier,
        UTType.html.identifier,
        UTType.url.identifier,
        "public.url-name",
        "com.apple.webarchive",
        "com.apple.uikit.attributedstring",
    ]

    private static let genericContainerIdentifiers: Set<String> = [
        UTType.item.identifier,
        UTType.content.identifier,
        UTType.data.identifier,
        UTType.fileURL.identifier,
    ]

    public static func classify(
        _ descriptor: AttachmentTransferDescriptor,
        source: AttachmentTransferSource
    ) -> AttachmentTransferKind {
        let resolved: [(id: String, type: UTType?)] = descriptor.typeIdentifiers.map { ($0, UTType($0)) }
        let fileBacked = isFileBacked(descriptor, resolved: resolved)
        let hasTextSnippet = resolved.contains { isPlainOrRichText($0.id, type: $0.type) }
        let bestImage = bestImageType(in: resolved, canLoadUIImage: descriptor.canLoadUIImage)
        let bestVideo = bestVideoType(in: resolved)

        // Pasting a rich web/Notes selection that includes both prose and an inline image
        // stays a native text paste unless the clipboard carries an actual file.
        if source == .paste, !fileBacked, hasTextSnippet, bestImage != nil {
            return .text
        }

        if let imageType = bestImage {
            return .image(typeIdentifier: imageType)
        }

        if let videoType = bestVideo {
            return .video(typeIdentifier: videoType)
        }

        if fileBacked {
            if let fileType = bestFileType(in: resolved, hasFileURL: descriptor.hasFileURL) {
                return .file(typeIdentifier: fileType)
            }
        }

        // Non-text binary/document types (e.g. PDF, ZIP, audio, Office docs) are always files.
        if let binaryType = bestNonTextAttachmentType(in: resolved) {
            return .file(typeIdentifier: binaryType)
        }

        if resolved.contains(where: { isTextOrWebURL($0.id, type: $0.type) }) {
            return .text
        }

        return .unsupported
    }

    public static func classifyBatch(
        _ descriptors: [AttachmentTransferDescriptor],
        source: AttachmentTransferSource
    ) -> AttachmentTransferBatch {
        guard !descriptors.isEmpty else { return .none }
        let kinds = descriptors.map { classify($0, source: source) }

        if source == .paste {
            let fileItems = kinds.enumerated().compactMap { index, kind -> AttachmentTransferItem? in
                if case .file = kind { return AttachmentTransferItem(index: index, kind: kind) }
                return nil
            }
            if !fileItems.isEmpty {
                let attachments = kinds.enumerated().compactMap { index, kind -> AttachmentTransferItem? in
                    kind.isAttachment ? AttachmentTransferItem(index: index, kind: kind) : nil
                }
                return .attachments(attachments)
            }
            // If a pasteboard carries plain/rich text alongside an image (multi-item rich selection),
            // let the text view handle the paste as text.
            if kinds.contains(.text) {
                return .text
            }
        }

        let attachments = kinds.enumerated().compactMap { index, kind -> AttachmentTransferItem? in
            kind.isAttachment ? AttachmentTransferItem(index: index, kind: kind) : nil
        }
        if !attachments.isEmpty {
            return .attachments(attachments)
        }
        if kinds.contains(.text) {
            return .text
        }
        return .none
    }

    /// Non-prompting check over `UIPasteboard.pasteboardTypes(forItemSet:)` to decide whether the
    /// edit menu should offer Paste for images or files when no plain text is present.
    public static func pasteboardContainsAttachmentTypes(_ itemTypeLists: [[String]]?) -> Bool {
        guard let itemTypeLists else { return false }
        for types in itemTypeLists {
            let descriptor = AttachmentTransferDescriptor(
                typeIdentifiers: types,
                hasFileURL: types.contains(UTType.fileURL.identifier)
            )
            if classify(descriptor, source: .paste).isAttachment {
                return true
            }
        }
        return false
    }

    public static func resolvedImageFilename(suggestedName: String?, fallback: String = "Photo.jpg") -> String {
        guard let cleaned = sanitizeSuggestedName(suggestedName) else { return fallback }
        let stem = (cleaned as NSString).deletingPathExtension
        guard !stem.isEmpty, stem != ".", stem != ".." else { return fallback }
        return stem + ".jpg"
    }

    public static func resolvedFileFilename(url: URL?, suggestedName: String?, typeIdentifier: String) -> String {
        if let url {
            let candidate = url.lastPathComponent.trimmingCharacters(in: .whitespacesAndNewlines)
            if !candidate.isEmpty, candidate != ".", candidate != ".." {
                return candidate
            }
        }
        let ext = UTType(typeIdentifier)?.preferredFilenameExtension
        if let cleaned = sanitizeSuggestedName(suggestedName) {
            if (cleaned as NSString).pathExtension.isEmpty, let ext, !ext.isEmpty {
                return "\(cleaned).\(ext)"
            }
            return cleaned
        }
        if let ext, !ext.isEmpty {
            return "Attachment.\(ext)"
        }
        return "Attachment"
    }

    // MARK: helpers

    private static func isFileBacked(
        _ descriptor: AttachmentTransferDescriptor,
        resolved: [(id: String, type: UTType?)]
    ) -> Bool {
        if descriptor.hasFileURL || descriptor.hasOpenInPlaceFile { return true }
        let hasSuggestedName = sanitizeSuggestedName(descriptor.suggestedName) != nil
        if hasSuggestedName, resolved.contains(where: { $0.id == UTType.data.identifier }) {
            return true
        }
        // Web links dragged from Safari can carry a page title as `suggestedName` alongside `public.url`.
        let isWebURL = resolved.contains { $0.id == UTType.url.identifier || $0.id == "public.url-name" }
        if !isWebURL, let name = sanitizeSuggestedName(descriptor.suggestedName) {
            let ext = (name as NSString).pathExtension
            if !ext.isEmpty, UTType(filenameExtension: ext) != nil {
                return true
            }
        }
        return false
    }

    private static func isPlainOrRichText(_ id: String, type: UTType?) -> Bool {
        if id == UTType.url.identifier || id == "public.url-name" { return false }
        if textSnippetIdentifiers.contains(id) { return true }
        guard let type else { return false }
        return type == .plainText || type == .utf8PlainText || type == .utf16PlainText
            || type == .rtf || type == .rtfd || type == .flatRTFD || type == .html
    }

    private static func isTextOrWebURL(_ id: String, type: UTType?) -> Bool {
        if textSnippetIdentifiers.contains(id) { return true }
        guard let type else { return false }
        return type == .url || isPlainOrRichText(id, type: type)
    }

    private static func bestImageType(
        in resolved: [(id: String, type: UTType?)],
        canLoadUIImage: Bool
    ) -> String? {
        let images = resolved.filter { entry in
            if entry.id == "com.apple.uikit.image" { return true }
            return entry.type?.conforms(to: .image) == true
        }
        if let concrete = images.first(where: { $0.id != UTType.image.identifier && $0.id != "com.apple.uikit.image" }) {
            return concrete.id
        }
        if let any = images.first {
            return any.id
        }
        return canLoadUIImage ? UTType.image.identifier : nil
    }

    private static func bestVideoType(in resolved: [(id: String, type: UTType?)]) -> String? {
        let videos = resolved.filter { entry in
            guard let type = entry.type else { return false }
            return type.conforms(to: .movie) || type.conforms(to: .video)
        }
        if let concrete = videos.first(where: { $0.id != UTType.movie.identifier && $0.id != UTType.video.identifier }) {
            return concrete.id
        }
        return videos.first?.id
    }

    private static func bestFileType(
        in resolved: [(id: String, type: UTType?)],
        hasFileURL: Bool
    ) -> String? {
        if let concrete = resolved.first(where: { entry in
            !genericContainerIdentifiers.contains(entry.id)
                && entry.id != UTType.url.identifier
                && entry.id != "public.url-name"
        }) {
            return concrete.id
        }
        if hasFileURL { return UTType.fileURL.identifier }
        if let data = resolved.first(where: { $0.id == UTType.data.identifier }) { return data.id }
        return resolved.first?.id
    }

    private static func bestNonTextAttachmentType(in resolved: [(id: String, type: UTType?)]) -> String? {
        // Ignore pure text/web URL types and generic containers when nothing else marks a file.
        if let concrete = resolved.first(where: { entry in
            guard !isTextOrWebURL(entry.id, type: entry.type) else { return false }
            guard !genericContainerIdentifiers.contains(entry.id) else { return false }
            guard let type = entry.type else { return false }
            return type.conforms(to: .item)
        }) {
            return concrete.id
        }
        return nil
    }

    private static func sanitizeSuggestedName(_ name: String?) -> String? {
        guard let name else { return nil }
        let trimmed = name
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "\\", with: "_")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != ".", trimmed != ".." else { return nil }
        return trimmed
    }
}

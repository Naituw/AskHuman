import AHProtocol

public struct HistoryAttachmentLayout: Equatable, Sendable {
    public let messagePictures: [AssetRef]
    public let remainingFiles: [AssetRef]
    public let usesSavedFallback: Bool

    public static func resolve(
        requestFiles: [AssetRef], exchange: SessionExchange?, cachedAssetIds: Set<String> = []
    ) -> HistoryAttachmentLayout {
        let pictures = exchange?.pictures ?? requestFiles.filter { file in
            (file.isImage || file.mime.hasPrefix("image/")) && (file.thumb != nil || cachedAssetIds.contains(file.assetId))
        }
        return HistoryAttachmentLayout(
            messagePictures: pictures,
            remainingFiles: remainingFiles(of: requestFiles, excludingShown: pictures),
            usesSavedFallback: exchange == nil && !pictures.isEmpty
        )
    }

    private static func remainingFiles(of files: [AssetRef], excludingShown shown: [AssetRef]) -> [AssetRef] {
        var remaining = files
        for picture in shown {
            // History slots have their own IDs. Match each name only once, preferring a Mac-recognized image.
            let index = remaining.firstIndex { $0.assetId == picture.assetId }
                ?? remaining.firstIndex { $0.isImage && $0.name == picture.name }
                ?? remaining.firstIndex { $0.name == picture.name }
            if let index { remaining.remove(at: index) }
        }
        return remaining
    }
}

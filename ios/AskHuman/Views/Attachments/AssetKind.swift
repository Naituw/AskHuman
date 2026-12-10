import Foundation
import UniformTypeIdentifiers
import AHProtocol

/// How an attachment is previewed.
enum AssetKind {
    case image, markdown, html, diff, text, pdf, other

    init(asset: AssetRef) {
        let ext = (asset.name as NSString).pathExtension.lowercased()
        if asset.isImage || asset.mime.hasPrefix("image/") {
            self = .image
        } else if ["md", "markdown", "mdx"].contains(ext) || asset.mime == "text/markdown" {
            self = .markdown
        } else if ["html", "htm"].contains(ext) || asset.mime == "text/html" {
            self = .html
        } else if ["diff", "patch"].contains(ext) || asset.mime == "text/x-diff" {
            self = .diff
        } else if asset.mime.hasPrefix("text/") || Self.textExtensions.contains(ext) || asset.mime == "application/json" {
            self = .text
        } else if ext == "pdf" || asset.mime == "application/pdf" {
            self = .pdf
        } else {
            self = .other
        }
    }

    static let textExtensions: Set<String> = [
        "txt", "log", "json", "yaml", "yml", "toml", "ini", "cfg", "conf", "env", "csv", "tsv", "xml", "css", "scss",
        "js", "jsx", "ts", "tsx", "mjs", "cjs", "swift", "m", "mm", "h", "c", "cc", "cpp", "hpp", "rs", "go", "py", "rb", "php", "java",
        "kt", "kts", "sh", "zsh", "bash", "fish", "sql", "graphql", "proto", "gradle", "lock", "vue", "svelte", "dockerfile", "makefile",
    ]

    /// Whether the file is text the viewer can search (an image and the files left to the system viewer cannot).
    var hasSearchableText: Bool {
        switch self {
        case .markdown, .html, .diff, .text, .pdf: true
        case .image, .other: false
        }
    }

    var symbol: String {
        switch self {
        case .image: "photo"
        case .markdown: "doc.richtext"
        case .html: "globe"
        case .diff: "plusminus"
        case .text: "doc.text"
        case .pdf: "doc.richtext.fill"
        case .other: "doc"
        }
    }
}

extension AssetRef {
    var kind: AssetKind { AssetKind(asset: self) }

    /// The decoded thumbnail the Mac sent along with an image.
    var thumbnailData: Data? { thumb.flatMap(Bytes.b64uDecode) }
}

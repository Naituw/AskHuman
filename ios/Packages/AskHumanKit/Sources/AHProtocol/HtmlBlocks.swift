public struct HtmlRange: Codable, Equatable, Sendable {
    public let start: Int
    public var size: Int

    public init(start: Int, size: Int) {
        self.start = start
        self.size = size
    }
}

public struct HtmlGet: WireMessage {
    public static let type = "asset.html.get"
    public let assetId: String
    public let ticket: String
    public let ranges: [HtmlRange]

    public init(assetId: String, ticket: String, ranges: [HtmlRange]) {
        self.assetId = assetId
        self.ticket = ticket
        self.ranges = ranges
    }
}

public struct HtmlChunk: WireMessage {
    public static let type = "asset.html.chunk"
    public let assetId: String
    public let ticket: String
    public let index: UInt64
    public let total: UInt64
    public let deflated: Bool
    public let sha256: String?
}

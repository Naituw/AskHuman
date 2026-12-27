public struct DirectRequest: WireMessage {
    public static let type = "direct.request"
    public let id: String
    public let close: Bool?

    public init(id: String, close: Bool? = nil) {
        self.id = id
        self.close = close
    }
}

public struct DirectOffer: WireMessage {
    public static let type = "direct.offer"
    public let id: String
    public let hosts: [String]
    public let port: UInt16
    public let secret: String

    public init(id: String, hosts: [String], port: UInt16, secret: String) {
        self.id = id
        self.hosts = hosts
        self.port = port
        self.secret = secret
    }
}

public struct PreviewStart: WireMessage {
    public static let type = "preview.start"
    public let id: String
    public let broker: Bool

    public init(id: String, broker: Bool) {
        self.id = id
        self.broker = broker
    }
}

public struct PreviewReady: WireMessage {
    public static let type = "preview.ready"
    public let id: String

    public init(id: String) {
        self.id = id
    }
}

public struct PreviewData: WireMessage {
    public static let type = "preview.data"
    public let id: String
    public let seq: UInt64

    public init(id: String, seq: UInt64) {
        self.id = id
        self.seq = seq
    }
}

public struct PreviewEnd: WireMessage {
    public static let type = "preview.end"
    public let id: String

    public init(id: String) {
        self.id = id
    }
}

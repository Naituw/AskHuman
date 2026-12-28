import Foundation

/// Wire protocol v1 constants, topics and shared shapes (plan §2, §3.1). Mirrors
/// `src-tauri/src/ios/wire.rs`; `ios/Fixtures/wire-v1` holds the cross-language samples.
public enum Wire {
    public static let proto = 1
    public static let directUser = "direct"
    /// Key id of the pairing-channel ticket key.
    public static let kidTicket = 0
    /// Key id of the long-lived pair keys.
    public static let kidPair = 1

    public static let maxEnvelopeBytes = 900_000
    public static let maxPlainBytes = 512 * 1024
    /// The longest JSON header of a blob frame (docs/specs/ios-attachment-traffic.md §5.2): the message without the
    /// bytes it carries. Mirrors `BLOB_HEADER_MAX_BYTES` in `ios/wire.rs`.
    public static let blobHeaderMaxBytes = 4096
    public static let inlineRequestBytes = 128 * 1024
    public static let thumbMaxBytes = 24 * 1024
    public static let assetChunkBytes = 192 * 1024
    public static let maxAssetBytes = 10 * 1024 * 1024
    public static let maxReplyAttachments = 5
    public static let maxNoteAckBatch = 64
    public static let maxTaskSkills = 8
    public static let maxAnswerTextChars = 64 * 1024
    public static let maxImageEdge = 2048
    public static let maxAssetChunksPerGet = 8
    public static let maxRequestImages = 20
    public static let maxInlineAssets = 32
    /// The most todos one message may link to (docs/specs/todo-collaboration.md 6.3); mirrors `MAX_MESSAGE_REFS`.
    public static let maxMessageRefs = 32

    /// Todo limits (docs/specs/ios-todos.md §5); mirror `TODO_MAX_*` in `ios/wire.rs`.
    public static let todoMaxPending = 300
    public static let todoMaxHistory = 100
    public static let todoMaxProjects = 200
    public static let todoTextMaxChars = 4000
    /// The most todos one answer may pick (the Mac refuses more than a queue holds).
    public static let maxPickedTodos = todoMaxPending
    /// What the Mac says (`answer.ack` `reason`) when a todo picked with an answer is no longer in its queue.
    public static let todoGone = "todo gone"

    /// Notes on the message (docs/specs/message-annotations.md); mirror `MAX_ANNOTATIONS`, `MAX_NOTE_CHARS` and
    /// `MAX_QUOTE_CHARS` in `src-tauri/src/annotations.rs`. The Mac cleans what it gets to these limits anyway.
    public static let maxAnnotations = 20
    public static let maxAttachmentAnnotationsPerTarget = 50
    public static let maxTotalAnnotations = 300
    public static let maxNoteChars = 2000
    public static let maxQuoteChars = 2000

    /// Session history (docs/specs/ios-session-history.md §5.3); mirror `SESSION_HISTORY_*` and `HISTORY_*` in
    /// `ios/wire.rs`: the page asked for by default, the most one page carries, the budget for the JSON of its
    /// items, and how long each text of an exchange may be (characters).
    public static let sessionHistoryPage = 8
    public static let sessionHistoryPageMax = 20
    public static let sessionHistoryBytes = 256 * 1024
    public static let historyMessageMaxChars = 4000
    public static let historyQuestionMaxChars = 1000
    public static let historyOptionMaxChars = 500
    public static let historyInputMaxChars = 2000
    /// The titles a session has had, on a page of its history (docs/specs/session-title-sync.md §7.5); mirror
    /// `SESSION_TITLE_HISTORY_MAX` and `SESSION_TITLE_MAX_CHARS` (the longest session title a request carries): the
    /// most a page carries (the latest ones) and how long each title may be (characters, before its `…`). The phone
    /// applies both to what it keeps, whatever a Mac sends.
    public static let sessionTitleHistoryMax = 50
    public static let sessionTitleMaxChars = 120
    /// Pictures in the history (docs/specs/ios-history-pictures.md §5); mirror `HISTORY_PICTURES_MAX` and
    /// `HISTORY_THUMB_MAX_BYTES`: the most picture references the message of an exchange (and, apart, the reply to
    /// one question) carries, and the most bytes of JPEG one thumbnail of the history may take.
    public static let historyPicturesMax = 12
    public static let historyThumbMaxBytes = 6 * 1024

    public static let publishRatePerSec = 6.0
    public static let publishBurst = 10.0
    public static let watchMinIntervalMs = 2_000
    public static let watchFrameMaxBytes = 8 * 1024
    public static let maxLiveWatchPerPhone = 2
    public static let maxFollow = 5
    public static let keepaliveSecs: UInt16 = 30
    public static let pushFallbackSecs = 3
    public static let handleRefreshDays = 90
    public static let pairTicketSecs = 300
    public static let pairDoneTimeoutSecs = 120
    /// Replay window: messages whose `ts` differs from the receiver's clock by more are dropped.
    public static let clockSkewMs: Int64 = 5 * 60 * 1000
    public static let dedupWindowCount = 8192
    /// Strictly larger than `2 * clockSkewMs` so an accepted message id cannot expire while still
    /// inside the timestamp acceptance window.
    public static let dedupWindowSecs = 12 * 60
    /// Maximum age of an APNs push preview before it is rejected as stale (matches relay expiration).
    public static let pushMaxAgeMs: Int64 = 60 * 60 * 1000

    // MARK: topics

    public static func topicDown(user: String, phoneId: String) -> String { "ah/\(user)/d/\(phoneId)" }
    public static func topicUp(user: String, macId: String) -> String { "ah/\(user)/u/\(macId)" }
    public static func topicPresence(user: String, deviceId: String) -> String { "ah/\(user)/s/\(deviceId)" }
    public static func topicPresenceFilter(user: String) -> String { "ah/\(user)/s/+" }
    public static func topicPair(user: String, ticketId: String) -> String { "ah/\(user)/p/\(ticketId)" }

    /// Device id of a presence topic `ah/{user}/s/{device}`.
    public static func presenceDevice(user: String, topic: String) -> String? {
        let prefix = "ah/\(user)/s/"
        guard topic.hasPrefix(prefix) else { return nil }
        let rest = String(topic.dropFirst(prefix.count))
        return (!rest.isEmpty && !rest.contains("/")) ? rest : nil
    }

    /// Broker usernames become a topic level, so they must not contain wildcards or separators.
    public static func isValidBrokerUser(_ user: String) -> Bool {
        !user.isEmpty && user.utf8.count <= 64 && user.utf8.allSatisfy {
            ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x41 && $0 <= 0x5a) || ($0 >= 0x61 && $0 <= 0x7a)
        }
    }

    /// Message type strings.
    public enum T {
        public static let pairRequest = "pair.request"
        public static let pairPending = "pair.pending"
        public static let pairReject = "pair.reject"
        public static let pairAccept = "pair.accept"
        public static let pairDone = "pair.done"
        public static let hello = "hello"
        public static let helloAck = "hello.ack"
        public static let error = "error"
        public static let resync = "resync"
        public static let ping = "ping"
        public static let pong = "pong"
        public static let macInfo = "mac.info"
        public static let unpair = "unpair"
        public static let unpaired = "unpaired"
        public static let pushRegister = "push.register"
        public static let pushState = "push.state"
        public static let pushDeliver = "push.deliver"
        public static let pushAck = "push.ack"
        public static let pushUnregister = "push.unregister"
        public static let pushProbe = "push.probe"
        public static let pushProbeAck = "push.probe.ack"
    }
}

/// Retained presence message (plaintext; carries no content).
public struct Presence: Codable, Equatable, Sendable {
    public var u: String?
    /// 1 online, 0 offline.
    public var o: Int
    public var t: Int64
    /// `mac` or `phone`.
    public var r: String
    /// Phone is in the foreground.
    public var fg: Int
    /// Mac gateway epoch (changes on every start).
    public var e: String?

    public init(o: Int, t: Int64, r: String, fg: Int = 0, e: String? = nil, u: String? = nil) {
        self.u = u
        self.o = o
        self.t = t
        self.r = r
        self.fg = fg
        self.e = e
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        o = try c.decode(Int.self, forKey: .o)
        t = try c.decode(Int64.self, forKey: .t)
        r = try c.decode(String.self, forKey: .r)
        fg = try c.decodeIfPresent(Int.self, forKey: .fg) ?? 0
        e = try c.decodeIfPresent(String.self, forKey: .e)
        u = try c.decodeIfPresent(String.self, forKey: .u)
    }
}

/// `ahpair1.` + base64url(JSON): everything a phone needs to pair (also shown as a QR code).
public struct PairCode: Codable, Equatable, Sendable {
    public var v: Int
    /// Broker host.
    public var h: String
    /// TLS port.
    public var p: Int
    /// WSS port.
    public var w: Int
    /// Broker username.
    public var u: String
    /// Broker password.
    public var pw: String
    /// Relay base URL.
    public var r: String
    /// Mac id.
    public var m: String
    /// Mac display name.
    public var mn: String
    /// Ticket id.
    public var t: String
    /// Ticket secret, base64url.
    public var ts: String
    /// Mac ephemeral public key, base64url.
    public var ek: String
    /// Expiry, unix seconds.
    public var x: Int64

    public var dm: Bool?
    public var dh: [String]?
    public var dp: UInt16?
    public var df: String?
    public var isDirect: Bool { dm == true }

    public static let prefix = "ahpair1."

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(v, forKey: .v)
        try c.encode(h, forKey: .h)
        try c.encode(p, forKey: .p)
        try c.encode(w, forKey: .w)
        try c.encode(u, forKey: .u)
        try c.encode(pw, forKey: .pw)
        try c.encode(r, forKey: .r)
        try c.encode(m, forKey: .m)
        try c.encode(mn, forKey: .mn)
        try c.encode(t, forKey: .t)
        try c.encode(ts, forKey: .ts)
        try c.encode(ek, forKey: .ek)
        try c.encode(x, forKey: .x)
        if isDirect { try c.encode(true, forKey: .dm) }
        if let dh, !dh.isEmpty { try c.encode(dh, forKey: .dh) }
        if let dp, dp != 0 { try c.encode(dp, forKey: .dp) }
        if let df, !df.isEmpty { try c.encode(df, forKey: .df) }
    }

    public func encode() -> String {
        let json = try! AHJSON.encoder.encode(self)
        return Self.prefix + Bytes.b64u(json)
    }

    public static func decode(_ text: String) -> PairCode? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix(prefix),
              let data = Bytes.b64uDecode(String(trimmed.dropFirst(prefix.count)))
        else { return nil }
        return try? AHJSON.decoder.decode(PairCode.self, from: data)
    }
}

/// Authenticated notification payload shared by MQTT and the push relay.
public struct PushPlain: Codable, Equatable, Sendable {
    public var eid: String?
    /// Only synchronous questions need a reply. Audible notes and legacy questions also use `ask`.
    @OmitFalse public var requiresReply: Bool
    /// `ask`, `note`, `confirm`, `follow.done`, `follow.waiting`, `follow.failed`, `resolved` or `probe`.
    public var k: String
    /// Request id (or agent key for follow events).
    public var rid: String?
    /// Mac display name.
    public var mac: String
    public var agent: String
    public var project: String
    /// Title of the Agent session behind a request (cut short by the Mac); `nil` for other pushes and
    /// older Macs.
    public var session: String?
    /// Preview text (≤ 120 characters).
    public var text: String
    public var ts: Int64

    public init(
        k: String, rid: String? = nil, mac: String, agent: String, project: String, session: String? = nil, text: String,
        ts: Int64, eid: String? = nil, requiresReply: Bool = false
    ) {
        self.eid = eid
        self.requiresReply = requiresReply
        self.k = k
        self.rid = rid
        self.mac = mac
        self.agent = agent
        self.project = project
        self.session = session
        self.text = text
        self.ts = ts
    }

    /// The two lines above the body of a notification. A request with a session title leads with the
    /// title and puts who asks and from which Mac beneath it, the Mac last because that is what a narrow
    /// line cuts first; without one the Agent and project lead and the Mac follows.
    public var headerLines: (title: String, subtitle: String) {
        let who = [agent, project].filter { !$0.isEmpty }.joined(separator: " · ")
        if let title = SessionTitle.clean(session) {
            return (title, [who, mac].filter { !$0.isEmpty }.joined(separator: " · "))
        }
        return (who.isEmpty ? mac : who, who.isEmpty ? "" : mac)
    }
}

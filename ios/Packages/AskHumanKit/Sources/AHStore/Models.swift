import Foundation
import AHProtocol

/// Broker credentials and relay address, shared by broker-paired Macs (spec D3).
public struct BrokerSettings: Codable, Equatable, Sendable {
    public var host: String
    public var port: Int
    public var wsPort: Int
    public var username: String
    public var password: String
    public var relayUrl: String
    /// Transport that worked last (`tls`, `wss` or `tcp`); tried first on the next connect.
    public var lastTransport: String?

    public init(
        host: String, port: Int, wsPort: Int, username: String, password: String, relayUrl: String,
        lastTransport: String? = nil
    ) {
        self.host = host
        self.port = port
        self.wsPort = wsPort
        self.username = username
        self.password = password
        self.relayUrl = relayUrl
        self.lastTransport = lastTransport
    }

    public init(code: PairCode) {
        self.init(host: code.h, port: code.p, wsPort: code.w, username: code.u, password: code.pw, relayUrl: code.r)
    }

    /// Same broker account (the password may have been rotated).
    public func sameAccount(as other: BrokerSettings) -> Bool {
        host.lowercased() == other.host.lowercased() && username == other.username
    }

    /// Loopback brokers (the local test broker) are reached over plain TCP in debug builds only.
    public var isLoopback: Bool {
        ["localhost", "127.0.0.1", "::1"].contains(host.lowercased())
    }
}

public struct DirectEndpoint: Codable, Equatable, Sendable {
    public var port: UInt16
    public var fixedHost: String?
    public var hosts: [String]
    public var relayUrl: String

    public init(port: UInt16, fixedHost: String? = nil, hosts: [String] = [], relayUrl: String = "") {
        self.port = port
        self.fixedHost = fixedHost
        self.hosts = hosts
        self.relayUrl = relayUrl
    }
}

/// One paired Mac: identity, display data and the direction keys.
public struct PairingRecord: Codable, Equatable, Sendable, Identifiable {
    public var macId: String
    public var macName: String
    public var alias: String?
    /// Icon reported by the Mac itself (e.g. `mac-studio`, `macbook`).
    public var macIcon: String?
    /// Local override chosen on this phone for this Mac.
    public var iconOverride: String?
    public var phoneId: String
    public var kid: Int
    /// Key for messages from the Mac.
    public var m2p: Data
    /// Key for messages to the Mac.
    public var p2m: Data
    public var pairedAt: Date
    public var caps: Caps
    public var direct: DirectEndpoint?
    /// Broker Macs paired before per-Mac relay selection inherit the saved broker relay.
    public var relayUrl: String?

    public var id: String { macId }
    public var displayName: String { (alias?.isEmpty == false ? alias : nil) ?? macName }
    public var effectiveIcon: DeviceIcon { DeviceIcon.effective(override: iconOverride, reported: macIcon) }

    public init(
        macId: String, macName: String, alias: String? = nil, macIcon: String? = nil, iconOverride: String? = nil,
        phoneId: String, kid: Int, m2p: Data, p2m: Data, pairedAt: Date, caps: Caps, direct: DirectEndpoint? = nil,
        relayUrl: String? = nil
    ) {
        self.macId = macId
        self.macName = macName
        self.alias = alias
        self.macIcon = macIcon
        self.iconOverride = iconOverride
        self.phoneId = phoneId
        self.kid = kid
        self.m2p = m2p
        self.p2m = p2m
        self.pairedAt = pairedAt
        self.caps = caps
        self.direct = direct
        self.relayUrl = relayUrl
    }
}

/// Push registration of this phone with the relay.
public struct PushRegistration: Codable, Equatable, Sendable {
    public static func normalizedRelayURL(_ url: String) -> String {
        var text = url.trimmingCharacters(in: .whitespacesAndNewlines)
        while text.hasSuffix("/") { text.removeLast() }
        guard var parts = URLComponents(string: text), let host = parts.host else { return text }
        parts.scheme = parts.scheme?.lowercased()
        parts.host = host.lowercased()
        return parts.string ?? text
    }

    public var handle: String
    public var env: String
    public var expiresAt: Int64
    /// SHA-256 (hex) of the device token the handle was issued for.
    public var tokenDigest: String

    public init(handle: String, env: String, expiresAt: Int64, tokenDigest: String) {
        self.handle = handle
        self.env = env
        self.expiresAt = expiresAt
        self.tokenDigest = tokenDigest
    }
}

/// Typed-in state of one question: kept so a half-written answer survives leaving the page.
public struct DraftAnswer: Codable, Equatable, Sendable {
    public var selected: [Int]
    public var text: String
    public var attachments: [DraftAttachment]

    public init(selected: [Int] = [], text: String = "", attachments: [DraftAttachment] = []) {
        self.selected = selected
        self.text = text
        self.attachments = attachments
    }

    public var isEmpty: Bool { selected.isEmpty && text.isEmpty && attachments.isEmpty }
}

public struct DraftAttachment: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    public var name: String
    public var mime: String
    public var size: Int
    public var isImage: Bool
    /// File name inside the draft's attachment directory.
    public var localName: String

    public init(id: String, name: String, mime: String, size: Int, isImage: Bool, localName: String) {
        self.id = id
        self.name = name
        self.mime = mime
        self.size = size
        self.isImage = isImage
        self.localName = localName
    }
}

/// A note the user wrote on a passage of the message (docs/specs/message-annotations.md), as the draft keeps it.
/// `start` and `end` are offsets into the text of the message page, as the page last reported them: they let the
/// page draw the highlight again when the message is shown once more. `quote` is the passage as seen. Only
/// `{quote, note}` go over the wire.
public struct DraftAnnotation: Codable, Equatable, Hashable, Sendable, Identifiable {
    /// Unique among the notes of one request; the page and the sheets refer to a note by it.
    public var id: Int
    public var start: Int
    public var end: Int
    public var quote: String
    public var note: String

    public init(id: Int, start: Int, end: Int, quote: String, note: String) {
        self.id = id
        self.start = start
        self.end = end
        self.quote = quote
        self.note = note
    }
}

public struct Draft: Codable, Equatable, Sendable {
    public var answers: [DraftAnswer]
    /// Ids of the project todos picked with the answer. Drafts written before todos could be picked have none.
    public var todoIds: [String]
    /// Notes written on passages of the message, in reading order. Drafts written before notes have none.
    public var annotations: [DraftAnnotation]
    /// Notes and visual marks on attachments or reply images. Drafts written before attachment annotations have none.
    public var attachmentAnnotations: [AttachmentAnnotationGroup]
    public var updatedAt: Date

    public init(
        answers: [DraftAnswer], todoIds: [String] = [], annotations: [DraftAnnotation] = [],
        attachmentAnnotations: [AttachmentAnnotationGroup] = [], updatedAt: Date = Date()
    ) {
        self.answers = answers
        self.todoIds = todoIds
        self.annotations = annotations
        self.attachmentAnnotations = attachmentAnnotations
        self.updatedAt = updatedAt
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        answers = try c.decode([DraftAnswer].self, forKey: .answers)
        todoIds = try c.decodeIfPresent([String].self, forKey: .todoIds) ?? []
        annotations = try c.decodeIfPresent([DraftAnnotation].self, forKey: .annotations) ?? []
        attachmentAnnotations = try c.decodeIfPresent([AttachmentAnnotationGroup].self, forKey: .attachmentAnnotations) ?? []
        updatedAt = try c.decode(Date.self, forKey: .updatedAt)
    }

    public var isEmpty: Bool {
        answers.allSatisfy(\.isEmpty) && todoIds.isEmpty && annotations.isEmpty && attachmentAnnotations.isEmpty
    }
}

/// A submission waiting for its acknowledgement. Persisted so that a restart does not lose it;
/// retries reuse `clientMsgId`, which the Mac answers idempotently.
public struct OutboxItem: Codable, Equatable, Sendable, Identifiable {
    public enum Kind: String, Codable, Sendable { case answer, noteAckBatch, confirm, interject, task }

    public var clientMsgId: String
    public var macId: String
    public var kind: Kind
    /// Request id (answers, confirmations), agent key (interjections) or `nil`.
    public var subject: String?
    public var type: String
    public var body: JSONValue
    public var createdAt: Date
    public var attempts: Int
    /// Last failure shown to the user, if any.
    public var failure: String?

    public var id: String { clientMsgId }

    public init(
        clientMsgId: String, macId: String, kind: Kind, subject: String?, type: String, body: JSONValue,
        createdAt: Date, attempts: Int = 0, failure: String? = nil
    ) {
        self.clientMsgId = clientMsgId
        self.macId = macId
        self.kind = kind
        self.subject = subject
        self.type = type
        self.body = body
        self.createdAt = createdAt
        self.attempts = attempts
        self.failure = failure
    }
}

/// How a request ended, for the local history.
public enum HistoryOutcome: String, Codable, Sendable {
    case answered, cancelled, expired, answeredElsewhere, dismissed
    /// Finished while the phone was away; the reason is unknown.
    case ended
}

public struct HistoryEntry: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    public var macId: String
    public var macName: String
    public var request: RequestView
    public var outcome: HistoryOutcome
    /// Channel that answered instead of this phone, for `answeredElsewhere`.
    public var by: String?
    /// What this phone sent (empty when it did not answer).
    public var answers: [AnswerItem]
    /// The notes that went with the answer. History written before notes have none.
    @DefaultEmpty public var annotations: [AnnotationItem]
    /// Notes and visual marks on attachments or reply images. History written before this field has none.
    @DefaultEmpty public var attachmentAnnotations: [AttachmentAnnotationGroup]
    public var confirmChoice: String?
    public var confirmInput: String?
    public var receivedAt: Date
    public var finishedAt: Date

    /// Whether this entry is a pure note acknowledgement (no reply text, attachments, or
    /// annotations were sent to the Agent).
    public var isNoteReceivedOnly: Bool {
        outcome == .answered && by == nil
            && request.ask?.isNoteReceivedOnly(
                answers: answers, annotations: annotations, attachmentAnnotations: attachmentAnnotations
            ) == true
    }

    public init(
        id: String, macId: String, macName: String, request: RequestView, outcome: HistoryOutcome, by: String? = nil,
        answers: [AnswerItem] = [], annotations: [AnnotationItem] = [],
        attachmentAnnotations: [AttachmentAnnotationGroup] = [], confirmChoice: String? = nil,
        confirmInput: String? = nil, receivedAt: Date, finishedAt: Date
    ) {
        self.id = id
        self.macId = macId
        self.macName = macName
        self.request = request
        self.outcome = outcome
        self.by = by
        self.answers = answers
        self.annotations = annotations
        self.attachmentAnnotations = attachmentAnnotations
        self.confirmChoice = confirmChoice
        self.confirmInput = confirmInput
        self.receivedAt = receivedAt
        self.finishedAt = finishedAt
    }
}

/// A request kept on the phone while it is in the inbox.
public struct CachedRequest: Codable, Equatable, Sendable, Identifiable {
    public var macId: String
    public var requestId: String
    public var summary: RequestSummary
    /// Full content once received (`request.new` with `full`, or `request.full`).
    public var view: RequestView?
    public var receivedAt: Date
    public var unread: Bool
    /// `request.ack` was sent.
    public var acked: Bool
    /// Taken off the lists of the phone with "Remove for now" while its Mac was offline (docs/specs/ios-offline-remove.md).
    /// Nothing was sent, so the request is still waiting on the Mac; the draft stays in the draft store. The next inbox
    /// snapshot of its Mac brings the request back if it is still there. Files written before this existed have `false`.
    public var removedForNow: Bool
    /// The model of the wire this app had when `view` was read from the Mac. A view an older app stored lost the fields
    /// that app did not know (a note's `async` and reply mode), and the Mac's content hash cannot tell, so the engine reads
    /// again what was stored under an older model (`PhoneEngine.onInboxSnapshot`). Files written before this existed have 0.
    public var model: Int

    /// Raise this when `RequestView` gains a field that a stored view has to carry, so that views stored by the app before
    /// are read again once. A request that arrives or is read again is stored under the current model.
    public static let currentModel = 3

    public var id: String { Self.key(macId, requestId) }
    public static func key(_ macId: String, _ requestId: String) -> String { "\(macId)/\(requestId)" }

    public init(
        macId: String, requestId: String, summary: RequestSummary, view: RequestView? = nil, receivedAt: Date,
        unread: Bool = true, acked: Bool = false, removedForNow: Bool = false, model: Int = CachedRequest.currentModel
    ) {
        self.macId = macId
        self.requestId = requestId
        self.summary = summary
        self.view = view
        self.receivedAt = receivedAt
        self.unread = unread
        self.acked = acked
        self.removedForNow = removedForNow
        self.model = model
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        macId = try c.decode(String.self, forKey: .macId)
        requestId = try c.decode(String.self, forKey: .requestId)
        summary = try c.decode(RequestSummary.self, forKey: .summary)
        view = try c.decodeIfPresent(RequestView.self, forKey: .view)
        receivedAt = try c.decode(Date.self, forKey: .receivedAt)
        unread = try c.decode(Bool.self, forKey: .unread)
        acked = try c.decode(Bool.self, forKey: .acked)
        removedForNow = try c.decodeIfPresent(Bool.self, forKey: .removedForNow) ?? false
        model = try c.decodeIfPresent(Int.self, forKey: .model) ?? 0
    }
}

/// Per-Mac data worth keeping across launches.
public struct MacMeta: Codable, Equatable, Sendable {
    public var lastSeenAt: Date?
    public var lastEpoch: String?
    public var follow: [String]
    /// The marks the Mac last put on its sessions (`marks.state`), so a list drawn before the Mac answers shows them
    /// (docs/specs/session-marks.md §4). `nil` until the Mac sent a table; the next table replaces it.
    public var marks: [MarkEntry]?

    public init(lastSeenAt: Date? = nil, lastEpoch: String? = nil, follow: [String] = [], marks: [MarkEntry]? = nil) {
        self.lastSeenAt = lastSeenAt
        self.lastEpoch = lastEpoch
        self.follow = follow
        self.marks = marks
    }
}

/// Monthly broker traffic counters, for the "data used" line on the Mac screen.
public struct TrafficStats: Codable, Equatable, Sendable {
    public var month: String
    public var sentBytes: UInt64
    public var receivedBytes: UInt64
    public var sentMessages: UInt64
    public var receivedMessages: UInt64

    public init(month: String, sentBytes: UInt64 = 0, receivedBytes: UInt64 = 0, sentMessages: UInt64 = 0, receivedMessages: UInt64 = 0) {
        self.month = month
        self.sentBytes = sentBytes
        self.receivedBytes = receivedBytes
        self.sentMessages = sentMessages
        self.receivedMessages = receivedMessages
    }

    /// Each endpoint records its own broker-facing leg. The device ledger adds those legs.
    public var brokerEstimateBytes: UInt64 { BrokerTraffic.add(sentBytes, receivedBytes) }
}

/// Lightweight cached metadata for a todo project so AppIntents pickers resolve immediately offline.
/// Never stores raw filesystem paths — only display names, hints, opaque IDs, and normalized repo names.
public struct CachedTodoProject: Codable, Equatable, Hashable, Sendable, Identifiable {
    public var id: String
    public var macId: String
    public var macName: String
    public var projectId: String
    public var name: String
    public var hint: String?
    public var icloudRepo: String?
    public var pending: UInt64
    public var updatedAt: Date

    public var viaICloud: Bool { icloudRepo != nil }

    public static func icloudKey(repo: String) -> String { "icloud|" + repo }
    public static func macKey(macId: String, projectId: String) -> String { "mac|" + macId + "|" + projectId }

    public init(
        id: String? = nil, macId: String, macName: String, projectId: String, name: String,
        hint: String? = nil, icloudRepo: String? = nil, pending: UInt64 = 0, updatedAt: Date = Date()
    ) {
        self.id = id ?? (icloudRepo.map(Self.icloudKey) ?? Self.macKey(macId: macId, projectId: projectId))
        self.macId = macId
        self.macName = macName
        self.projectId = projectId
        self.name = name
        self.hint = hint
        self.icloudRepo = icloudRepo
        self.pending = pending
        self.updatedAt = updatedAt
    }
}

/// Per-device computer mode change applied by the active Focus Filter, persisted so Focus exit
/// only reverts modes that Focus Filter itself turned on.
public struct FocusAppliedDevice: Codable, Equatable, Sendable {
    public var macId: String
    public var appliedMode: String
    public var previousMode: String
    public var appliedNote: String?
    public var previousNote: String?
    public var appliedAt: Date

    public init(
        macId: String, appliedMode: String, previousMode: String,
        appliedNote: String? = nil, previousNote: String? = nil, appliedAt: Date = Date()
    ) {
        self.macId = macId
        self.appliedMode = appliedMode
        self.previousMode = previousMode
        self.appliedNote = appliedNote
        self.previousNote = previousNote
        self.appliedAt = appliedAt
    }
}

/// Local Urgent Notifications override applied by the active Focus Filter.
public struct FocusUrgentOverride: Codable, Equatable, Sendable {
    public var previousValue: Bool
    public var appliedValue: Bool

    public init(previousValue: Bool, appliedValue: Bool) {
        self.previousValue = previousValue
        self.appliedValue = appliedValue
    }
}

/// Persistent tracking for the currently active iOS Focus Filter (`AfterFirstUnlock`-accessible).
public struct FocusFilterState: Codable, Equatable, Sendable {
    public var appliedDevices: [String: FocusAppliedDevice]
    public var urgentNotificationsOverride: FocusUrgentOverride?
    public var alwaysRestoreNormal: Bool
    public var targetMacIds: [String]?
    public var updatedAt: Date

    public init(
        appliedDevices: [String: FocusAppliedDevice] = [:],
        urgentNotificationsOverride: FocusUrgentOverride? = nil,
        alwaysRestoreNormal: Bool = false,
        targetMacIds: [String]? = nil,
        updatedAt: Date = Date()
    ) {
        self.appliedDevices = appliedDevices
        self.urgentNotificationsOverride = urgentNotificationsOverride
        self.alwaysRestoreNormal = alwaysRestoreNormal
        self.targetMacIds = targetMacIds
        self.updatedAt = updatedAt
    }

    public var isEmpty: Bool {
        appliedDevices.isEmpty && urgentNotificationsOverride == nil && !alwaysRestoreNormal
    }
}

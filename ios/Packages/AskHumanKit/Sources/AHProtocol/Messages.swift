import Foundation

// Message bodies of wire protocol v1 (plan §3.4). JSON keys are camelCase exactly as in
// `src-tauri/src/ios/wire.rs`; optional fields are omitted when absent and flagged booleans /
// counters when false / zero, so a decode → encode round trip reproduces the Rust output.

// MARK: shared shapes

public struct Caps: Codable, Equatable, Sendable {
    @OmitFalse public var bgMqttPush: Bool
    @OmitFalse public var pushProbe: Bool
    @OmitFalse public var unifiedPush: Bool
    @OmitFalse public var trafficUsage: Bool
    @OmitFalse public var trafficSync: Bool
    @OmitFalse public var liveUpdate: Bool
    public var newTask: Bool
    @OmitFalse public var taskSkills: Bool
    public var interject: Bool
    public var watch: Bool
    /// The Mac serves the todo screen (`todo.*`). Macs from before it, and pairings stored before it,
    /// have none.
    public var todos: Bool
    /// The Mac takes the project todos picked while answering (`answer.submit` `todoIds`). A Mac without
    /// it would drop the field, so the phone shows no todo picker for it.
    public var answerTodos: Bool
    /// The Mac has away mode (`away.*`, a `directive` with an answer, `escalated` on requests). A Mac
    /// without it would drop the directive, so the phone shows no away control for it.
    public var away: Bool
    /// The Mac takes notes written on passages of the message (`answer.submit` `annotations`, `annotatable` on
    /// requests; docs/specs/message-annotations.md). A Mac without it would drop the notes, so the phone offers
    /// none for it. Left out of the wire when false, like on the Mac side, so a Mac and a phone that both
    /// predate it exchange exactly what they always did.
    @OmitFalse public var annotations: Bool
    /// The Mac takes attachment and image annotations (`answer.submit` `attachmentAnnotations`;
    /// docs/specs/attachment-annotations.md). Older Macs do not send it, so the phone hides
    /// attachment/image annotation tools for them. Left out of the wire when false.
    @OmitFalse public var attachmentAnnotations: Bool
    /// The Mac takes rendered HTML attachment and inline HTML preview annotations
    /// (`docs/specs/html-annotations.md`). Older Macs do not send it, so the phone hides HTML
    /// annotation tools instead of silently dropping marks. Left out of the wire when false.
    @OmitFalse public var htmlAnnotations: Bool
    /// The Mac serves non-blocking notes.
    @OmitFalse public var notes: Bool
    @OmitFalse public var batchNoteAck: Bool
    /// The Mac answers `history.session.get` (the earlier exchanges of an Agent session) and sends the session key
    /// with its requests (`RequestView.agentKey`; docs/specs/ios-session-history.md). A Mac without it has no
    /// history to show, so the phone offers none for it. Left out of the wire when false, like `annotations`.
    @OmitFalse public var sessionHistory: Bool
    /// The Mac describes the pictures of past exchanges (`pictures` of `history.session.get`, of the exchanges and of
    /// their questions) and answers `history.exchange.get` (docs/specs/ios-history-pictures.md). A Mac without it
    /// has none, so the phone asks for neither. Left out of the wire when false, like `sessionHistory`.
    @OmitFalse public var historyPictures: Bool
    /// The Mac leaves the live activity of a working Agent nobody watches (its tool, step count and last activity time)
    /// out of the Agents list for a phone that asked for it (`Hello.leanAgents`; docs/specs/ios-traffic-reduction.md
    /// §3.2). A phone reads it to know that the Mac understood. Left out of the wire when false.
    @OmitFalse public var leanAgents: Bool
    /// The Mac opens binary envelopes and blob frames from a phone that said `Hello.binary`, and sends them to it
    /// (docs/specs/ios-attachment-traffic.md §5.3). A phone sends binary only after it has read this in `hello.ack`;
    /// a Mac that does not send it gets the JSON envelope, which every Mac reads. Left out of the wire when false.
    @OmitFalse public var binary: Bool
    /// The Mac answers `asset.get` with `variant: preview` by sending a downscaled AVIF of an image that has
    /// `AssetRef.preview` (docs/specs/ios-attachment-traffic.md §5.4). A phone asks for a preview only of a Mac that
    /// declares this; an older Mac would send the whole file anyway. Left out of the wire when false.
    @OmitFalse public var assetPreview: Bool
    @OmitFalse public var htmlBlocks: Bool
    @OmitFalse public var attachmentLinks: Bool
    @OmitFalse public var attachmentImages: Bool
    /// The Mac resolves local Markdown links and inline images into `inlineAssets` sidecars
    /// (`docs/specs/remote-inline-assets.md`). Left out of the wire when false.
    @OmitFalse public var inlineAssets: Bool
    /// The Mac keeps the links to todos (`askhuman://todo/<id>`) in the messages of a phone that said
    /// `Hello.messageRefs`, resolves them into `refs` sidecars and answers `todo.get` (docs/specs/todo-collaboration.md
    /// 6.3). Left out of the wire when false; a Mac without it writes each such link as plain text.
    @OmitFalse public var messageRefs: Bool
    /// The Mac keeps inline agent session links (`askhuman://agent/<kind>:<id>`) in messages of a phone that said
    /// `Hello.agentRefs` and resolves them into `kind == "agent"` `refs` sidecars (docs/specs/agent-refs.md).
    /// Left out of the wire when false; a Mac without it flattens each such link to plain text.
    @OmitFalse public var agentRefs: Bool
    /// The Mac sends the marks on its sessions (`marks.state`) to a phone that said `Hello.sessionMarks`, and takes
    /// `session.edit` for the mark and the title of a session (docs/specs/session-marks.md). A Mac without it has no
    /// marks to show and takes no edit, so the phone offers none for it. Left out of the wire when false.
    @OmitFalse public var sessionMarks: Bool
    @OmitFalse public var localTransfer: Bool

    public init(
        newTask: Bool, interject: Bool, watch: Bool, todos: Bool = false, answerTodos: Bool = false,
        away: Bool = false, annotations: Bool = false, attachmentAnnotations: Bool = false,
        htmlAnnotations: Bool = false, liveUpdate: Bool = false, sessionHistory: Bool = false,
        historyPictures: Bool = false, trafficSync: Bool = false, trafficUsage: Bool = false,
        leanAgents: Bool = false, binary: Bool = false, assetPreview: Bool = false, htmlBlocks: Bool = false, attachmentLinks: Bool = false, attachmentImages: Bool = false, notes: Bool = false,
        batchNoteAck: Bool = false,
        taskSkills: Bool = false, inlineAssets: Bool = false, messageRefs: Bool = false, agentRefs: Bool = false,
        sessionMarks: Bool = false,
        bgMqttPush: Bool = false, pushProbe: Bool = false, unifiedPush: Bool = false, localTransfer: Bool = false
    ) {
        self.bgMqttPush = bgMqttPush
        self.pushProbe = pushProbe
        self.unifiedPush = unifiedPush
        self.sessionMarks = sessionMarks
        self.assetPreview = assetPreview
        self.htmlBlocks = htmlBlocks
        self.attachmentLinks = attachmentLinks
        self.attachmentImages = attachmentImages
        self.inlineAssets = inlineAssets
        self.messageRefs = messageRefs
        self.agentRefs = agentRefs
        self.localTransfer = localTransfer
        self.binary = binary
        self.leanAgents = leanAgents
        self.trafficUsage = trafficUsage
        self.trafficSync = trafficSync
        self.liveUpdate = liveUpdate
        self.newTask = newTask
        self.taskSkills = taskSkills
        self.interject = interject
        self.watch = watch
        self.todos = todos
        self.answerTodos = answerTodos
        self.away = away
        self.annotations = annotations
        self.attachmentAnnotations = attachmentAnnotations
        self.htmlAnnotations = htmlAnnotations
        self.notes = notes
        self.batchNoteAck = batchNoteAck
        self.sessionHistory = sessionHistory
        self.historyPictures = historyPictures
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        bgMqttPush = try c.decodeIfPresent(Bool.self, forKey: .bgMqttPush) ?? false
        pushProbe = try c.decodeIfPresent(Bool.self, forKey: .pushProbe) ?? false
        unifiedPush = try c.decodeIfPresent(Bool.self, forKey: .unifiedPush) ?? false
        newTask = try c.decode(Bool.self, forKey: .newTask)
        taskSkills = try c.decodeIfPresent(Bool.self, forKey: .taskSkills) ?? false
        interject = try c.decode(Bool.self, forKey: .interject)
        watch = try c.decode(Bool.self, forKey: .watch)
        todos = try c.decodeIfPresent(Bool.self, forKey: .todos) ?? false
        answerTodos = try c.decodeIfPresent(Bool.self, forKey: .answerTodos) ?? false
        away = try c.decodeIfPresent(Bool.self, forKey: .away) ?? false
        annotations = try c.decodeIfPresent(Bool.self, forKey: .annotations) ?? false
        attachmentAnnotations = try c.decodeIfPresent(Bool.self, forKey: .attachmentAnnotations) ?? false
        htmlAnnotations = try c.decodeIfPresent(Bool.self, forKey: .htmlAnnotations) ?? false
        batchNoteAck = try c.decodeIfPresent(Bool.self, forKey: .batchNoteAck) ?? false
        notes = try c.decodeIfPresent(Bool.self, forKey: .notes) ?? false
        trafficUsage = try c.decodeIfPresent(Bool.self, forKey: .trafficUsage) ?? false
        trafficSync = try c.decodeIfPresent(Bool.self, forKey: .trafficSync) ?? false
        liveUpdate = try c.decodeIfPresent(Bool.self, forKey: .liveUpdate) ?? false
        sessionHistory = try c.decodeIfPresent(Bool.self, forKey: .sessionHistory) ?? false
        historyPictures = try c.decodeIfPresent(Bool.self, forKey: .historyPictures) ?? false
        leanAgents = try c.decodeIfPresent(Bool.self, forKey: .leanAgents) ?? false
        binary = try c.decodeIfPresent(Bool.self, forKey: .binary) ?? false
        attachmentLinks = try c.decodeIfPresent(Bool.self, forKey: .attachmentLinks) ?? false
        attachmentImages = try c.decodeIfPresent(Bool.self, forKey: .attachmentImages) ?? false
        htmlBlocks = try c.decodeIfPresent(Bool.self, forKey: .htmlBlocks) ?? false
        assetPreview = try c.decodeIfPresent(Bool.self, forKey: .assetPreview) ?? false
        inlineAssets = try c.decodeIfPresent(Bool.self, forKey: .inlineAssets) ?? false
        messageRefs = try c.decodeIfPresent(Bool.self, forKey: .messageRefs) ?? false
        agentRefs = try c.decodeIfPresent(Bool.self, forKey: .agentRefs) ?? false
        sessionMarks = try c.decodeIfPresent(Bool.self, forKey: .sessionMarks) ?? false
        localTransfer = try c.decodeIfPresent(Bool.self, forKey: .localTransfer) ?? false
    }
}

public struct SlotInfo: Codable, Equatable, Sendable {
    public var active: Bool
    public var autoActivation: Bool

    public init(active: Bool, autoActivation: Bool) {
        self.active = active
        self.autoActivation = autoActivation
    }
}

public struct AgentRef: Codable, Equatable, Hashable, Sendable {
    public var kind: String
    public var label: String

    public init(kind: String, label: String) {
        self.kind = kind
        self.label = label
    }
}

public struct ProjectRef: Codable, Equatable, Hashable, Sendable {
    public var key: String
    public var name: String
    /// The project's repository as todo sync names it (`github.com/acme/app`, the same value as
    /// `TodoProjectRow.repo`). Only the Agent list carries it, and only while the Mac syncs todos:
    /// it is what ties an Agent to the project rows of the Todos tab. Older Macs never send it.
    public var repo: String?

    public init(key: String, name: String, repo: String? = nil) {
        self.key = key
        self.name = name
        self.repo = repo
    }
}

// MARK: pairing (plan §3.3)

public struct PairRequest: WireMessage {
    public static let type = "pair.request"
    public var phoneId: String
    public var name: String
    /// Phone ephemeral X25519 public key, base64url.
    public var ek: String
    public var appVer: String
    public var proto: Int

    public var platform: String?

    public init(phoneId: String, name: String, ek: String, appVer: String, proto: Int = Wire.proto, platform: String? = nil) {
        self.platform = platform
        self.phoneId = phoneId
        self.name = name
        self.ek = ek
        self.appVer = appVer
        self.proto = proto
    }
}

public struct PairPending: WireMessage {
    public static let type = "pair.pending"
    public var macId: String
}

public struct PairReject: WireMessage {
    public static let type = "pair.reject"
    public var reason: String
}

public struct PairAccept: WireMessage {
    public static let type = "pair.accept"
    public var macId: String
    public var macName: String
    public var macIcon: String?
    public var caps: Caps
}

public struct PairDone: WireMessage {
    public static let type = "pair.done"
    public var name: String
    public var handle: String?
    public var env: String?
    public var expiresAt: Int64?

    public init(name: String, handle: String? = nil, env: String? = nil, expiresAt: Int64? = nil) {
        self.name = name
        self.handle = handle
        self.env = env
        self.expiresAt = expiresAt
    }
}

// MARK: handshake and sync

public struct Hello: WireMessage {
    public static let type = "hello"
    public var platform: String?
    @OmitFalse public var bgMqttPush: Bool
    @OmitFalse public var deferSync: Bool
    @OmitEmpty public var displayedRequestIds: [String]
    @OmitFalse public var displayedOverflow: Bool
    public var nonce: String
    public var proto: Int
    public var appVer: String
    public var deviceName: String
    public var deviceIcon: String?
    public var foreground: Bool?
    @OmitFalse public var trafficUsage: Bool
    @OmitFalse public var lifecycleResults: Bool
    @OmitFalse public var trafficSync: Bool
    /// The phone merges lean watch frames: a latest text it already holds comes as a reference to it, and a frame that has
    /// `latestText` has no legacy `text`.
    @OmitFalse public var leanWatch: Bool
    /// The phone shows a working Agent nobody watches without its live tool, step count and activity time, so the Mac
    /// need not send a change that only touches them (docs/specs/ios-traffic-reduction.md §3.2). The Mac answers with
    /// `Caps.leanAgents`.
    @OmitFalse public var leanAgents: Bool
    /// The phone opens compressed envelopes (`"z":1`, raw DEFLATE; docs/specs/ios-traffic-reduction.md §3.3). The Mac
    /// compresses only the list streams, and only for a phone that said so in its latest `hello`.
    @OmitFalse public var compression: Bool
    /// The phone opens binary envelopes (the `0xA1` format) and blob frames. The Mac then sends it every message after
    /// `hello` in the binary envelope and `asset.chunk` as a blob frame, and takes `upload.chunk` as a blob frame from
    /// it (docs/specs/ios-attachment-traffic.md §5). The `hello` itself is always JSON.
    @OmitFalse public var binary: Bool
    /// The phone accepts optional `inlineViews` inside `inbox.snapshot` to skip `request.get` RTTs.
    @OmitFalse public var inlineSnapshot: Bool
    /// The phone renders `inlineAssets` sidecars on requests and history exchanges.
    @OmitFalse public var inlineAssets: Bool
    /// The phone opens the links to todos in a message (`askhuman://todo/<id>`) and renders `refs` sidecars. The Mac
    /// answers with `Caps.messageRefs`; without both the Mac writes each such link as plain text, as before.
    @OmitFalse public var messageRefs: Bool
    /// The phone opens inline agent session links (`askhuman://agent/<kind>:<id>`) and renders `kind == "agent"`
    /// `refs` sidecars (docs/specs/agent-refs.md). The Mac answers with `Caps.agentRefs`; without both the Mac
    /// flattens each such link to plain text.
    @OmitFalse public var agentRefs: Bool
    /// The phone draws marks on sessions and edits them: the Mac sends it `marks.state` after `hello` and on every change,
    /// and takes its `session.edit`. The Mac answers with `Caps.sessionMarks`; a Mac without it sends and takes nothing.
    @OmitFalse public var sessionMarks: Bool

    public init(
        nonce: String, proto: Int = Wire.proto, appVer: String, deviceName: String, deviceIcon: String? = nil,
        foreground: Bool? = nil, lifecycleResults: Bool = false, trafficSync: Bool = false, trafficUsage: Bool = false,
        leanWatch: Bool = false, leanAgents: Bool = false, compression: Bool = false, binary: Bool = false,
        inlineSnapshot: Bool = false, inlineAssets: Bool = false, messageRefs: Bool = false, agentRefs: Bool = false,
        sessionMarks: Bool = false,
        platform: String? = nil, bgMqttPush: Bool = false, deferSync: Bool = false,
        displayedRequestIds: [String] = [], displayedOverflow: Bool = false
    ) {
        self.platform = platform
        self.bgMqttPush = bgMqttPush
        self.deferSync = deferSync
        self.displayedRequestIds = displayedRequestIds
        self.displayedOverflow = displayedOverflow
        self.sessionMarks = sessionMarks
        self.binary = binary
        self.inlineSnapshot = inlineSnapshot
        self.inlineAssets = inlineAssets
        self.messageRefs = messageRefs
        self.agentRefs = agentRefs
        self.nonce = nonce
        self.proto = proto
        self.appVer = appVer
        self.deviceName = deviceName
        self.deviceIcon = deviceIcon
        self.foreground = foreground
        self.lifecycleResults = lifecycleResults
        self.trafficUsage = trafficUsage
        self.trafficSync = trafficSync
        self.leanWatch = leanWatch
        self.leanAgents = leanAgents
        self.compression = compression
    }
}

public struct HelloAck: WireMessage {
    public static let type = "hello.ack"
    @OmitFalse public var syncDeferred: Bool = false
    public var nonce: String
    /// Gateway epoch; changes on every Mac gateway start.
    public var epoch: String
    public var macName: String
    public var macIcon: String?
    public var caps: Caps
    public var slot: SlotInfo
    public var directHosts: [String]?
    public var directPort: UInt16?
    public var directFixedHost: String?
}

public struct ErrorBody: WireMessage {
    public static let type = "error"
    /// Message id or client message id the error refers to.
    public var ref: String
    /// `clock_skew`, `unknown_type`, `not_paired`, `rate_limited`, `internal`, …
    public var code: String
    public var message: String?
}

public struct Resync: WireMessage {
    public static let type = "resync"
    /// `inbox`, `agents`, `follow`, `slot`, `away` or `marks`.
    public var stream: String

    public init(stream: String) { self.stream = stream }
}

public struct Ping: WireMessage {
    public static let type = "ping"
    public var t: Int64

    public init(t: Int64) { self.t = t }
}

public struct Pong: WireMessage {
    public static let type = "pong"
    public var t: Int64
}

public struct MacInfo: WireMessage {
    public static let type = "mac.info"
    public var macName: String
    public var macIcon: String?
}

public struct Unpair: WireMessage {
    public static let type = "unpair"
    public init() {}
}

public struct Unpaired: WireMessage {
    public static let type = "unpaired"
    public init() {}
}

public struct PushRegister: WireMessage {
    public static let type = "push.register"
    public var handle: String
    public var env: String
    public var expiresAt: Int64

    public var provider: String?
    public var verified: Bool?
    public var p256dh: String?
    public var auth: String?

    public init(
        handle: String, env: String, expiresAt: Int64, provider: String? = nil, verified: Bool? = nil,
        p256dh: String? = nil, auth: String? = nil
    ) {
        self.provider = provider
        self.verified = verified
        self.handle = handle
        self.env = env
        self.expiresAt = expiresAt
        self.p256dh = p256dh
        self.auth = auth
    }
}

public struct PushState: WireMessage {
    public static let type = "push.state"
    public var provider: String?
    public var verified: Bool?
    public var regGeneration: UInt64?
    public var probeStatus: String?
    /// `ok`, `missing`, `gone` or `error`.
    public var status: String
}

public struct PushDeliver: WireMessage {
    public static let type = "push.deliver"
    public var eventId: String
    public var kind: String
    public var collapseId: String
    public var payload: PushPlain

    public init(eventId: String, kind: String, collapseId: String, payload: PushPlain) {
        self.eventId = eventId
        self.kind = kind
        self.collapseId = collapseId
        self.payload = payload
    }
}

public struct PushAck: WireMessage {
    public static let type = "push.ack"
    public var eventId: String

    public init(eventId: String) {
        self.eventId = eventId
    }
}

public struct PushUnregister: WireMessage {
    public static let type = "push.unregister"
    public var regGeneration: UInt64?

    public init(regGeneration: UInt64? = nil) {
        self.regGeneration = regGeneration
    }
}

public struct PushProbe: WireMessage {
    public static let type = "push.probe"
    public var probeNonce: String
    public var regGeneration: UInt64
    public var delaySecs: UInt32?

    public init(probeNonce: String, regGeneration: UInt64, delaySecs: UInt32? = nil) {
        self.probeNonce = probeNonce
        self.regGeneration = regGeneration
        self.delaySecs = delaySecs
    }
}

public struct PushProbeAck: WireMessage {
    public static let type = "push.probe.ack"
    public var probeNonce: String
    public var regGeneration: UInt64

    public init(probeNonce: String, regGeneration: UInt64) {
        self.probeNonce = probeNonce
        self.regGeneration = regGeneration
    }
}

// MARK: requests

public struct AssetRef: Codable, Equatable, Hashable, Sendable {
    public var assetId: String
    public var name: String
    public var size: UInt64
    public var mime: String
    public var isImage: Bool
    /// base64url JPEG thumbnail (≤ 24 KB) for images.
    public var thumb: String?
    @OmitFalse public var tooLarge: Bool
    /// A picture of the history whose file is no longer on the Mac (docs/specs/ios-history-pictures.md HP8): it has
    /// no thumbnail and cannot be fetched. Never set on the files of a request.
    @OmitFalse public var gone: Bool
    /// The phone may ask for a downscaled preview of this image instead of the file (`AssetGet.variant`;
    /// docs/specs/ios-attachment-traffic.md §5.4). Judged by the Mac from the type and the size alone, so it may still
    /// answer with the original. Left out of the wire when false.
    @OmitFalse public var preview: Bool
    /// The Mac accepts a tap on an absolute project path in this pending Markdown document.
    @OmitFalse public var projectFileLinks: Bool
    /// SHA-256 (lowercase hex) of the file as it was when the request was built: the key a phone caches what it
    /// downloaded under, so the same content in a later request is not downloaded again. The files of a request only,
    /// never the pictures of the history (docs/specs/ios-attachment-traffic.md AT13).
    public var sha256: String?

    public init(assetId: String, name: String, size: UInt64, mime: String, isImage: Bool, thumb: String? = nil, tooLarge: Bool = false, gone: Bool = false, preview: Bool = false, projectFileLinks: Bool = false, sha256: String? = nil) {
        self.assetId = assetId
        self.name = name
        self.size = size
        self.mime = mime
        self.isImage = isImage
        self.thumb = thumb
        self.tooLarge = tooLarge
        self.gone = gone
        self.preview = preview
        self.projectFileLinks = projectFileLinks
        self.sha256 = sha256
    }
}

public struct OptionView: Codable, Equatable, Hashable, Sendable {
    public var text: String
    public var recommended: Bool
    @OmitFalse public var todo: Bool

    public init(text: String, recommended: Bool, todo: Bool = false) {
        self.text = text
        self.recommended = recommended
        self.todo = todo
    }
}

public struct QuestionView: Codable, Equatable, Hashable, Sendable {
    public var text: String
    public var options: [OptionView]

    public init(text: String, options: [OptionView]) {
        self.text = text
        self.options = options
    }
}

public struct MessageView: Codable, Equatable, Hashable, Sendable {
    public var text: String
    public var files: [AssetRef]

    public init(text: String, files: [AssetRef]) {
        self.text = text
        self.files = files
    }
}

public enum NoteReplyMode: String, Sendable {
    case interject, wake, off
}

public struct AskView: Codable, Equatable, Hashable, Sendable {
    public var isMarkdown: Bool
    public var message: MessageView
    public var questions: [QuestionView]
    public var selectOnly: Bool
    public var single: Bool
    @OmitFalse public var whatsNext: Bool
    /// The quick replies the answer screen's menu offers, in the order they are shown: the Mac's own list as it was
    /// when the question was created (docs/specs/special-replies.md D27, N8). Empty where the menu has no replies
    /// (What's next, select-only questions) and from Macs that predate them.
    @OmitEmpty public var quickReplies: [String]
    /// The phone may let the user select text in this question's message and write notes on it
    /// (docs/specs/message-annotations.md). Only a Mac that takes notes sets it, so an older Mac never does;
    /// an older phone ignores it.
    @OmitFalse public var annotatable: Bool
    /// The todo options of this question are the project's live queue, like What's next's: a Stop confirmation of a
    /// project (docs/specs/todo-list-actions.md D10). The phone lists the queue itself, with the actions every todo
    /// list has, instead of the todos the question was made with. Only a Mac that knows it sets it; an older phone
    /// ignores it and shows the question as it was made.
    @OmitFalse public var todoQueue: Bool
    @OmitFalse public var isNote: Bool
    @OmitFalse public var awayReport: Bool
    /// The Mac's current reply mode, sent only for notes.
    public var replyMode: String?

    private enum CodingKeys: String, CodingKey {
        case isMarkdown, message, questions, selectOnly, single, whatsNext, quickReplies, annotatable, todoQueue
        case isNote = "async"
        case replyMode, awayReport
    }

    public init(
        isMarkdown: Bool, message: MessageView, questions: [QuestionView], selectOnly: Bool, single: Bool,
        whatsNext: Bool = false, quickReplies: [String] = [], annotatable: Bool = false, todoQueue: Bool = false,
        isNote: Bool = false, replyMode: String? = nil, awayReport: Bool = false
    ) {
        self.isMarkdown = isMarkdown
        self.message = message
        self.questions = questions
        self.selectOnly = selectOnly
        self.single = single
        self.whatsNext = whatsNext
        self.quickReplies = quickReplies
        self.annotatable = annotatable
        self.todoQueue = todoQueue
        self.isNote = isNote
        self.awayReport = awayReport
        self.replyMode = replyMode
    }

    /// Whether an accepted `send` payload is a pure note acknowledgement (no reply text,
    /// attachments, or annotations were sent to the Agent).
    public func isNoteReceivedOnly(
        answers: [AnswerItem],
        annotations: [AnnotationItem],
        attachmentAnnotations: [AttachmentAnnotationGroup]
    ) -> Bool {
        guard isNote, annotations.isEmpty, attachmentAnnotations.isEmpty else { return false }
        for answer in answers {
            if let text = answer.text, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return false }
            if !answer.images.isEmpty || !answer.files.isEmpty { return false }
        }
        return answers.first?.sel == [0]
    }

    public var noteReplyMode: NoteReplyMode { replyMode.flatMap(NoteReplyMode.init(rawValue:)) ?? .off }

    /// The todos among the options are the project's live queue: What's next's, or a Stop confirmation's.
    public var listsTodoQueue: Bool { whatsNext || todoQueue }
}

public struct ConfirmFieldView: Codable, Equatable, Hashable, Sendable {
    public var id: String
    public var label: String
    public var value: String
    /// `text`, `path` or `timestamp`.
    public var kind: String

    public init(id: String, label: String, value: String, kind: String) {
        self.id = id
        self.label = label
        self.value = value
        self.kind = kind
    }
}

public struct ConfirmDetailView: Codable, Equatable, Hashable, Sendable {
    public var summary: String
    public var bodyMd: String

    public init(summary: String, bodyMd: String) {
        self.summary = summary
        self.bodyMd = bodyMd
    }

    public var trimmedBody: String {
        bodyMd.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Trimmed summary shown above the body, omitted when blank or identical to the trimmed body.
    public var distinctSummary: String? {
        let trimmed = summary.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != trimmedBody else { return nil }
        return trimmed
    }
}

public struct ConfirmChoiceView: Codable, Equatable, Hashable, Sendable {
    public var wireIndex: Int
    public var label: String
    public var description: String
    /// Action role (`default`, `primary`, `danger`, …), lowercase.
    public var role: String
    public var recommended: Bool

    public init(wireIndex: Int, label: String, description: String, role: String, recommended: Bool) {
        self.wireIndex = wireIndex
        self.label = label
        self.description = description
        self.role = role
        self.recommended = recommended
    }
}

public struct ConfirmInputView: Codable, Equatable, Hashable, Sendable {
    public var id: String
    public var label: String
    public var placeholder: String
    public var maxChars: Int
    /// Choice index that makes the input visible; `nil` means always visible.
    public var visibleWhenIndex: Int?
    /// Optional list of choice indices that make the input visible (takes precedence when non-empty).
    public var visibleWhenIndices: [Int]?
    /// Whether a non-empty value is required when the input is visible.
    @OmitFalse public var required: Bool

    public init(
        id: String, label: String, placeholder: String, maxChars: Int, visibleWhenIndex: Int? = nil,
        visibleWhenIndices: [Int]? = nil, required: Bool = false
    ) {
        self.id = id
        self.label = label
        self.placeholder = placeholder
        self.maxChars = maxChars
        self.visibleWhenIndex = visibleWhenIndex
        self.visibleWhenIndices = visibleWhenIndices
        self.required = required
    }
}

public struct ConfirmView: Codable, Equatable, Hashable, Sendable {
    public var title: String
    public var context: [ConfirmFieldView]
    public var detail: ConfirmDetailView
    public var choices: [ConfirmChoiceView]
    public var defaultIndex: Int?
    public var input: ConfirmInputView?
    /// Wire index that dismissing the confirmation maps to.
    public var dismissIndex: Int?
    public var submitLabel: String
    /// Unix milliseconds.
    public var expiresAt: Int64

    public init(
        title: String, context: [ConfirmFieldView], detail: ConfirmDetailView, choices: [ConfirmChoiceView],
        defaultIndex: Int? = nil, input: ConfirmInputView? = nil, dismissIndex: Int? = nil, submitLabel: String,
        expiresAt: Int64
    ) {
        self.title = title
        self.context = context
        self.detail = detail
        self.choices = choices
        self.defaultIndex = defaultIndex
        self.input = input
        self.dismissIndex = dismissIndex
        self.submitLabel = submitLabel
        self.expiresAt = expiresAt
    }
}

public struct ContextUsageView: Codable, Equatable, Hashable, Sendable {
    public var usedTokens: UInt64
    public var windowTokens: UInt64
    /// Rounded percentage remaining (0..=100).
    public var remainingPercent: Int
    @OmitFalse public var estimated: Bool

    public init(usedTokens: UInt64, windowTokens: UInt64, remainingPercent: Int, estimated: Bool = false) {
        self.usedTokens = usedTokens
        self.windowTokens = windowTokens
        self.remainingPercent = remainingPercent
        self.estimated = estimated
    }
}

/// Snapshot of the asking session's metadata when the request went out. Additive: older Macs omit it.
public struct RequestSessionInfo: Codable, Equatable, Hashable, Sendable {
    public var model: String?
    public var reasoning: String?
    public var speed: TaskSpeed?
    public var maxMode: Bool?
    public var context: ContextUsageView?
    public var workspace: String?
    /// Unix milliseconds when this metadata was reported by the Agent, if known.
    public var reportedAt: Int64?

    public init(
        model: String? = nil, reasoning: String? = nil, speed: TaskSpeed? = nil, maxMode: Bool? = nil,
        context: ContextUsageView? = nil, workspace: String? = nil, reportedAt: Int64? = nil
    ) {
        self.model = model
        self.reasoning = reasoning
        self.speed = speed
        self.maxMode = maxMode
        self.context = context
        self.workspace = workspace
        self.reportedAt = reportedAt
    }
}

/// Availability of a local Markdown link or inline image resolved on the originating Mac.
public enum InlineAssetStatus: String, Codable, Equatable, Hashable, Sendable {
    case file
    case directory
    case missing
    case tooLarge = "too_large"
}

/// Sidecar entry mapping one or more normalized `refKey`s in Markdown text to a host-side asset.
public struct InlineAssetRef: Codable, Equatable, Hashable, Sendable {
    public var refKeys: [String]
    public var status: InlineAssetStatus
    public var asset: AssetRef?
    public var name: String?

    public init(refKeys: [String], status: InlineAssetStatus, asset: AssetRef? = nil, name: String? = nil) {
        self.refKeys = refKeys
        self.status = status
        self.asset = asset
        self.name = name
    }
}

/// A todo (`askhuman://todo/<id>`) or Agent session (`askhuman://agent/<kind>:<id>`) that a message links to, as it
/// stands: what the chip standing for it shows (docs/specs/todo-collaboration.md D7, D8; docs/specs/agent-refs.md §4.2).
/// A sidecar of the text, like `InlineAssetRef`, keyed by the target the link carries.
public struct RefView: Codable, Equatable, Hashable, Sendable {
    /// What is referred to (`"todo"` or `"agent"`); a kind this app does not know is skipped.
    public var kind: String
    public var id: String
    /// Todo: `pending`, `claimed`, `waiting`, `done` or `gone`.
    /// Agent: `working`, `waiting`, `idle`, `ended` or `gone`.
    public var state: String
    /// Todo only: the project the todo sits under, as `todo.list.get` names it. Absent when `gone`.
    public var project: String?
    /// Agent only: canonical `"<kind>:<full_session_id>"` pinned on ingest when uniquely resolved.
    public var resolvedId: String?
    /// Agent only: normalized lowercase Agent kind (`claude`, `codex`, `cursor`, `grok`, `pi`, `antigravity`, `dsh`).
    public var agentKind: String?
    /// Agent only: live latest session title clipped to `Wire.sessionTitleMaxChars`.
    public var title: String?
    /// Agent only: `true` when a prefix matched 2+ distinct sessions of that kind (fail-closed).
    @OmitFalse public var ambiguous: Bool

    public init(
        kind: String = "todo",
        id: String,
        state: String,
        project: String? = nil,
        resolvedId: String? = nil,
        agentKind: String? = nil,
        title: String? = nil,
        ambiguous: Bool = false
    ) {
        self.kind = kind
        self.id = id
        self.state = state
        self.project = project
        self.resolvedId = resolvedId
        self.agentKind = agentKind
        self.title = title
        self.ambiguous = ambiguous
    }
}

public struct RequestView: Codable, Equatable, Hashable, Sendable {
    public var id: String
    /// Admission order on the originating Mac. Older Macs omit it.
    public var sequence: UInt64?
    /// `ask` or `confirm`.
    public var kind: String
    /// Unix milliseconds.
    public var createdAt: Int64
    public var agent: AgentRef
    public var project: ProjectRef
    /// Title of the Agent session that asks, as the Mac knew it when it delivered the request (one line);
    /// `nil` when it knew none. Older Macs never send it.
    public var sessionTitle: String?
    /// The key (`{kind}:{sessionId}`, the same string as `AgentView.key`) of the Agent session that asks, when the
    /// Mac knows it is a real session; what `history.session.get` is asked with. Older Macs never send it.
    public var agentKey: String?
    /// Metadata snapshot of the asking session (model, reasoning, speed, max mode, context, workspace).
    /// Older Macs omit it.
    public var sessionInfo: RequestSessionInfo?
    public var source: String
    public var contentHash: String
    @OmitFalse public var truncated: Bool
    /// The Agent asked although the user is away, because it cannot go on or is done. Older Macs never
    /// send it.
    @OmitFalse public var escalated: Bool
    /// The originating Mac opted this note into the usual question alerts.
    @OmitFalse public var noteAlert: Bool
    public var isQuietNote: Bool { ask?.isNote == true && !noteAlert }
    public var ask: AskView?
    public var confirm: ConfirmView?
    /// Local Markdown links and inline images resolved on the originating Mac.
    @OmitEmpty public var inlineAssets: [InlineAssetRef]
    /// The todos the text links to, as they stood when the Mac made the request. Only a Mac that announced
    /// `Caps.messageRefs` sends it, and only to a phone that said `Hello.messageRefs`.
    @OmitEmpty public var refs: [RefView]

    public init(
        id: String, kind: String, createdAt: Int64, sequence: UInt64? = nil, agent: AgentRef, project: ProjectRef, sessionTitle: String? = nil,
        agentKey: String? = nil, sessionInfo: RequestSessionInfo? = nil, source: String, contentHash: String, truncated: Bool = false, escalated: Bool = false,
        noteAlert: Bool = false, ask: AskView? = nil, confirm: ConfirmView? = nil, inlineAssets: [InlineAssetRef] = [], refs: [RefView] = []
    ) {
        self.id = id
        self.sequence = sequence
        self.kind = kind
        self.createdAt = createdAt
        self.agent = agent
        self.project = project
        self.sessionTitle = sessionTitle
        self.agentKey = agentKey
        self.sessionInfo = sessionInfo
        self.source = source
        self.contentHash = contentHash
        self.truncated = truncated
        self.escalated = escalated
        self.noteAlert = noteAlert
        self.ask = ask
        self.confirm = confirm
        self.inlineAssets = inlineAssets
        self.refs = refs
    }
}

public struct RequestSummary: Codable, Equatable, Hashable, Sendable {
    public var id: String
    public var kind: String
    public var project: ProjectRef
    public var agent: AgentRef
    /// The same title as `RequestView.sessionTitle`.
    public var sessionTitle: String?
    public var createdAt: Int64
    public var preview: String
    public var contentHash: String
    public var size: UInt64
    /// The same flag as `RequestView.escalated`.
    @OmitFalse public var escalated: Bool

    public init(
        id: String, kind: String, project: ProjectRef, agent: AgentRef, sessionTitle: String? = nil, createdAt: Int64,
        preview: String, contentHash: String, size: UInt64, escalated: Bool = false
    ) {
        self.id = id
        self.kind = kind
        self.project = project
        self.agent = agent
        self.sessionTitle = sessionTitle
        self.createdAt = createdAt
        self.preview = preview
        self.contentHash = contentHash
        self.size = size
        self.escalated = escalated
    }
}

/// How a session title is shown: trimmed, and blank counts as none.
public enum SessionTitle {
    public static func clean(_ raw: String?) -> String? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return nil }
        return trimmed
    }
}

public struct InboxSnapshot: WireMessage {
    public static let type = "inbox.snapshot"
    public var epoch: String
    public var rev: UInt64
    public var items: [RequestSummary]
    public var inlineViews: [RequestView]?

    public init(epoch: String, rev: UInt64, items: [RequestSummary], inlineViews: [RequestView]? = nil) {
        self.epoch = epoch
        self.rev = rev
        self.items = items
        self.inlineViews = (inlineViews?.isEmpty == false) ? inlineViews : nil
    }

    enum CodingKeys: String, CodingKey {
        case epoch, rev, items, inlineViews
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        epoch = try c.decode(String.self, forKey: .epoch)
        rev = try c.decode(UInt64.self, forKey: .rev)
        items = try c.decode([RequestSummary].self, forKey: .items)
        let decoded = try c.decodeIfPresent([RequestView].self, forKey: .inlineViews)
        inlineViews = (decoded?.isEmpty == false) ? decoded : nil
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(epoch, forKey: .epoch)
        try c.encode(rev, forKey: .rev)
        try c.encode(items, forKey: .items)
        if let inlineViews, !inlineViews.isEmpty {
            try c.encode(inlineViews, forKey: .inlineViews)
        }
    }
}

public struct RequestNew: WireMessage {
    public static let type = "request.new"
    public var rev: UInt64
    public var request: RequestView
    /// `false` when only the summary-level content fits; fetch the rest with `request.get`.
    public var full: Bool
}

public struct RequestGet: WireMessage {
    public static let type = "request.get"
    public var requestId: String

    public init(requestId: String) { self.requestId = requestId }
}

public struct RequestFull: WireMessage {
    public static let type = "request.full"
    public var request: RequestView
}

public struct RequestAck: WireMessage {
    public static let type = "request.ack"
    public var requestId: String

    public init(requestId: String) { self.requestId = requestId }
}

public struct RequestSeen: WireMessage {
    public static let type = "request.seen"
    public var requestId: String

    public init(requestId: String) { self.requestId = requestId }
}

public struct RequestResolved: WireMessage {
    public static let type = "request.resolved"
    public var rev: UInt64
    public var requestId: String
    /// `answered`, `cancelled`, `expired` or `answeredElsewhere`.
    public var how: String
    /// Channel display name that answered (for `answeredElsewhere`).
    public var by: String?
}

public struct AnswerItem: Codable, Equatable, Hashable, Sendable {
    /// Question index.
    public var q: Int
    /// Selected option indices.
    @DefaultEmpty public var sel: [Int]
    public var text: String?
    /// Upload ids of reply images.
    @DefaultEmpty public var images: [String]
    /// Upload ids of reply files.
    @DefaultEmpty public var files: [String]

    public init(q: Int, sel: [Int] = [], text: String? = nil, images: [String] = [], files: [String] = []) {
        self.q = q
        self.sel = sel
        self.text = text
        self.images = images
        self.files = files
    }
}

/// A note the user wrote on a passage of the message (docs/specs/message-annotations.md): the text they selected,
/// as seen (rendered, folded to one line), and what they wrote about it.
public struct AnnotationItem: Codable, Equatable, Hashable, Sendable {
    public var quote: String
    public var note: String

    public init(quote: String, note: String) {
        self.quote = quote
        self.note = note
    }
}

/// Identifies the attachment, linked local file, or reply image an annotation group belongs to
/// (docs/specs/attachment-annotations.md). Matches `annotations::AttachmentAnnotationTarget` in Rust.
public enum AttachmentAnnotationTarget: Codable, Equatable, Hashable, Sendable {
    case attachment(index: Int? = nil, path: String? = nil, assetId: String? = nil, name: String? = nil)
    case linkedFile(path: String, name: String? = nil)
    case replyImage(questionIndex: Int, imageIndex: Int? = nil, imageId: String? = nil, uploadId: String? = nil, filename: String? = nil)
    case inlineHtml(blockIndex: Int, label: String? = nil)

    private enum CodingKeys: String, CodingKey {
        case kind, index, path, assetId, name, questionIndex, imageIndex, imageId, uploadId, filename, blockIndex, label
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try c.decode(String.self, forKey: .kind)
        switch kind {
        case "attachment":
            self = .attachment(
                index: try c.decodeIfPresent(Int.self, forKey: .index),
                path: try c.decodeIfPresent(String.self, forKey: .path),
                assetId: try c.decodeIfPresent(String.self, forKey: .assetId),
                name: try c.decodeIfPresent(String.self, forKey: .name)
            )
        case "linkedFile":
            self = .linkedFile(
                path: try c.decode(String.self, forKey: .path),
                name: try c.decodeIfPresent(String.self, forKey: .name)
            )
        case "replyImage":
            self = .replyImage(
                questionIndex: try c.decode(Int.self, forKey: .questionIndex),
                imageIndex: try c.decodeIfPresent(Int.self, forKey: .imageIndex),
                imageId: try c.decodeIfPresent(String.self, forKey: .imageId),
                uploadId: try c.decodeIfPresent(String.self, forKey: .uploadId),
                filename: try c.decodeIfPresent(String.self, forKey: .filename)
            )
        case "inlineHtml":
            self = .inlineHtml(
                blockIndex: try c.decode(Int.self, forKey: .blockIndex),
                label: try c.decodeIfPresent(String.self, forKey: .label)
            )
        default:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "Unknown target kind \(kind)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .attachment(index, path, assetId, name):
            try c.encode("attachment", forKey: .kind)
            try c.encodeIfPresent(index, forKey: .index)
            try c.encodeIfPresent(path, forKey: .path)
            try c.encodeIfPresent(assetId, forKey: .assetId)
            try c.encodeIfPresent(name, forKey: .name)
        case let .linkedFile(path, name):
            try c.encode("linkedFile", forKey: .kind)
            try c.encode(path, forKey: .path)
            try c.encodeIfPresent(name, forKey: .name)
        case let .replyImage(questionIndex, imageIndex, imageId, uploadId, filename):
            try c.encode("replyImage", forKey: .kind)
            try c.encode(questionIndex, forKey: .questionIndex)
            try c.encodeIfPresent(imageIndex, forKey: .imageIndex)
            try c.encodeIfPresent(imageId, forKey: .imageId)
            try c.encodeIfPresent(uploadId, forKey: .uploadId)
            try c.encodeIfPresent(filename, forKey: .filename)
        case let .inlineHtml(blockIndex, label):
            try c.encode("inlineHtml", forKey: .kind)
            try c.encode(blockIndex, forKey: .blockIndex)
            try c.encodeIfPresent(label, forKey: .label)
        }
    }

    public var stableKey: String {
        switch self {
        case let .attachment(index, path, assetId, _):
            if let assetId, !assetId.isEmpty { return "att:asset:\(assetId)" }
            if let path, !path.isEmpty { return "att:path:\(path)" }
            return "att:idx:\(index ?? 0)"
        case let .linkedFile(path, _):
            return "link:\(path)"
        case let .replyImage(questionIndex, imageIndex, imageId, uploadId, _):
            if let imageId, !imageId.isEmpty { return "reply:id:\(imageId)" }
            if let uploadId, !uploadId.isEmpty { return "reply:upload:\(uploadId)" }
            return "reply:\(questionIndex):\(imageIndex ?? 0)"
        case let .inlineHtml(blockIndex, _):
            return "inline-html:\(blockIndex)"
        }
    }

    public var displayName: String {
        switch self {
        case let .attachment(index, path, _, name):
            if let name, !name.isEmpty { return name }
            if let path, !path.isEmpty { return (path as NSString).lastPathComponent }
            return "Attachment \((index ?? 0) + 1)"
        case let .linkedFile(path, name):
            if let name, !name.isEmpty { return name }
            return (path as NSString).lastPathComponent
        case let .replyImage(_, imageIndex, _, _, filename):
            if let filename, !filename.isEmpty { return filename }
            return "Reply image \((imageIndex ?? 0) + 1)"
        case let .inlineHtml(blockIndex, label):
            if let label, !label.isEmpty { return label }
            return "HTML preview #\(blockIndex + 1)"
        }
    }
}

public enum TextAnnotationViewMode: String, Codable, Equatable, Hashable, Sendable {
    case rendered, raw
}

public enum DiffSide: String, Codable, Equatable, Hashable, Sendable {
    case old, new
}

public struct TextAttachmentEntry: Codable, Equatable, Hashable, Sendable {
    public var quote: String
    public var note: String
    public var viewMode: TextAnnotationViewMode?
    public var lineStart: Int?
    public var lineEnd: Int?
    public var heading: String?
    public var diffSide: DiffSide?
    public var start: Int?
    public var end: Int?

    public init(
        quote: String, note: String, viewMode: TextAnnotationViewMode? = nil,
        lineStart: Int? = nil, lineEnd: Int? = nil, heading: String? = nil,
        diffSide: DiffSide? = nil, start: Int? = nil, end: Int? = nil
    ) {
        self.quote = quote
        self.note = note
        self.viewMode = viewMode
        self.lineStart = lineStart
        self.lineEnd = lineEnd
        self.heading = heading
        self.diffSide = diffSide
        self.start = start
        self.end = end
    }
}

public enum ImageMarkGeometry: Codable, Equatable, Hashable, Sendable {
    case box(x: Double, y: Double, w: Double, h: Double)
    case arrow(x1: Double, y1: Double, x2: Double, y2: Double)
    case pin(x: Double, y: Double)

    private enum CodingKeys: String, CodingKey {
        case kind, x, y, w, h, x1, y1, x2, y2
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try c.decode(String.self, forKey: .kind)
        switch kind {
        case "box":
            self = .box(
                x: try c.decode(Double.self, forKey: .x),
                y: try c.decode(Double.self, forKey: .y),
                w: try c.decode(Double.self, forKey: .w),
                h: try c.decode(Double.self, forKey: .h)
            )
        case "arrow":
            self = .arrow(
                x1: try c.decode(Double.self, forKey: .x1),
                y1: try c.decode(Double.self, forKey: .y1),
                x2: try c.decode(Double.self, forKey: .x2),
                y2: try c.decode(Double.self, forKey: .y2)
            )
        case "pin":
            self = .pin(
                x: try c.decode(Double.self, forKey: .x),
                y: try c.decode(Double.self, forKey: .y)
            )
        default:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "Unknown geometry kind \(kind)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .box(x, y, w, h):
            try c.encode("box", forKey: .kind)
            try c.encode(x, forKey: .x)
            try c.encode(y, forKey: .y)
            try c.encode(w, forKey: .w)
            try c.encode(h, forKey: .h)
        case let .arrow(x1, y1, x2, y2):
            try c.encode("arrow", forKey: .kind)
            try c.encode(x1, forKey: .x1)
            try c.encode(y1, forKey: .y1)
            try c.encode(x2, forKey: .x2)
            try c.encode(y2, forKey: .y2)
        case let .pin(x, y):
            try c.encode("pin", forKey: .kind)
            try c.encode(x, forKey: .x)
            try c.encode(y, forKey: .y)
        }
    }

    public var kindName: String {
        switch self {
        case .box: return "box"
        case .arrow: return "arrow"
        case .pin: return "pin"
        }
    }
}

public struct ImageMark: Codable, Equatable, Hashable, Sendable {
    public var number: Int
    public var geometry: ImageMarkGeometry
    public var note: String?

    public init(number: Int, geometry: ImageMarkGeometry, note: String? = nil) {
        self.number = number
        self.geometry = geometry
        self.note = note
    }
}

public struct HtmlRect: Codable, Equatable, Hashable, Sendable {
    public var x: Int
    public var y: Int
    public var w: Int
    public var h: Int

    public init(x: Int, y: Int, w: Int, h: Int) {
        self.x = x
        self.y = y
        self.w = w
        self.h = h
    }
}

public struct HtmlViewport: Codable, Equatable, Hashable, Sendable {
    public var width: Int
    public var height: Int

    public init(width: Int, height: Int) {
        self.width = width
        self.height = height
    }
}

public struct HtmlAreaElement: Codable, Equatable, Hashable, Sendable {
    public var label: String
    public var selector: String

    public init(label: String, selector: String) {
        self.label = label
        self.selector = selector
    }
}

public enum HtmlAnnotationKind: Equatable, Hashable, Sendable {
    case element(label: String, selector: String, htmlSnippet: String? = nil, bbox: HtmlRect)
    case area(bbox: HtmlRect, container: String? = nil, elements: [HtmlAreaElement] = [], totalElements: Int = 0)
    case text(quote: String, prefix: String? = nil, suffix: String? = nil, label: String, selector: String, bbox: HtmlRect? = nil)

    public var kindName: String {
        switch self {
        case .element: return "element"
        case .area: return "area"
        case .text: return "text"
        }
    }
}

public struct HtmlAnnotationEntry: Codable, Equatable, Hashable, Sendable {
    public var number: Int
    public var payload: HtmlAnnotationKind
    public var note: String?

    public init(number: Int, payload: HtmlAnnotationKind, note: String? = nil) {
        self.number = number
        self.payload = payload
        self.note = note
    }

    private enum CodingKeys: String, CodingKey {
        case number, kind, note, label, selector, htmlSnippet, bbox, container, elements, totalElements, quote, prefix, suffix
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        number = try c.decode(Int.self, forKey: .number)
        note = try c.decodeIfPresent(String.self, forKey: .note)
        let kind = try c.decode(String.self, forKey: .kind)
        switch kind {
        case "element":
            payload = .element(
                label: try c.decode(String.self, forKey: .label),
                selector: try c.decode(String.self, forKey: .selector),
                htmlSnippet: try c.decodeIfPresent(String.self, forKey: .htmlSnippet),
                bbox: try c.decode(HtmlRect.self, forKey: .bbox)
            )
        case "area":
            payload = .area(
                bbox: try c.decode(HtmlRect.self, forKey: .bbox),
                container: try c.decodeIfPresent(String.self, forKey: .container),
                elements: try c.decodeIfPresent([HtmlAreaElement].self, forKey: .elements) ?? [],
                totalElements: try c.decodeIfPresent(Int.self, forKey: .totalElements) ?? 0
            )
        case "text":
            payload = .text(
                quote: try c.decode(String.self, forKey: .quote),
                prefix: try c.decodeIfPresent(String.self, forKey: .prefix),
                suffix: try c.decodeIfPresent(String.self, forKey: .suffix),
                label: try c.decode(String.self, forKey: .label),
                selector: try c.decode(String.self, forKey: .selector),
                bbox: try c.decodeIfPresent(HtmlRect.self, forKey: .bbox)
            )
        default:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "Unknown html annotation kind \(kind)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(number, forKey: .number)
        switch payload {
        case let .element(label, selector, htmlSnippet, bbox):
            try c.encode("element", forKey: .kind)
            try c.encode(label, forKey: .label)
            try c.encode(selector, forKey: .selector)
            try c.encodeIfPresent(htmlSnippet, forKey: .htmlSnippet)
            try c.encode(bbox, forKey: .bbox)
        case let .area(bbox, container, elements, totalElements):
            try c.encode("area", forKey: .kind)
            try c.encode(bbox, forKey: .bbox)
            try c.encodeIfPresent(container, forKey: .container)
            if !elements.isEmpty { try c.encode(elements, forKey: .elements) }
            try c.encode(totalElements, forKey: .totalElements)
        case let .text(quote, prefix, suffix, label, selector, bbox):
            try c.encode("text", forKey: .kind)
            try c.encode(quote, forKey: .quote)
            try c.encodeIfPresent(prefix, forKey: .prefix)
            try c.encodeIfPresent(suffix, forKey: .suffix)
            try c.encode(label, forKey: .label)
            try c.encode(selector, forKey: .selector)
            try c.encodeIfPresent(bbox, forKey: .bbox)
        }
        try c.encodeIfPresent(note, forKey: .note)
    }
}

public enum AttachmentAnnotationGroup: Codable, Equatable, Hashable, Sendable {
    case text(target: AttachmentAnnotationTarget, entries: [TextAttachmentEntry])
    case image(
        target: AttachmentAnnotationTarget,
        marks: [ImageMark],
        annotatedPath: String? = nil,
        originalPath: String? = nil,
        bakedWidth: Int? = nil,
        bakedHeight: Int? = nil,
        naturalWidth: Int? = nil,
        naturalHeight: Int? = nil
    )
    case html(
        target: AttachmentAnnotationTarget,
        viewport: HtmlViewport? = nil,
        entries: [HtmlAnnotationEntry]
    )

    private enum CodingKeys: String, CodingKey {
        case kind, target, entries, marks, viewport, annotatedPath, originalPath, bakedWidth, bakedHeight, naturalWidth, naturalHeight
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try c.decode(String.self, forKey: .kind)
        let target = try c.decode(AttachmentAnnotationTarget.self, forKey: .target)
        switch kind {
        case "text":
            self = .text(target: target, entries: try c.decodeIfPresent([TextAttachmentEntry].self, forKey: .entries) ?? [])
        case "image":
            self = .image(
                target: target,
                marks: try c.decodeIfPresent([ImageMark].self, forKey: .marks) ?? [],
                annotatedPath: try c.decodeIfPresent(String.self, forKey: .annotatedPath),
                originalPath: try c.decodeIfPresent(String.self, forKey: .originalPath),
                bakedWidth: try c.decodeIfPresent(Int.self, forKey: .bakedWidth),
                bakedHeight: try c.decodeIfPresent(Int.self, forKey: .bakedHeight),
                naturalWidth: try c.decodeIfPresent(Int.self, forKey: .naturalWidth),
                naturalHeight: try c.decodeIfPresent(Int.self, forKey: .naturalHeight)
            )
        case "html":
            self = .html(
                target: target,
                viewport: try c.decodeIfPresent(HtmlViewport.self, forKey: .viewport),
                entries: try c.decodeIfPresent([HtmlAnnotationEntry].self, forKey: .entries) ?? []
            )
        default:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "Unknown group kind \(kind)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .text(target, entries):
            try c.encode("text", forKey: .kind)
            try c.encode(target, forKey: .target)
            try c.encode(entries, forKey: .entries)
        case let .image(target, marks, annotatedPath, originalPath, bakedWidth, bakedHeight, naturalWidth, naturalHeight):
            try c.encode("image", forKey: .kind)
            try c.encode(target, forKey: .target)
            try c.encode(marks, forKey: .marks)
            try c.encodeIfPresent(annotatedPath, forKey: .annotatedPath)
            try c.encodeIfPresent(originalPath, forKey: .originalPath)
            try c.encodeIfPresent(bakedWidth, forKey: .bakedWidth)
            try c.encodeIfPresent(bakedHeight, forKey: .bakedHeight)
            try c.encodeIfPresent(naturalWidth, forKey: .naturalWidth)
            try c.encodeIfPresent(naturalHeight, forKey: .naturalHeight)
        case let .html(target, viewport, entries):
            try c.encode("html", forKey: .kind)
            try c.encode(target, forKey: .target)
            try c.encodeIfPresent(viewport, forKey: .viewport)
            try c.encode(entries, forKey: .entries)
        }
    }

    public var target: AttachmentAnnotationTarget {
        switch self {
        case let .text(target, _), let .image(target, _, _, _, _, _, _, _), let .html(target, _, _):
            return target
        }
    }

    public var itemCount: Int {
        switch self {
        case let .text(_, entries): return entries.count
        case let .image(_, marks, _, _, _, _, _, _): return marks.count
        case let .html(_, _, entries): return entries.count
        }
    }
}

public struct AnswerSubmit: WireMessage {
    public static let type = "answer.submit"
    public var clientMsgId: String
    public var requestId: String
    /// `send` or `cancel`.
    public var action: String
    @DefaultEmpty public var answers: [AnswerItem]
    /// Ids of the project todos picked for this answer, in the order the phone lists them. The Mac puts
    /// their text into the answer and takes them off the queue, as the popup does.
    @OmitEmpty public var todoIds: [String]
    /// A one-shot instruction that travels with the answer (the bar menu on the answer screen). The Mac
    /// applies it only when this answer wins the request. Older Macs would drop it: the phone offers it
    /// only for Macs with `Caps.away`.
    public var directive: AnswerDirective?
    /// Notes written on passages of the message, in reading order (docs/specs/message-annotations.md). The Mac
    /// cleans them when the answer wins. Older Macs would drop them: the phone offers notes only for Macs with
    /// `Caps.annotations`. Absent when the user wrote none.
    @OmitEmpty public var annotations: [AnnotationItem]
    /// Notes and visual marks on attachments, linked files, or reply images
    /// (docs/specs/attachment-annotations.md). Absent when empty.
    @OmitEmpty public var attachmentAnnotations: [AttachmentAnnotationGroup]
    /// The user confirmed that sending the reply may start a new Agent turn.
    @OmitFalse public var wake: Bool

    public init(
        clientMsgId: String, requestId: String, action: String, answers: [AnswerItem], todoIds: [String] = [],
        directive: AnswerDirective? = nil, annotations: [AnnotationItem] = [],
        attachmentAnnotations: [AttachmentAnnotationGroup] = [], wake: Bool = false
    ) {
        self.clientMsgId = clientMsgId
        self.requestId = requestId
        self.action = action
        self.answers = answers
        self.todoIds = todoIds
        self.directive = directive
        self.annotations = annotations
        self.attachmentAnnotations = attachmentAnnotations
        self.wake = wake
    }
}

/// What the user asks for besides answering: turn away mode on, or stop using AskHuman in this session.
public struct AnswerDirective: Codable, Equatable, Hashable, Sendable {
    /// `away` or `mute`.
    public var kind: String
    /// `global` or `session` (mute is always about the asking session).
    public var scope: String
    public var note: String?

    public init(kind: String, scope: String, note: String? = nil) {
        self.kind = kind
        self.scope = scope
        self.note = note
    }
}

public struct AnswerAck: WireMessage {
    public static let type = "answer.ack"
    public var clientMsgId: String
    public var requestId: String
    /// `accepted`, `lost`, `expired` or `invalid`.
    public var status: String
    public var reason: String?
}

public struct NoteAckBatch: WireMessage {
    public static let type = "note.ackBatch"
    public var clientMsgId: String
    public var requestIds: [String]

    public init(clientMsgId: String, requestIds: [String]) {
        self.clientMsgId = clientMsgId
        self.requestIds = requestIds
    }
}

public struct NoteAckBatchItem: Codable, Equatable, Sendable {
    public var requestId: String
    public var status: String
    public var reason: String?

    public init(requestId: String, status: String, reason: String? = nil) {
        self.requestId = requestId
        self.status = status
        self.reason = reason
    }
}

public struct NoteAckBatchAck: WireMessage {
    public static let type = "note.ackBatchAck"
    public var clientMsgId: String
    public var results: [NoteAckBatchItem]
    public var rev: UInt64?

    public init(clientMsgId: String, results: [NoteAckBatchItem], rev: UInt64? = nil) {
        self.clientMsgId = clientMsgId
        self.results = results
        self.rev = rev
    }
}

public struct ConfirmDecide: WireMessage {
    public static let type = "confirm.decide"
    public var clientMsgId: String
    public var requestId: String
    /// Chosen wire index; `nil` with `dismiss` for the dismiss action.
    public var wireIndex: Int?
    @OmitFalse public var dismiss: Bool
    public var input: String?

    public init(clientMsgId: String, requestId: String, wireIndex: Int? = nil, dismiss: Bool = false, input: String? = nil) {
        self.clientMsgId = clientMsgId
        self.requestId = requestId
        self.wireIndex = wireIndex
        self.dismiss = dismiss
        self.input = input
    }
}

public struct ConfirmAck: WireMessage {
    public static let type = "confirm.ack"
    public var clientMsgId: String
    public var requestId: String
    public var status: String
    public var reason: String?
}

// MARK: agents, follow, watch, interject

public struct CanInterject: Codable, Equatable, Hashable, Sendable {
    public var ok: Bool
    public var reason: String?

    public init(ok: Bool, reason: String? = nil) {
        self.ok = ok
        self.reason = reason
    }
}

public struct AgentTurnResult: Codable, Equatable, Hashable, Sendable {
    public var id: String?
    public var source: String?
    public var outcome: String
    public var turnId: String?
    public var reason: String?
    public var summary: String?
    public var at: UInt64

    public init(outcome: String, turnId: String? = nil, reason: String? = nil, summary: String? = nil, at: UInt64 = 0, id: String? = nil, source: String? = nil) {
        self.id = id
        self.source = source
        self.outcome = outcome
        self.turnId = turnId
        self.reason = reason
        self.summary = summary
        self.at = at
    }
}

public struct AgentView: Codable, Equatable, Hashable, Sendable, Identifiable {
    /// `{kind}:{sessionId}`.
    public var key: String
    public var kind: String
    public var kindLabel: String
    public var sessionId: String
    public var title: String
    public var project: ProjectRef
    public var cwd: String?
    /// `working`, `idle`, `waiting` or `ended`.
    public var state: String
    public var quiescence: String?
    /// Unix milliseconds.
    public var startedAt: Int64
    public var lastActivityAt: Int64
    public var activeElapsedSecs: UInt64
    public var turnSteps: UInt64
    public var currentTool: String?
    public var waitingRequestId: String?
    public var waitingPreview: String?
    @OmitZero public var pendingInterject: UInt64
    public var editableInterject: UInt64? = nil
    @OmitFalse public var lastTurnFailed: Bool
    public var lastTurnResult: AgentTurnResult?
    public var canInterject: CanInterject
    public var followed: Bool
    public var parentSessionId: String?
    @OmitFalse public var spawnedByCollab: Bool
    public var spawnLabel: String?
    public var supervisorSessionId: String?
    @OmitFalse public var waitingSupervisor: Bool
    @OmitFalse public var silent: Bool
    public var placementLabel: String?

    public var id: String { key }

    public init(
        key: String, kind: String, kindLabel: String, sessionId: String, title: String, project: ProjectRef, state: String,
        quiescence: String? = nil,
        startedAt: Int64, lastActivityAt: Int64, activeElapsedSecs: UInt64 = 0, turnSteps: UInt64 = 0, currentTool: String? = nil,
        waitingRequestId: String? = nil, waitingPreview: String? = nil, pendingInterject: UInt64 = 0, editableInterject: UInt64? = nil,
        lastTurnFailed: Bool = false,
        lastTurnResult: AgentTurnResult? = nil, canInterject: CanInterject = CanInterject(ok: false), followed: Bool = false,
        cwd: String? = nil, parentSessionId: String? = nil, spawnedByCollab: Bool = false,
        spawnLabel: String? = nil, supervisorSessionId: String? = nil,
        waitingSupervisor: Bool = false, silent: Bool = false, placementLabel: String? = nil
    ) {
        self.key = key
        self.kind = kind
        self.kindLabel = kindLabel
        self.sessionId = sessionId
        self.title = title
        self.project = project
        self.state = state
        self.quiescence = quiescence
        self.startedAt = startedAt
        self.lastActivityAt = lastActivityAt
        self.activeElapsedSecs = activeElapsedSecs
        self.turnSteps = turnSteps
        self.currentTool = currentTool
        self.waitingRequestId = waitingRequestId
        self.waitingPreview = waitingPreview
        self.pendingInterject = pendingInterject
        self.editableInterject = editableInterject
        self.lastTurnFailed = lastTurnFailed
        self.lastTurnResult = lastTurnResult
        self.canInterject = canInterject
        self.followed = followed
        self.cwd = cwd
        self.parentSessionId = parentSessionId
        self.spawnedByCollab = spawnedByCollab
        self.spawnLabel = spawnLabel
        self.supervisorSessionId = supervisorSessionId
        self.waitingSupervisor = waitingSupervisor
        self.silent = silent
        self.placementLabel = placementLabel
    }
}

public struct AgentsSnapshot: WireMessage {
    public static let type = "agents.snapshot"
    public var epoch: String
    public var rev: UInt64
    public var agents: [AgentView]
}

public struct AgentsDelta: WireMessage {
    public static let type = "agents.delta"
    public var rev: UInt64
    @DefaultEmpty public var upsert: [AgentView]
    @DefaultEmpty public var remove: [String]
}

public struct FollowSet: WireMessage {
    public static let type = "follow.set"
    public var clientMsgId: String
    public var agentKey: String
    public var on: Bool

    public init(clientMsgId: String, agentKey: String, on: Bool) {
        self.clientMsgId = clientMsgId
        self.agentKey = agentKey
        self.on = on
    }
}

public struct FollowState: WireMessage {
    public static let type = "follow.state"
    public var rev: UInt64
    public var keys: [String]
    /// Set when the last `follow.set` was refused (`limit`).
    public var error: String?
}

public struct FollowEvent: WireMessage {
    public static let type = "follow.event"
    public var agentKey: String
    /// `done`, `waiting` or `failed`.
    public var kind: String
    public var title: String
    public var project: String
    public var preview: String

    public init(agentKey: String, kind: String, title: String, project: String, preview: String) {
        self.agentKey = agentKey
        self.kind = kind
        self.title = title
        self.project = project
        self.preview = preview
    }
}

public struct WatchOpen: WireMessage {
    public static let type = "watch.open"
    public var agentKey: String

    public init(agentKey: String) { self.agentKey = agentKey }
}

public struct WatchClose: WireMessage {
    public static let type = "watch.close"
    public var agentKey: String

    public init(agentKey: String) { self.agentKey = agentKey }
}

public struct WatchFrame: WireMessage {
    public static let type = "watch.frame"
    public var agentKey: String
    public var seq: UInt64
    public var frame: JSONValue
}

public struct WatchClosed: WireMessage {
    public static let type = "watch.closed"
    public var agentKey: String
    /// `ended`, `limit` or `notFound`.
    public var reason: String
}

public struct InterjectSend: WireMessage {
    public static let type = "interject.send"
    public var clientMsgId: String
    public var agentKey: String
    public var text: String
    @DefaultEmpty public var files: [String]
    public var expectedRevision: UInt64? = nil

    public init(clientMsgId: String, agentKey: String, text: String, files: [String] = [], expectedRevision: UInt64? = nil) {
        self.clientMsgId = clientMsgId
        self.agentKey = agentKey
        self.text = text
        self.files = files
        self.expectedRevision = expectedRevision
    }
}

public struct InterjectAck: WireMessage {
    public static let type = "interject.ack"
    public var clientMsgId: String
    public var agentKey: String
    /// `queued`, `delivered` or `rejected`.
    public var status: String
    public var reason: String?
    public var pending: UInt64
    public var notificationRegistered: Bool?
}

public struct InterjectClear: WireMessage {
    public static let type = "interject.clear"
    public var clientMsgId: String
    public var agentKey: String

    public init(clientMsgId: String, agentKey: String) {
        self.clientMsgId = clientMsgId
        self.agentKey = agentKey
    }
}

public struct InterjectQuery: WireMessage {
    public static let type = "interject.query"
    public var agentKey: String
    public var editable: Bool? = nil
    public var take: Bool? = nil
    public var clientMsgId: String? = nil

    public init(agentKey: String, editable: Bool? = nil, take: Bool? = nil, clientMsgId: String? = nil) {
        self.agentKey = agentKey
        self.editable = editable == true ? true : nil
        self.take = take == true ? true : nil
        self.clientMsgId = clientMsgId
    }
}

public struct InterjectState: WireMessage {
    public static let type = "interject.state"
    public var agentKey: String
    public var pending: UInt64
    /// Full text of the queued interjections (for recall), when requested.
    public var text: String?
    public var editable: UInt64? = nil
    public var revision: UInt64? = nil
    public var recalled: UInt64? = nil
    public var clientMsgId: String? = nil
}

public struct InterjectConsumed: WireMessage {
    public static let type = "interject.consumed"
    public var agentKey: String
}

// MARK: tasks and slot

public struct TaskOptionsGet: WireMessage {
    public static let type = "task.options.get"
    public var reqId: String?
    public var forceReload: Bool?
    public var agentKind: String?
    public init(reqId: String? = nil, forceReload: Bool? = nil, agentKind: String? = nil) {
        self.reqId = reqId
        self.forceReload = forceReload
        self.agentKind = agentKind
    }
}

public struct WorkspaceOption: Codable, Equatable, Hashable, Sendable, Identifiable {
    public var id: String
    public var label: String
    public var subtitle: String
    public var pinned: Bool
    public var lastUsedAt: Int64

    public init(id: String, label: String, subtitle: String, pinned: Bool = false, lastUsedAt: Int64 = 0) {
        self.id = id
        self.label = label
        self.subtitle = subtitle
        self.pinned = pinned
        self.lastUsedAt = lastUsedAt
    }
}

/// One model an Agent offers for a new task (`docs/specs/ios-task-model.md`).
public struct ModelOption: Codable, Equatable, Hashable, Sendable, Identifiable {
    /// What `task.create` sends back as `model`.
    public var id: String
    public var label: String
    public var note: String?
    /// The reasoning efforts this model runs with; absent = this model has no effort row.
    public var efforts: [String]?
    /// The effort the model runs with when none is chosen.
    public var defaultEffort: String?
    public var fastSupported: Bool?
    /// Cursor only, while the Mac controls Max mode: `true` = this model cannot run without Max,
    /// `false` = it can, absent = the Mac cannot tell. Never read absent as "no".
    public var maxRequired: Bool?

    public init(
        id: String, label: String, note: String? = nil, efforts: [String]? = nil, defaultEffort: String? = nil,
        fastSupported: Bool? = nil, maxRequired: Bool? = nil
    ) {
        self.id = id
        self.label = label
        self.note = note
        self.efforts = efforts
        self.defaultEffort = defaultEffort
        self.fastSupported = fastSupported
        self.maxRequired = maxRequired
    }
}

/// What "Default" stands for: the model an Agent uses when `task.create` names none. Only shown.
public struct DefaultModel: Codable, Equatable, Hashable, Sendable {
    public var label: String?
    /// The efforts that model runs with; absent = "Default" has no effort row.
    public var efforts: [String]?
    public var defaultEffort: String?
    public var fastSupported: Bool?
    /// Same meaning as `ModelOption.maxRequired`, for the model "Default" stands for.
    public var maxRequired: Bool?

    public init(
        label: String? = nil, efforts: [String]? = nil, defaultEffort: String? = nil, fastSupported: Bool? = nil,
        maxRequired: Bool? = nil
    ) {
        self.label = label
        self.efforts = efforts
        self.defaultEffort = defaultEffort
        self.fastSupported = fastSupported
        self.maxRequired = maxRequired
    }
}

public struct AgentOption: Codable, Equatable, Hashable, Sendable {
    public var kind: String
    public var label: String
    public var ready: Bool
    public var subtitle: String
    public var permissionSelectable: Bool
    public var reason: String?
    /// The models the phone may pick besides "Default"; absent when the Mac knows none (or is older).
    public var models: [ModelOption]?
    public var defaultModel: DefaultModel?
    public var speedControl: Bool?
    /// Cursor only: the Mac controls Max mode for tasks (`docs/specs/cursor-max-control.md`). Absent
    /// = it does not (a new-plan account, the "follow Cursor" policy, or an older Mac): the form shows
    /// nothing about Max.
    public var maxControl: Bool?
    /// A task started now on this Agent can carry a mark (`TaskCreate.mark`): it would run in a terminal, the only
    /// route whose session the Mac can find again. Absent = the form shows no mark row (another route, or an older Mac).
    public var markPreset: Bool?

    public init(
        kind: String, label: String, ready: Bool, subtitle: String, permissionSelectable: Bool, reason: String? = nil,
        models: [ModelOption]? = nil, defaultModel: DefaultModel? = nil, speedControl: Bool? = nil, maxControl: Bool? = nil,
        markPreset: Bool? = nil
    ) {
        self.kind = kind
        self.label = label
        self.ready = ready
        self.subtitle = subtitle
        self.permissionSelectable = permissionSelectable
        self.reason = reason
        self.models = models
        self.defaultModel = defaultModel
        self.speedControl = speedControl
        self.maxControl = maxControl
        self.markPreset = markPreset
    }

    /// A model entry that does not decode is skipped instead of failing the whole `task.options`:
    /// a glitch in the list must not take the form down, the rest of it still works.
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        kind = try c.decode(String.self, forKey: .kind)
        label = try c.decode(String.self, forKey: .label)
        ready = try c.decode(Bool.self, forKey: .ready)
        subtitle = try c.decode(String.self, forKey: .subtitle)
        permissionSelectable = try c.decode(Bool.self, forKey: .permissionSelectable)
        reason = try c.decodeIfPresent(String.self, forKey: .reason)
        models = try? c.decodeIfPresent([Lossy<ModelOption>].self, forKey: .models)?.compactMap(\.value)
        speedControl = try? c.decodeIfPresent(Bool.self, forKey: .speedControl)
        maxControl = try? c.decodeIfPresent(Bool.self, forKey: .maxControl)
        markPreset = try? c.decodeIfPresent(Bool.self, forKey: .markPreset)
        defaultModel = try? c.decodeIfPresent(DefaultModel.self, forKey: .defaultModel)
    }
}

/// Decodes to `nil` instead of throwing, so that one bad element leaves the rest of an array alone.
private struct Lossy<Value: Decodable>: Decodable {
    let value: Value?

    init(from decoder: Decoder) throws {
        value = try? decoder.singleValueContainer().decode(Value.self)
    }
}

public struct TaskOptions: WireMessage {
    public static let type = "task.options"
    public var reqId: String?
    public var attachmentsSupported: Bool?
    public var enabled: Bool
    public var blocked: String?
    /// `ask`, `agentDefault` or `yolo`.
    public var permissionMode: String
    public var workspaces: [WorkspaceOption]
    public var agents: [AgentOption]

    public init(enabled: Bool, blocked: String? = nil, permissionMode: String, workspaces: [WorkspaceOption], agents: [AgentOption], attachmentsSupported: Bool? = nil, reqId: String? = nil) {
        self.reqId = reqId
        self.attachmentsSupported = attachmentsSupported
        self.enabled = enabled
        self.blocked = blocked
        self.permissionMode = permissionMode
        self.workspaces = workspaces
        self.agents = agents
    }
}

public struct TaskTodosGet: WireMessage {
    public static let type = "task.todos.get"
    public var workspaceId: String

    public init(workspaceId: String) { self.workspaceId = workspaceId }
}

public struct TodoOption: Codable, Equatable, Hashable, Sendable, Identifiable {
    public var id: String
    public var text: String
    /// Retired ⚡ flag: current Macs always send `false`. Kept so an older Mac's options still decode.
    public var auto: Bool
    public var attachments: UInt64

    public init(id: String, text: String, auto: Bool = false, attachments: UInt64 = 0) {
        self.id = id
        self.text = text
        self.auto = auto
        self.attachments = attachments
    }
}

public struct TaskTodos: WireMessage {
    public static let type = "task.todos"
    public var workspaceId: String
    public var todos: [TodoOption]
    public var overflow: UInt64
}

public enum SkillScope: String, Codable, Equatable, Hashable, Sendable {
    case project, user, plugin, builtin
}

public enum SkillDeliveryMode: String, Codable, Equatable, Hashable, Sendable {
    case nativeMulti, firstNativeRestGuided, guidedAll
}

public struct SkillOption: Codable, Equatable, Hashable, Sendable, Identifiable {
    public var id: String { name }
    public var name: String
    public var displayName: String?
    public var description: String?
    public var scope: SkillScope

    public init(name: String, displayName: String? = nil, description: String? = nil, scope: SkillScope) {
        self.name = name
        self.displayName = displayName
        self.description = description
        self.scope = scope
    }
}

public struct TaskSkillsGet: WireMessage {
    public static let type = "task.skills.get"
    public var reqId: String
    public var workspaceId: String
    public var agentKind: String
    public var forceReload: Bool?

    public init(reqId: String, workspaceId: String, agentKind: String, forceReload: Bool? = nil) {
        self.reqId = reqId
        self.workspaceId = workspaceId
        self.agentKind = agentKind
        self.forceReload = forceReload
    }
}

public struct TaskSkills: WireMessage {
    public static let type = "task.skills"
    public var reqId: String
    public var workspaceId: String
    public var agentKind: String
    /// `ok`, `workspaceExpired` or `failed`.
    public var status: String
    public var deliveryMode: SkillDeliveryMode
    public var truncated: Bool?
    public var skills: [SkillOption]

    public init(
        reqId: String, workspaceId: String, agentKind: String, status: String,
        deliveryMode: SkillDeliveryMode, truncated: Bool? = nil, skills: [SkillOption]
    ) {
        self.reqId = reqId
        self.workspaceId = workspaceId
        self.agentKind = agentKind
        self.status = status
        self.deliveryMode = deliveryMode
        self.truncated = truncated
        self.skills = skills
    }
}

public enum TaskSpeed: String, Codable, Equatable, Hashable, Sendable {
    case standard, fast
}

public struct TaskCreate: WireMessage {
    public static let type = "task.create"
    public var clientMsgId: String
    public var workspaceId: String
    public var agentKind: String
    /// `default` or `yolo`.
    public var permission: String
    public var todoId: String?
    public var text: String
    /// A model id from `task.options`; absent = the Agent's own default.
    public var model: String?
    /// An effort offered for that model (or for "Default"); absent = the Agent's own.
    public var effort: String?
    public var speed: TaskSpeed?
    /// Cursor only: the task may run in Max mode. Absent = it may not (an older phone never sends it,
    /// and the Mac then keeps Max off).
    public var allowMax: Bool?
    public var files: [String]?
    /// The mark the task's session wears from its first report (`docs/specs/session-marks.md` D16). Only offered for an
    /// Agent whose option says `markPreset`; the Mac checks it and arms it with the launch. Absent = none.
    public var mark: MarkView?
    @OmitEmpty private var skillNames: [String] = []
    public var skills: [String]? {
        get { skillNames.isEmpty ? nil : skillNames }
        set { skillNames = newValue ?? [] }
    }

    private enum CodingKeys: String, CodingKey {
        case clientMsgId, workspaceId, agentKind, permission, todoId, text, model, effort, speed, allowMax, files, mark
        case skillNames = "skills"
    }

    public init(
        clientMsgId: String, workspaceId: String, agentKind: String, permission: String, todoId: String? = nil,
        model: String? = nil, effort: String? = nil, speed: TaskSpeed? = nil, allowMax: Bool? = nil,
        files: [String]? = nil, skills: [String]? = nil, mark: MarkView? = nil, text: String
    ) {
        self.clientMsgId = clientMsgId
        self.workspaceId = workspaceId
        self.agentKind = agentKind
        self.permission = permission
        self.todoId = todoId
        self.text = text
        self.model = model
        self.effort = effort
        self.speed = speed
        self.allowMax = allowMax
        self.files = files
        self.skills = skills
        self.mark = mark
    }
}

public struct TaskStatus: WireMessage {
    public static let type = "task.status"
    public var clientMsgId: String
    /// `accepted`, `launching`, `launched`, `watching`, `unmatched` or `failed`.
    public var stage: String
    public var reason: String?
    public var agentKey: String?
    /// The Mac's resolved route (`desktop` or `terminal`), absent before selection and on older Macs.
    public var launchTarget: String?
}

public struct SlotTake: WireMessage {
    public static let type = "slot.take"
    public var clientMsgId: String

    public init(clientMsgId: String) { self.clientMsgId = clientMsgId }
}

public struct SlotState: WireMessage {
    public static let type = "slot.state"
    public var rev: UInt64
    public var active: Bool
    public var autoActivation: Bool
}

// MARK: away mode (docs/specs/special-replies.md)

/// The global away switch as the Mac reports it.
public struct AwayGlobal: Codable, Equatable, Hashable, Sendable {
    /// Unix milliseconds the switch went on.
    public var sinceMs: Int64
    public var note: String?
    /// Automatic replies handed out since it went on.
    public var replies: Int

    public init(sinceMs: Int64, note: String? = nil, replies: Int = 0) {
        self.sinceMs = sinceMs
        self.note = note
        self.replies = replies
    }
}

/// One Agent session that was set on its own. `sessionId` is the Agent's own id, the one in its `agentKey`.
public struct AwaySession: Codable, Equatable, Hashable, Sendable {
    public var sessionId: String
    /// `away`, `mute` or `normal`.
    public var mode: String
    public var sinceMs: Int64
    public var note: String?
    public var replies: Int

    public init(sessionId: String, mode: String, sinceMs: Int64, note: String? = nil, replies: Int = 0) {
        self.sessionId = sessionId
        self.mode = mode
        self.sinceMs = sinceMs
        self.note = note
        self.replies = replies
    }
}

/// The Mac's away state: sent after `hello`, on every change and on `resync` of the `away` stream.
public struct AwayState: WireMessage {
    /// Absent on computers that only understand away mode.
    public var muteAll: Bool?
    public var pausedSinceMs: Int64?
    public static let type = "away.state"
    public var rev: UInt64
    public var global: AwayGlobal?
    public var sessions: [AwaySession]
    /// Questions that reached the user as escalations and still wait for an answer.
    public var escalatedWaiting: Int

    public init(rev: UInt64, global: AwayGlobal? = nil, sessions: [AwaySession] = [], escalatedWaiting: Int = 0,
                muteAll: Bool? = nil, pausedSinceMs: Int64? = nil) {
        self.muteAll = muteAll
        self.pausedSinceMs = pausedSinceMs
        self.rev = rev
        self.global = global
        self.sessions = sessions
        self.escalatedWaiting = escalatedWaiting
    }
}

/// Turn the global away switch on (with an optional note for the Agents) or off.
public struct AwaySet: WireMessage {
    public var muteAll: Bool?
    public static let type = "away.set"
    public var clientMsgId: String
    public var on: Bool
    public var note: String?

    public init(clientMsgId: String, on: Bool, note: String? = nil, muteAll: Bool? = nil) {
        self.muteAll = muteAll
        self.clientMsgId = clientMsgId
        self.on = on
        self.note = note
    }
}

/// What the user chose for one Agent session.
public enum AwaySessionSetting: String, Codable, Equatable, Hashable, Sendable, CaseIterable {
    /// No setting of its own: the session follows the global one.
    case follow
    case away
    case mute
    case normal
}

/// Set or clear what one Agent session does on its own.
public struct AwaySessionSet: WireMessage {
    public static let type = "away.session.set"
    public var clientMsgId: String
    public var sessionId: String
    public var setting: String
    public var note: String?

    public init(clientMsgId: String, sessionId: String, setting: AwaySessionSetting, note: String? = nil) {
        self.clientMsgId = clientMsgId
        self.sessionId = sessionId
        self.setting = setting.rawValue
        self.note = note
    }
}

// MARK: session marks (docs/specs/session-marks.md)

/// A mark as the Mac that owns the session validated it; the phone draws what it is sent.
public struct MarkView: Codable, Equatable, Hashable, Sendable {
    /// One text character, or `i:<name>` for one of the built-in icons.
    public var glyph: String
    /// One of the colour ids of the vocabulary (`MarkColorID`).
    public var color: String
    /// Left out of the wire when empty.
    @OmitEmptyString public var label: String

    public init(glyph: String, color: String, label: String = "") {
        self.glyph = glyph
        self.color = color
        self.label = label
    }
}

/// One row of the marks table: the mark and the session it is on.
public struct MarkEntry: Codable, Equatable, Hashable, Sendable {
    /// `{kind}:{sessionId}`: the same string as `AgentView.key` and `RequestView.agentKey`.
    public var key: String
    public var glyph: String
    public var color: String
    @OmitEmptyString public var label: String
    /// Unix milliseconds: when the Mac wrote the mark.
    public var updatedAtMs: UInt64

    public init(key: String, glyph: String, color: String, label: String = "", updatedAtMs: UInt64) {
        self.key = key
        self.glyph = glyph
        self.color = color
        self.label = label
        self.updatedAtMs = updatedAtMs
    }

    public var mark: MarkView { MarkView(glyph: glyph, color: color, label: label) }
}

/// The marks on the sessions of the Mac that are still in use (the sessions its Agent list shows plus the marks written in the
/// last 15 days, at most 1000), in the order of their keys. Sent after `hello`, on every change and on `resync` of the
/// `marks` stream, to a phone that said `Hello.sessionMarks`; compressed when the phone said it opens compressed lists. It is
/// the whole table each time, so the phone has nothing to merge and a mark taken off, or one that has aged out of the Mac's
/// table, disappears with the next state.
public struct MarksState: WireMessage {
    public static let type = "marks.state"
    public var rev: UInt64
    public var marks: [MarkEntry]

    public init(rev: UInt64, marks: [MarkEntry] = []) {
        self.rev = rev
        self.marks = marks
    }
}

/// What one `session.edit` changes.
public enum SessionEditOp: String, Codable, Equatable, Hashable, Sendable {
    /// Put a mark on the session, or take it off.
    case setMark
    /// Give the session the title the person typed (it is pinned: the Agent's own naming stops).
    case setTitle
}

/// The person changes the mark or the title of a session of the Mac, the way the Mac's own editor does. The Mac validates it,
/// applies it and answers with `session.edit.result`.
public struct SessionEdit: WireMessage {
    public static let type = "session.edit"
    public var clientMsgId: String
    /// `{kind}:{sessionId}`.
    public var agentKey: String
    public var op: SessionEditOp
    /// `setMark`: the mark to put on the session; left out to take the mark off.
    public var mark: MarkView?
    /// `setTitle`: the title the person typed.
    public var title: String?

    public init(clientMsgId: String, agentKey: String, op: SessionEditOp, mark: MarkView? = nil, title: String? = nil) {
        self.clientMsgId = clientMsgId
        self.agentKey = agentKey
        self.op = op
        self.mark = mark
        self.title = title
    }
}

/// Where a title went, as the Mac's own editor lists it.
public struct SessionTitleLayer: Codable, Equatable, Hashable, Sendable {
    /// `askhuman`, `terminal` or `native`.
    public var id: String
    /// `done`, `queued`, `skipped` or `failed`.
    public var state: String
    /// Why, in English, for a tooltip or a log.
    public var detail: String
    /// `native` only: when the Agent shows a title written to it (`live`, `later` or `none`).
    public var level: String?

    public init(id: String, state: String, detail: String, level: String? = nil) {
        self.id = id
        self.state = state
        self.detail = detail
        self.level = level
    }
}

/// The title as the Mac stored it (cleaned) and how far each layer got.
public struct SessionTitleView: Codable, Equatable, Hashable, Sendable {
    public var title: String
    public var layers: [SessionTitleLayer]

    public init(title: String, layers: [SessionTitleLayer] = []) {
        self.title = title
        self.layers = layers
    }
}

/// What became of a `session.edit`.
public struct SessionEditResult: WireMessage {
    public static let type = "session.edit.result"
    public var clientMsgId: String
    public var agentKey: String
    public var op: SessionEditOp
    public var ok: Bool
    /// Why it was refused, in plain English.
    public var error: String?
    /// `setMark`: the mark as stored; left out when it was taken off.
    public var mark: MarkView?
    /// `setTitle`: the title as stored and where it went.
    public var title: SessionTitleView?

    public init(
        clientMsgId: String, agentKey: String, op: SessionEditOp, ok: Bool, error: String? = nil,
        mark: MarkView? = nil, title: SessionTitleView? = nil
    ) {
        self.clientMsgId = clientMsgId
        self.agentKey = agentKey
        self.op = op
        self.ok = ok
        self.error = error
        self.mark = mark
        self.title = title
    }
}

// MARK: todos (docs/specs/ios-todos.md §5)

public struct TodoProjectsGet: WireMessage {
    public static let type = "todo.projects.get"
    public init() {}
}

/// One project of the Mac's todo view. The phone never sees a path: `id` is a hash of the project key
/// and `hint` tells same-named projects apart.
public struct TodoProjectRow: Codable, Equatable, Hashable, Sendable, Identifiable {
    public var id: String
    public var name: String
    public var hint: String?
    /// Normalized git remote of a synced project, e.g. `github.com/acme/app`.
    public var repo: String?
    public var pending: UInt64
    public var history: UInt64
    /// `local` (sync is off), `synced`, `cloudOnly` or `localOnly`.
    public var scope: String
    /// `withTodos`, `recent`, `synced`, `empty` or `localOnly`.
    public var section: String
    /// `working` or `idle`: an Agent is live in the project.
    public var agent: String?
    /// Names of the Macs that have a directory for a synced project.
    @OmitEmpty public var macs: [String]

    public init(
        id: String, name: String, hint: String? = nil, repo: String? = nil, pending: UInt64 = 0, history: UInt64 = 0,
        scope: String = "local", section: String = "withTodos", agent: String? = nil, macs: [String] = []
    ) {
        self.id = id
        self.name = name
        self.hint = hint
        self.repo = repo
        self.pending = pending
        self.history = history
        self.scope = scope
        self.section = section
        self.agent = agent
        self.macs = macs
    }
}

public struct TodoSyncDevice: Codable, Equatable, Hashable, Sendable {
    public var name: String
    public var lastSyncMs: UInt64
    public var thisMac: Bool

    public init(name: String, lastSyncMs: UInt64, thisMac: Bool) {
        self.name = name
        self.lastSyncMs = lastSyncMs
        self.thisMac = thisMac
    }
}

/// Facts about iCloud todo sync on the Mac; the phone derives its status line from them.
public struct TodoSyncInfo: Codable, Equatable, Hashable, Sendable {
    public var syncing: Bool
    /// `accountChanged`, `zoneMissing`, `notSignedIn` or `quota`.
    public var paused: String?
    /// `running`, `notRunning`, `incompatible` or `unsupported`.
    public var helper: String
    public var unsynced: UInt64
    public var lastPullMs: UInt64
    public var lastPushMs: UInt64
    public var devices: [TodoSyncDevice]

    public init(
        syncing: Bool = false, paused: String? = nil, helper: String = "running", unsynced: UInt64 = 0, lastPullMs: UInt64 = 0,
        lastPushMs: UInt64 = 0, devices: [TodoSyncDevice] = []
    ) {
        self.syncing = syncing
        self.paused = paused
        self.helper = helper
        self.unsynced = unsynced
        self.lastPullMs = lastPullMs
        self.lastPushMs = lastPushMs
        self.devices = devices
    }
}

public struct TodoProjects: WireMessage {
    public static let type = "todo.projects"
    public var rev: UInt64
    /// `local`, or `icloud` when this Mac syncs its todos.
    public var mode: String
    public var sync: TodoSyncInfo?
    public var projects: [TodoProjectRow]
    /// More projects existed than the wire carries.
    @OmitFalse public var truncated: Bool

    public init(rev: UInt64, mode: String, sync: TodoSyncInfo? = nil, projects: [TodoProjectRow], truncated: Bool = false) {
        self.rev = rev
        self.mode = mode
        self.sync = sync
        self.projects = projects
        self.truncated = truncated
    }
}

public struct TodoListGet: WireMessage {
    public static let type = "todo.list.get"
    public var id: String

    public init(id: String) { self.id = id }
}

/// "N attachments, on that Mac": attachments never sync, only this hint does.
public struct TodoAttachmentHint: Codable, Equatable, Hashable, Sendable {
    public var n: UInt64
    public var dev: String

    public init(n: UInt64, dev: String) {
        self.n = n
        self.dev = dev
    }
}

public struct TodoItem: Codable, Equatable, Hashable, Sendable, Identifiable {
    public var id: String
    public var text: String
    public var createdAtMs: UInt64
    public var agent: String?
    /// Retired ⚡ flag: current Macs never set it. Kept so a list from an older Mac still decodes.
    @OmitFalse public var auto: Bool
    /// Attachments the answering Mac holds for the todo (the phone only shows the count).
    @OmitZero public var att: UInt64
    /// Name of the Mac that created the todo, when it is not the one answering.
    public var by: String?
    public var attOn: TodoAttachmentHint?
    /// The Agent family working on the todo (`Cursor`), while its claim has not run out (docs/specs/todo-collaboration.md
    /// D3). Older Macs never send it.
    public var claimedBy: String?
    /// Marked as a reminder for the person: no Agent claims or completes it.
    @OmitFalse public var reminderOnly: Bool
    /// A question on its thread waits for the person's answer (D17).
    @OmitFalse public var waiting: Bool
    /// How many entries its thread has; the entries come with `todo.get`.
    @OmitZero public var thread: UInt64

    public init(
        id: String, text: String, createdAtMs: UInt64 = 0, agent: String? = nil, auto: Bool = false, att: UInt64 = 0,
        by: String? = nil, attOn: TodoAttachmentHint? = nil, claimedBy: String? = nil, reminderOnly: Bool = false,
        waiting: Bool = false, thread: UInt64 = 0
    ) {
        self.id = id
        self.text = text
        self.createdAtMs = createdAtMs
        self.agent = agent
        self.auto = auto
        self.att = att
        self.by = by
        self.attOn = attOn
        self.claimedBy = claimedBy
        self.reminderOnly = reminderOnly
        self.waiting = waiting
        self.thread = thread
    }
}

public struct TodoDoneItem: Codable, Equatable, Hashable, Sendable, Identifiable {
    public var id: String
    public var text: String
    public var createdAtMs: UInt64
    public var doneAtMs: UInt64
    public var agent: String?
    @OmitZero public var att: UInt64
    /// Name of the Mac that finished the todo, when it is not the one answering.
    public var doneOn: String?
    /// The Agent family that finished the todo, when one did (docs/specs/todo-collaboration.md D6).
    public var doneBy: String?
    /// How many entries its thread had; the entries come with `todo.get`.
    @OmitZero public var thread: UInt64

    public init(
        id: String, text: String, createdAtMs: UInt64 = 0, doneAtMs: UInt64 = 0, agent: String? = nil, att: UInt64 = 0,
        doneOn: String? = nil, doneBy: String? = nil, thread: UInt64 = 0
    ) {
        self.id = id
        self.text = text
        self.createdAtMs = createdAtMs
        self.doneAtMs = doneAtMs
        self.agent = agent
        self.att = att
        self.doneOn = doneOn
        self.doneBy = doneBy
        self.thread = thread
    }
}

/// The todos of one project (`todo.list`). Also carried inside `todo.ack`.
public struct ProjectTodos: WireMessage {
    public static let type = "todo.list"
    public var id: String
    /// The project id still names a project of the Mac (everything below is empty when not).
    public var found: Bool
    public var rev: UInt64
    public var name: String
    /// Retired ⚡ flag: current Macs always send `false`. Kept so a list from an older Mac still decodes.
    public var canAuto: Bool
    /// Newest last, like the queue.
    public var pending: [TodoItem]
    public var pendingTotal: UInt64
    /// Newest first.
    public var history: [TodoDoneItem]
    public var historyTotal: UInt64

    public init(
        id: String, found: Bool = true, rev: UInt64 = 0, name: String, canAuto: Bool = true, pending: [TodoItem] = [],
        pendingTotal: UInt64? = nil, history: [TodoDoneItem] = [], historyTotal: UInt64? = nil
    ) {
        self.id = id
        self.found = found
        self.rev = rev
        self.name = name
        self.canAuto = canAuto
        self.pending = pending
        self.pendingTotal = pendingTotal ?? UInt64(pending.count)
        self.history = history
        self.historyTotal = historyTotal ?? UInt64(history.count)
    }
}

/// A todo write (`todo.op`).
public struct TodoOperation: WireMessage {
    public static let type = "todo.op"
    public var clientMsgId: String
    /// Project id.
    public var id: String
    /// `add`, `edit`, `complete`, `restore`, `remove`, `reorder`, `note` (write on the thread), `release` (take the claim
    /// away from an Agent) or `remind` (turn "remind me only" on or off); `auto` is retired: current Macs refuse it.
    public var op: String
    public var todoId: String?
    public var text: String?
    /// Retired ⚡ flag: never sent by this app, ignored by current Macs.
    public var auto: Bool?
    /// The pending ids in their new order (`reorder`).
    public var order: [String]?
    /// Whether "remind me only" is to be on (`remind`).
    public var on: Bool?

    public init(
        clientMsgId: String, id: String, op: String, todoId: String? = nil, text: String? = nil, auto: Bool? = nil,
        order: [String]? = nil, on: Bool? = nil
    ) {
        self.clientMsgId = clientMsgId
        self.id = id
        self.op = op
        self.todoId = todoId
        self.text = text
        self.auto = auto
        self.order = order
        self.on = on
    }
}

public struct TodoAck: WireMessage {
    public static let type = "todo.ack"
    public var clientMsgId: String
    /// `ok`, `notFound`, `rejected` or `failed`.
    public var status: String
    public var reason: String?
    /// The id of the todo `add` created.
    public var todoId: String?
    /// The project as it is after the write (also after a refusal, so the phone catches up).
    public var list: ProjectTodos?

    public init(clientMsgId: String, status: String, reason: String? = nil, todoId: String? = nil, list: ProjectTodos? = nil) {
        self.clientMsgId = clientMsgId
        self.status = status
        self.reason = reason
        self.todoId = todoId
        self.list = list
    }
}

/// Asks for one todo by its id alone: what a link in a message names (docs/specs/todo-collaboration.md 6.3). The phone
/// does not know which project it sits under.
public struct TodoGet: WireMessage {
    public static let type = "todo.get"
    public var todoId: String

    public init(todoId: String) { self.todoId = todoId }
}

/// A file written on a thread: the name and size only; the bytes stay on the Mac.
public struct TodoThreadFile: Codable, Equatable, Hashable, Sendable {
    public var name: String
    public var size: UInt64

    public init(name: String, size: UInt64) {
        self.name = name
        self.size = size
    }
}

public struct TodoThreadOption: Codable, Equatable, Hashable, Sendable {
    public var text: String
    @OmitFalse public var recommended: Bool

    public init(text: String, recommended: Bool = false) {
        self.text = text
        self.recommended = recommended
    }
}

/// The answer to a question on a thread.
public struct TodoThreadAnswer: Codable, Equatable, Hashable, Sendable {
    public var atMs: UInt64
    /// The person answered, on whichever surface. Otherwise `by` names the Agent family.
    @OmitFalse public var human: Bool
    public var by: String?
    @OmitEmpty public var selected: [String]
    public var text: String?

    public init(atMs: UInt64, human: Bool = false, by: String? = nil, selected: [String] = [], text: String? = nil) {
        self.atMs = atMs
        self.human = human
        self.by = by
        self.selected = selected
        self.text = text
    }
}

/// One entry of a todo's thread (docs/specs/todo-collaboration.md D4-D6). Entries of a kind the Mac does not know are
/// left out; an entry of a kind this app does not know is skipped.
public struct TodoThreadEntry: Codable, Equatable, Hashable, Sendable, Identifiable {
    public var id: String
    public var atMs: UInt64
    /// The person wrote it. Otherwise `by` names the Agent family.
    @OmitFalse public var human: Bool
    public var by: String?
    /// `note` or `question`.
    public var kind: String
    /// The note, or the question.
    public var text: String
    @OmitEmpty public var files: [TodoThreadFile]
    @OmitEmpty public var options: [TodoThreadOption]
    public var answer: TodoThreadAnswer?

    public init(
        id: String, atMs: UInt64, human: Bool = false, by: String? = nil, kind: String, text: String,
        files: [TodoThreadFile] = [], options: [TodoThreadOption] = [], answer: TodoThreadAnswer? = nil
    ) {
        self.id = id
        self.atMs = atMs
        self.human = human
        self.by = by
        self.kind = kind
        self.text = text
        self.files = files
        self.options = options
        self.answer = answer
    }
}

/// The project a todo sits under, as `todo.list.get` names it.
public struct TodoDetailProject: Codable, Equatable, Hashable, Sendable {
    public var id: String
    public var name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

/// One todo with its thread, in answer to `todo.get`. A todo that is not on the Mac (removed, or not synced there yet)
/// comes back with `found: false`.
public struct TodoDetail: WireMessage {
    public static let type = "todo.detail"
    public var todoId: String
    public var found: Bool
    public var rev: UInt64
    /// `pending`, `claimed`, `waiting`, `done` or `gone`: the words of `RefView.state`.
    public var state: String
    public var project: TodoDetailProject?
    public var text: String
    public var createdAtMs: UInt64
    public var agent: String?
    /// Attachments the Mac holds for the todo (the phone only shows the count).
    @OmitZero public var att: UInt64
    public var claimedBy: String?
    /// Until when the claim holds, in Unix milliseconds; 0 without a claim.
    @OmitZero public var claimUntilMs: UInt64
    @OmitFalse public var reminderOnly: Bool
    /// When it was finished, in Unix milliseconds; 0 while it is pending.
    @OmitZero public var doneAtMs: UInt64
    public var doneBy: String?
    /// Oldest first. When the thread is too long for one message the oldest entries are left out.
    public var thread: [TodoThreadEntry]
    /// How many entries the thread has in all.
    public var threadTotal: UInt64

    public init(
        todoId: String, found: Bool = true, rev: UInt64 = 0, state: String, project: TodoDetailProject? = nil,
        text: String, createdAtMs: UInt64 = 0, agent: String? = nil, att: UInt64 = 0, claimedBy: String? = nil,
        claimUntilMs: UInt64 = 0, reminderOnly: Bool = false, doneAtMs: UInt64 = 0, doneBy: String? = nil,
        thread: [TodoThreadEntry] = [], threadTotal: UInt64? = nil
    ) {
        self.todoId = todoId
        self.found = found
        self.rev = rev
        self.state = state
        self.project = project
        self.text = text
        self.createdAtMs = createdAtMs
        self.agent = agent
        self.att = att
        self.claimedBy = claimedBy
        self.claimUntilMs = claimUntilMs
        self.reminderOnly = reminderOnly
        self.doneAtMs = doneAtMs
        self.doneBy = doneBy
        self.thread = thread
        self.threadTotal = threadTotal ?? UInt64(thread.count)
    }
}

public struct TodoWatch: WireMessage {
    public static let type = "todo.watch"
    public var on: Bool

    public init(on: Bool) { self.on = on }
}

public struct TodoChanged: WireMessage {
    public static let type = "todo.changed"
    public var rev: UInt64

    public init(rev: UInt64) { self.rev = rev }
}

// MARK: session history (docs/specs/ios-session-history.md §5)

/// Asks for the exchanges of one Agent session that are older than a cursor, newest first.
public struct SessionHistoryGet: WireMessage {
    public static let type = "history.session.get"
    /// The phone's own number for this call, handed back in the answer. Not the id of an AskHuman request.
    public var reqId: String
    /// `{kind}:{sessionId}`: what `AgentView.key` and `RequestView.agentKey` carry.
    public var agentKey: String
    /// The cursor: only exchanges whose `(at, id)` is below `(beforeMs, beforeId)` come back; without a `beforeId`
    /// that is the ones with `at < beforeMs`.
    public var beforeMs: Int64
    public var beforeId: String?
    /// How many the phone would like; the Mac keeps it within `1...Wire.sessionHistoryPageMax`.
    public var limit: Int
    /// The phone wants the pictures of the exchanges (`SessionExchange.pictures`). Only asked when the Mac announced
    /// `Caps.historyPictures`; without it the page is what it always was.
    @OmitFalse public var pictures: Bool
    /// The phone wants `SessionExchange.inlineAssets` resolved for each exchange.
    @OmitFalse public var inlineAssets: Bool
    /// The phone opens the links to todos: the exchanges keep them and carry `SessionExchange.refs`. Only asked when the
    /// Mac announced `Caps.messageRefs`.
    @OmitFalse public var refs: Bool
    /// The phone opens inline agent session links: exchanges keep them and carry `kind == "agent"` entries in
    /// `SessionExchange.refs`. Only asked when the Mac announced `Caps.agentRefs`.
    @OmitFalse public var agentRefs: Bool

    public init(
        reqId: String, agentKey: String, beforeMs: Int64, beforeId: String? = nil, limit: Int,
        pictures: Bool = false, inlineAssets: Bool = false, refs: Bool = false, agentRefs: Bool = false
    ) {
        self.reqId = reqId
        self.agentKey = agentKey
        self.beforeMs = beforeMs
        self.beforeId = beforeId
        self.limit = limit
        self.pictures = pictures
        self.inlineAssets = inlineAssets
        self.refs = refs
        self.agentRefs = agentRefs
    }
}

/// One question of a past exchange and what was answered to it.
public struct SessionQuestion: Codable, Equatable, Hashable, Sendable {
    public var text: String
    /// The options that were chosen, as text; empty when none was or the answer is words only.
    @OmitEmpty public var selected: [String]
    /// What was written to the question.
    public var input: String?
    /// How many images and files went with the answer (never their names or paths).
    @OmitZero public var images: UInt64
    @OmitZero public var files: UInt64
    /// The images of the answer the phone can look at, at most `Wire.historyPicturesMax`, in the order they were
    /// attached (`images` still counts them all). Only with `SessionHistoryGet.pictures` and `HistoryExchangeGet`.
    @OmitEmpty public var pictures: [AssetRef]

    public init(
        text: String, selected: [String] = [], input: String? = nil, images: UInt64 = 0, files: UInt64 = 0,
        pictures: [AssetRef] = []
    ) {
        self.text = text
        self.selected = selected
        self.input = input
        self.images = images
        self.files = files
        self.pictures = pictures
    }
}

/// A reply to a note in the Mac's session history.
public struct SessionNoteReply: Codable, Equatable, Hashable, Sendable {
    public enum Delivery: RawRepresentable, Codable, Equatable, Hashable, Sendable {
        case interject, wake, unknown(String)

        public init(rawValue: String) {
            switch rawValue {
            case "interject": self = .interject
            case "wake": self = .wake
            default: self = .unknown(rawValue)
            }
        }

        public var rawValue: String {
            switch self {
            case .interject: return "interject"
            case .wake: return "wake"
            case .unknown(let value): return value
            }
        }
    }

    public var delivery: Delivery
    public var text: String
    @OmitZero public var attachments: UInt64
    @OmitZero public var notes: UInt64

    public init(delivery: Delivery, text: String, attachments: UInt64 = 0, notes: UInt64 = 0) {
        self.delivery = delivery
        self.text = text
        self.attachments = attachments
        self.notes = notes
    }
}

/// One clipped text annotation entry for iOS session history replay (never contains Mac disk paths).
public struct SessionTextAnnotation: Codable, Equatable, Hashable, Sendable {
    public var quote: String
    public var note: String
    public var location: String?

    public init(quote: String, note: String, location: String? = nil) {
        self.quote = quote
        self.note = note
        self.location = location
    }
}

/// Path-free projection of an attachment or image annotation group for iOS session history replay.
public struct SessionAttachmentAnnotation: Codable, Equatable, Hashable, Sendable {
    public var kind: String
    public var name: String
    public var pictureId: String?
    public var blockIndex: Int?
    public var viewport: HtmlViewport?
    @OmitEmpty public var entries: [SessionTextAnnotation]
    @OmitEmpty public var marks: [ImageMark]
    @OmitEmpty public var htmlEntries: [HtmlAnnotationEntry]

    public init(
        kind: String, name: String, pictureId: String? = nil, blockIndex: Int? = nil,
        viewport: HtmlViewport? = nil, entries: [SessionTextAnnotation] = [],
        marks: [ImageMark] = [], htmlEntries: [HtmlAnnotationEntry] = []
    ) {
        self.kind = kind
        self.name = name
        self.pictureId = pictureId
        self.blockIndex = blockIndex
        self.viewport = viewport
        self.entries = entries
        self.marks = marks
        self.htmlEntries = htmlEntries
    }
}

/// One entry of the Mac's history: an ask and how it was answered. Its `id` is the request's id.
public struct SessionExchange: Codable, Equatable, Hashable, Sendable, Identifiable {
    public var id: String
    /// Unix milliseconds the answer was recorded.
    public var at: Int64
    /// Unix milliseconds the Agent originally asked the request; nil on legacy entries.
    public var askedAt: Int64?
    /// Where it was answered: `popup`, `dingding`, `feishu`, `telegram`, `slack`, `ios`, or `away` / `mute` for the
    /// automatic replies. Passed on as the Mac knows it, so an unknown one is shown as a plain name.
    public var channel: String
    /// The message and the questions are Markdown.
    @OmitFalse public var markdown: Bool
    public var message: String
    /// Files that went with the message (a count: no names, no paths).
    @OmitZero public var attachments: UInt64
    /// The images among those files the phone can look at, at most `Wire.historyPicturesMax`, in the order they were
    /// attached (`attachments` still counts every file). Only with `SessionHistoryGet.pictures` and
    /// `HistoryExchangeGet`.
    @OmitEmpty public var pictures: [AssetRef]
    public var qs: [SessionQuestion]
    /// Notes written on passages of the message (a count).
    @OmitZero public var notes: UInt64
    /// Path-free attachment and image annotations for read-only history replay.
    @OmitEmpty public var attachmentAnnotations: [SessionAttachmentAnnotation]
    @OmitFalse public var isNote: Bool
    @OmitFalse public var awayReport: Bool
    public var noteReply: SessionNoteReply?
    /// Local Markdown links and inline images resolved on the originating Mac.
    @OmitEmpty public var inlineAssets: [InlineAssetRef]
    /// The todos the texts link to (`SessionHistoryGet.refs`), as they stand now.
    @OmitEmpty public var refs: [RefView]

    private enum CodingKeys: String, CodingKey {
        case id, at, askedAt, channel, markdown, message, attachments, pictures, qs, notes, attachmentAnnotations, awayReport, noteReply, inlineAssets, refs
        case isNote = "async"
    }

    public init(
        id: String, at: Int64, askedAt: Int64? = nil, channel: String, markdown: Bool = false, message: String, attachments: UInt64 = 0,
        pictures: [AssetRef] = [], qs: [SessionQuestion], notes: UInt64 = 0,
        attachmentAnnotations: [SessionAttachmentAnnotation] = [],
        isNote: Bool = false, awayReport: Bool = false, noteReply: SessionNoteReply? = nil,
        inlineAssets: [InlineAssetRef] = [], refs: [RefView] = []
    ) {
        self.id = id
        self.at = at
        self.askedAt = askedAt
        self.channel = channel
        self.markdown = markdown
        self.message = message
        self.attachments = attachments
        self.pictures = pictures
        self.qs = qs
        self.notes = notes
        self.attachmentAnnotations = attachmentAnnotations
        self.isNote = isNote
        self.awayReport = awayReport
        self.noteReply = noteReply
        self.inlineAssets = inlineAssets
        self.refs = refs
    }
}

/// One title a session had (docs/specs/session-title-sync.md §7.5): what it was called, from when, and who called it
/// so.
public struct SessionTitleChange: Codable, Equatable, Hashable, Sendable {
    /// When the title took effect, in milliseconds since the epoch; it held until the next change.
    public var t: Int64
    public var title: String
    /// Who gave it: `agent`, `manual`, `auto` or `backfill`. Text, so a source a newer Mac adds still reads.
    public var src: String

    public init(t: Int64, title: String, src: String) {
        self.t = t
        self.title = title
        self.src = src
    }
}

extension SessionTitleChange {
    /// What the phone keeps of a Mac's list, whatever the Mac sent: oldest first, the latest `Wire.sessionTitleHistoryMax`
    /// at most, each title on one line and cut after `Wire.sessionTitleMaxChars` characters with a `…` (the way the Mac
    /// words the title of a request), and none that is empty or the same as the one before it.
    public static func clean(_ changes: [SessionTitleChange]) -> [SessionTitleChange] {
        var kept: [SessionTitleChange] = []
        let ordered = changes.enumerated().sorted { ($0.element.t, $0.offset) < ($1.element.t, $1.offset) }.map(\.element)
        for change in ordered {
            var title = change.title.split(whereSeparator: \.isWhitespace).joined(separator: " ")
            if title.count > Wire.sessionTitleMaxChars {
                title = String(title.prefix(Wire.sessionTitleMaxChars)).trimmingCharacters(in: .whitespaces) + "…"
            }
            guard !title.isEmpty, title != kept.last?.title else { continue }
            kept.append(SessionTitleChange(t: change.t, title: title, src: change.src))
        }
        return Array(kept.suffix(Wire.sessionTitleHistoryMax))
    }
}

/// A page of a session's earlier exchanges, newest first, in answer to `history.session.get`.
public struct SessionHistory: WireMessage {
    public static let type = "history.session"
    public var reqId: String
    public var agentKey: String
    public var items: [SessionExchange]
    /// There are exchanges older than the last of `items`.
    public var more: Bool
    /// The titles the session has had, oldest first, when it has had more than one: the same on every page, and on
    /// a page with no exchanges, which is how the phone asks for the titles alone (a cursor of 1 ms). A Mac that
    /// predates it leaves it out.
    @OmitEmpty public var titleHistory: [SessionTitleChange]

    public init(
        reqId: String, agentKey: String, items: [SessionExchange] = [], more: Bool = false,
        titleHistory: [SessionTitleChange] = []
    ) {
        self.reqId = reqId
        self.agentKey = agentKey
        self.items = items
        self.more = more
        self.titleHistory = titleHistory
    }
}

/// Asks for one exchange of the history by its id, the id of the request it answered (docs/specs/
/// ios-history-pictures.md HP9): the History tab's detail page uses it to show the pictures of a record.
public struct HistoryExchangeGet: WireMessage {
    public static let type = "history.exchange.get"
    /// The phone's own number for this call, handed back in the answer (like `SessionHistoryGet.reqId`).
    public var reqId: String
    public var id: String
    /// The phone wants `SessionExchange.inlineAssets` resolved for this exchange.
    @OmitFalse public var inlineAssets: Bool
    /// The phone opens the links to todos: the exchange keeps them and carries `SessionExchange.refs`.
    @OmitFalse public var refs: Bool
    /// The phone opens inline agent session links: the exchange keeps them and carries `kind == "agent"` entries in
    /// `SessionExchange.refs`.
    @OmitFalse public var agentRefs: Bool

    public init(reqId: String, id: String, inlineAssets: Bool = false, refs: Bool = false, agentRefs: Bool = false) {
        self.reqId = reqId
        self.id = id
        self.inlineAssets = inlineAssets
        self.refs = refs
        self.agentRefs = agentRefs
    }
}

/// The exchange asked for, pictures included, in answer to `history.exchange.get`.
public struct HistoryExchange: WireMessage {
    public static let type = "history.exchange"
    public var reqId: String
    public var id: String
    /// `nil` when the Mac has no such record (it keeps the last few hundred) or its history is switched off. Not an
    /// error.
    public var item: SessionExchange?

    public init(reqId: String, id: String, item: SessionExchange? = nil) {
        self.reqId = reqId
        self.id = id
        self.item = item
    }
}

// MARK: assets and uploads

public struct AssetLinkGet: WireMessage {
    public static let type = "asset.link.get"
    public let reqId: String
    public let assetId: String
    public let refKey: String
    @OmitFalse public var image: Bool
    public init(reqId: String, assetId: String, refKey: String, image: Bool = false) {
        self.image = image
        self.reqId = reqId
        self.assetId = assetId
        self.refKey = refKey
    }
}

public struct AssetLink: WireMessage {
    public static let type = "asset.link"
    public let reqId: String
    public let asset: AssetRef?
    public let reason: String?
    public init(reqId: String, asset: AssetRef? = nil, reason: String? = nil) {
        self.reqId = reqId
        self.asset = asset
        self.reason = reason
    }
}

public struct AssetGet: WireMessage {
    public static let type = "asset.get"
    public var assetId: String
    public var from: UInt64
    public var count: UInt64
    /// `preview` asks for the downscaled preview of an image (docs/specs/ios-attachment-traffic.md §5.4); nothing asks
    /// for the file itself. Only sent to a Mac that declares `Caps.assetPreview`, for an asset with `AssetRef.preview`.
    public var variant: String?

    public init(assetId: String, from: UInt64, count: UInt64, variant: String? = nil) {
        self.assetId = assetId
        self.from = from
        self.count = count
        self.variant = variant
    }
}

public struct AssetChunk: WireMessage {
    public static let type = "asset.chunk"
    public var assetId: String
    public var index: UInt64
    /// Number of chunks of the whole file.
    public var total: UInt64
    /// Size of the whole file in bytes.
    public var size: UInt64
    /// SHA-256 (hex) of the whole file, present on the first chunk only.
    public var sha256: String?
    /// What these chunks are: `preview`, or `original` for a file the Mac sent as it is although the phone asked for a
    /// preview. Present only when the `asset.get` had a `variant`; a chunk without one belongs to the file itself.
    /// `index`, `total`, `size` and `sha256` describe the bytes that are sent, preview or file
    /// (docs/specs/ios-attachment-traffic.md §5.4).
    public var variant: String?
    /// base64url chunk data. A blob frame carries the bytes after its header instead, so its header has no `data` and
    /// it reads as empty. The message itself always has the key, an empty file's one chunk included, as older peers
    /// require it.
    @DefaultEmptyString public var data: String
}

public struct AssetError: WireMessage {
    public static let type = "asset.error"
    public var assetId: String
    /// A missing, oversized or unreadable asset, or an HTML range that changed after the manifest.
    public var reason: String
}

public struct UploadScope: Codable, Equatable, Hashable, Sendable {
    public var requestId: String?
    public var agentKey: String?
    public var taskId: String?

    public init(requestId: String? = nil, agentKey: String? = nil, taskId: String? = nil) {
        self.requestId = requestId
        self.agentKey = agentKey
        self.taskId = taskId
    }
}

public struct UploadBegin: WireMessage {
    public static let type = "upload.begin"
    public var uploadId: String
    public var name: String
    public var mime: String
    public var size: UInt64
    public var chunks: UInt64
    public var sha256: String
    public var scope: UploadScope

    public init(uploadId: String, name: String, mime: String, size: UInt64, chunks: UInt64, sha256: String, scope: UploadScope) {
        self.uploadId = uploadId
        self.name = name
        self.mime = mime
        self.size = size
        self.chunks = chunks
        self.sha256 = sha256
        self.scope = scope
    }
}

public struct UploadChunk: WireMessage {
    public static let type = "upload.chunk"
    public var uploadId: String
    public var index: UInt64
    /// base64url chunk data. A blob frame carries the bytes after its header instead, so its header has no `data` and
    /// it reads as empty (`Plain(blobHeader:nowMs:)` builds such a header). The message itself always has the key, as
    /// older peers require it.
    @DefaultEmptyString public var data: String

    public init(uploadId: String, index: UInt64, data: String) {
        self.uploadId = uploadId
        self.index = index
        self.data = data
    }
}

public struct UploadAck: WireMessage {
    public static let type = "upload.ack"
    public var uploadId: String
    public var nextIndex: UInt64
    /// `ok`, `complete` or `error`.
    public var status: String
    public var reason: String?
}

public struct UploadCancel: WireMessage {
    public static let type = "upload.cancel"
    public var uploadId: String

    public init(uploadId: String) { self.uploadId = uploadId }
}

// MARK: registry

/// Every message type of the catalog, for the cross-language fixtures and strict validation.
public enum MessageRegistry {
    public static let all: [any WireMessage.Type] = [
        PairRequest.self, PairPending.self, PairReject.self, PairAccept.self, PairDone.self,
        Hello.self, HelloAck.self, ErrorBody.self, Resync.self, Ping.self, Pong.self, MacInfo.self,
        Unpair.self, Unpaired.self, PushRegister.self, PushState.self,
        PushDeliver.self, PushAck.self, PushUnregister.self, PushProbe.self, PushProbeAck.self,
        InboxSnapshot.self,
        RequestNew.self, RequestGet.self, RequestFull.self, RequestAck.self, RequestSeen.self,
        RequestResolved.self, AnswerSubmit.self, AnswerAck.self, NoteAckBatch.self, NoteAckBatchAck.self,
        ConfirmDecide.self, ConfirmAck.self,
        AgentsSnapshot.self, AgentsDelta.self, FollowSet.self, FollowState.self, FollowEvent.self,
        WatchOpen.self, WatchClose.self, WatchFrame.self, WatchClosed.self, InterjectSend.self,
        InterjectAck.self, InterjectClear.self, InterjectQuery.self, InterjectState.self,
        InterjectConsumed.self, TaskOptionsGet.self, TaskOptions.self, TaskTodosGet.self,
        TaskTodos.self, TaskSkillsGet.self, TaskSkills.self, TaskCreate.self, TaskStatus.self, SlotTake.self, SlotState.self,
        AwayState.self, AwaySet.self, AwaySessionSet.self, MarksState.self, SessionEdit.self, SessionEditResult.self,
        TodoProjectsGet.self, TodoProjects.self, TodoListGet.self, ProjectTodos.self, TodoOperation.self,
        TodoAck.self, TodoGet.self, TodoDetail.self, TodoWatch.self, TodoChanged.self, SessionHistoryGet.self, SessionHistory.self,
        HistoryExchangeGet.self, HistoryExchange.self, AssetLinkGet.self, AssetLink.self,
        HtmlGet.self, HtmlChunk.self,
        DirectRequest.self, DirectOffer.self, PreviewStart.self, PreviewReady.self, PreviewData.self, PreviewEnd.self,
        AssetGet.self, AssetChunk.self, AssetError.self, UploadBegin.self, UploadChunk.self,
        UploadAck.self, UploadCancel.self,
    ]

    /// Strictly decodes `body` as the message type `type` and encodes it back; `nil` for an
    /// unknown type.
    public static func normalize(type: String, body: JSONValue) -> Result<JSONValue, Error>? {
        guard let model = all.first(where: { $0.type == type }) else { return nil }
        return Result {
            func roundTrip<M: WireMessage>(_: M.Type) throws -> JSONValue {
                try AHJSON.tree(try AHJSON.value(M.self, from: body))
            }
            return try roundTrip(model)
        }
    }
}

import Foundation
import AHProtocol

// What the UI shows about Agents, live watching and new tasks (plan §4.4 – §4.7).

// MARK: agents

/// One Agent session of one Mac as the phone lists it.
public struct AgentItem: Identifiable, Sendable, Equatable {
    /// `macId|agentKey`.
    public var id: String
    public var macId: String
    public var macName: String
    public var view: AgentView

    public init(macId: String, macName: String, view: AgentView) {
        self.id = Self.key(macId, view.key)
        self.macId = macId
        self.macName = macName
        self.view = view
    }

    public static func key(_ macId: String, _ agentKey: String) -> String { macId + "|" + agentKey }

    /// The Mac id and Agent key an `id` was made of.
    public static func split(_ id: String) -> (macId: String, agentKey: String)? {
        guard let bar = id.firstIndex(of: "|") else { return nil }
        return (String(id[..<bar]), String(id[id.index(after: bar)...]))
    }

    public var agentKey: String { view.key }
    public var isWorking: Bool { view.state == "working" || isWaitingOnBackgroundWork }
    public var isEnded: Bool { view.state == "ended" }
    public var isWaitingChildren: Bool { !isEnded && view.state != "waiting" && view.quiescence == "waitingChildren" }
    public var isParkedOnBackground: Bool { !isEnded && view.state != "waiting" && view.quiescence == "parkedOnBackground" }
    public var isWaitingOnBackgroundWork: Bool { isWaitingChildren || isParkedOnBackground }

    public var effectiveBucket: String {
        switch view.state {
        case "ended", "waiting", "working": view.state
        default: isWaitingOnBackgroundWork ? "working" : "idle"
        }
    }

    /// The last result is worth showing now: nothing is running or waiting on a question that would replace it.
    public var showsLastResult: Bool { !isWorking && view.state != "waiting" }

    /// The last turn failed or stopped before its work was done. The Agents tab only reports it (a
    /// red or orange result) and offers no action: what to do about it is asked in the inbox.
    public var lastTurnFellShort: Bool {
        view.lastTurnResult.map { ["failed", "incomplete"].contains($0.outcome) } ?? view.lastTurnFailed
    }

    /// Refusal code displayed in the disabled composer bar; maps ended sessions reporting
    /// `"idleUnsupported"` to `"ended"` without altering the wire protocol.
    public var unavailableInterjectReason: String {
        if isEnded && view.canInterject.reason == "idleUnsupported" {
            return "ended"
        }
        return view.canInterject.reason ?? (isEnded ? "ended" : "notWorking")
    }
}

// MARK: watching

public struct WatchStep: Sendable, Equatable {
    /// `run`, `read`, `write` or `other`.
    public var kind: String
    /// Name of the tool when `kind` is `other`.
    public var name: String?
    public var object: String?
    /// `running`, `done` or `failed`.
    public var state: String

    public init(kind: String, name: String? = nil, object: String? = nil, state: String) {
        self.kind = kind
        self.name = name
        self.object = object
        self.state = state
    }
}

public struct WatchTodo: Sendable, Equatable {
    public var content: String
    /// `inProgress`, `completed` or `pending`.
    public var state: String

    public init(content: String, state: String) {
        self.content = content
        self.state = state
    }
}

/// What a lean frame says of the latest text, instead of the text: the one the phone was sent before, by its kind and
/// revision (`Hello.leanWatch`). The engine puts the text it holds back before anything else sees the frame.
public struct WatchLatestReference: Sendable, Equatable {
    public var kind: String
    public var revision: String

    public init(kind: String, revision: String) {
        self.kind = kind
        self.revision = revision
    }
}

/// The content of one `watch.frame`, decoded leniently: a missing field is an empty one.
public struct WatchFrameData: Sendable, Equatable {
    /// `working`, `idle`, `waiting` or `ended`.
    public var phase: String
    public var title: String?
    public var project: String?
    /// The latest words of the Agent (Markdown).
    public var text: String?
    public var latestText: WatchLatestText?
    /// Set instead of `latestText` by a lean frame whose latest text is the one the phone holds already.
    public var latestReference: WatchLatestReference?
    /// A present null means the Mac is buffering its first paragraph, not a legacy Mac.
    public var supportsLatestText: Bool
    public var steps: [WatchStep]
    public var stepsOmitted: Int
    public var todos: [WatchTodo]
    public var activeElapsedSecs: UInt64?
    /// Unix seconds of the last activity.
    public var at: Int64?
    /// The model the session runs with and its reasoning effort, when the Mac knows them.
    public var model: String?
    public var reasoning: String?
    public var speed: TaskSpeed?

    public init(
        phase: String, title: String? = nil, project: String? = nil, text: String? = nil, steps: [WatchStep] = [],
        stepsOmitted: Int = 0, todos: [WatchTodo] = [], activeElapsedSecs: UInt64? = nil, at: Int64? = nil,
        model: String? = nil, reasoning: String? = nil, speed: TaskSpeed? = nil, latestText: WatchLatestText? = nil,
        supportsLatestText: Bool = false, latestReference: WatchLatestReference? = nil
    ) {
        self.phase = phase
        self.title = title
        self.project = project
        self.text = text
        self.latestText = latestText
        self.latestReference = latestReference
        self.supportsLatestText = supportsLatestText || latestText != nil || latestReference != nil
        self.steps = steps
        self.stepsOmitted = stepsOmitted
        self.todos = todos
        self.activeElapsedSecs = activeElapsedSecs
        self.at = at
        self.model = model
        self.reasoning = reasoning
        self.speed = speed
    }

    /// `nil` when the value is not a frame object.
    public init?(json: JSONValue) {
        guard case .object = json else { return nil }
        func string(_ key: String) -> String? {
            guard let value = json[key]?.stringValue, !value.isEmpty else { return nil }
            return value
        }
        let steps = (json["steps"]?.arrayValue ?? []).map { step in
            WatchStep(
                kind: step["kind"]?.stringValue ?? "other", name: step["name"]?.stringValue,
                object: step["object"]?.stringValue, state: step["state"]?.stringValue ?? "done"
            )
        }
        let todos = (json["todos"]?.arrayValue ?? []).compactMap { todo -> WatchTodo? in
            guard let content = todo["content"]?.stringValue else { return nil }
            return WatchTodo(content: content, state: todo["state"]?.stringValue ?? "pending")
        }
        self.init(
            phase: json["phase"]?.stringValue ?? "working", title: string("title"), project: string("project"),
            text: string("text"), steps: steps, stepsOmitted: Int(json["stepsOmitted"]?.intValue ?? 0), todos: todos,
            activeElapsedSecs: json["activeElapsedSecs"]?.intValue.map { UInt64(max(0, $0)) }, at: json["at"]?.intValue,
            model: string("model"), reasoning: string("reasoning"), speed: string("speed").flatMap(TaskSpeed.init(rawValue:)),
            latestText: json["latestText"].flatMap(WatchLatestText.init(json:)), supportsLatestText: json["latestText"] != nil,
            latestReference: Self.latestReference(in: json["latestText"])
        )
    }
}

extension WatchFrameData {
    /// `{"same": true, "kind", "revision"}`: the words of an earlier frame again.
    static func latestReference(in json: JSONValue?) -> WatchLatestReference? {
        guard let json, json["same"]?.boolValue == true, let kind = json["kind"]?.stringValue,
              let revision = json["revision"]?.stringValue else { return nil }
        return WatchLatestReference(kind: kind, revision: revision)
    }
}

/// A live watch of one Agent session: the latest frame, or why the stream ended.
public struct WatchState: Sendable, Equatable {
    public var macId: String
    public var agentKey: String
    public var seq: UInt64
    public var frame: WatchFrameData?
    /// The latest text the Mac sent in full, which a lean frame's reference is to (it outlives the frames that have no text).
    var latestHeld: WatchLatestText?
    /// Why the Mac stopped sending frames: `ended`, `limit` or `notFound`.
    public var closed: String?
    public var receivedAt: Date

    public init(macId: String, agentKey: String, seq: UInt64 = 0, frame: WatchFrameData? = nil, closed: String? = nil, receivedAt: Date) {
        self.macId = macId
        self.agentKey = agentKey
        self.seq = seq
        self.frame = frame
        self.closed = closed
        self.receivedAt = receivedAt
    }
}

// MARK: interjections

/// What the Mac did with a message sent to an Agent.
public struct InterjectOutcome: Sendable, Equatable {
    /// `queued` (the Agent reads it at its next step) or `delivered`.
    public var status: String
    /// Messages still waiting for the Agent, including this one when queued.
    public var pending: Int

    public var notificationRegistered: Bool?

    public init(status: String, pending: Int, notificationRegistered: Bool? = nil) {
        self.status = status
        self.pending = pending
        self.notificationRegistered = notificationRegistered
    }
}

/// The messages waiting for an Agent.
public struct InterjectInfo: Sendable, Equatable {
    public var pending: Int
    /// Their full text, when asked for.
    public var text: String?
    public var editable: Int? = nil
    public var revision: UInt64? = nil
    public var recalled: Int? = nil

    public init(pending: Int, text: String?, editable: Int? = nil, revision: UInt64? = nil, recalled: Int? = nil) {
        self.editable = editable
        self.revision = revision
        self.recalled = recalled
        self.pending = pending
        self.text = text
    }
}

// MARK: new tasks

public enum TaskOptionsState: Sendable, Equatable {
    case loading
    case ready(TaskOptions)
    case failed(String)
}

public struct TaskSkillsKey: Hashable, Sendable {
    public let macId: String
    public let workspaceId: String
    public let agentKind: String

    public init(macId: String, workspaceId: String, agentKind: String) {
        self.macId = macId
        self.workspaceId = workspaceId
        self.agentKind = agentKind
    }
}

public enum TaskSkillsState: Equatable, Sendable {
    case loading
    case ready(TaskSkills)
    case failed(String)
}

/// A desktop route names a different destination for each Agent family.
public enum TaskLaunchLocation: Equatable, Sendable {
    case terminal, codexDesktop, cursorAgents, antigravityApp, connectedHarness

    public init?(target: String, agentKind: String) {
        switch (target, agentKind) {
        case ("terminal", _): self = .terminal
        case ("desktop", "codex"): self = .codexDesktop
        case ("desktop", "cursor"): self = .cursorAgents
        case ("desktop", "antigravity"): self = .antigravityApp
        case ("desktop", "dsh"): self = .connectedHarness
        default: return nil
        }
    }
}

/// A task created from the phone, from the moment it was sent until its Agent shows up.
public struct TaskProgress: Identifiable, Sendable, Equatable {
    /// The client message id.
    public var id: String
    public var macId: String
    /// What the user chose, for display (workspace name).
    public var workspace: String
    public var agentLabel: String
    public var launchLocation: TaskLaunchLocation?
    public var text: String
    /// `sending`, `accepted`, `launching`, `launched`, `watching`, `unmatched` or `failed`.
    public var stage: String
    public var reason: String?
    public var agentKey: String?
    public var createdAt: Date
    /// The model the user picked (its display name; `nil` = "Default") and the effort (its id; `nil` = "Default").
    public var modelLabel: String?
    public var effort: String?
    public var speed: TaskSpeed?
    public var attachmentNames: [String]
    public var skills: [String]

    public init(
        id: String, macId: String, workspace: String, agentLabel: String, text: String, stage: String, reason: String? = nil,
        agentKey: String? = nil, createdAt: Date, modelLabel: String? = nil, effort: String? = nil, speed: TaskSpeed? = nil,
        attachmentNames: [String] = [], skills: [String] = []
    ) {
        self.id = id
        self.macId = macId
        self.workspace = workspace
        self.agentLabel = agentLabel
        self.text = text
        self.stage = stage
        self.reason = reason
        self.agentKey = agentKey
        self.createdAt = createdAt
        self.modelLabel = modelLabel
        self.effort = effort
        self.speed = speed
        self.attachmentNames = attachmentNames
        self.skills = skills
    }

    /// The user picked a model or an effort (rather than leaving both to the Agent).
    public var hasModelPick: Bool { modelLabel != nil || effort != nil }

    /// Nothing more will change: the Agent was found (followed or not), or the task is lost.
    public var isFinal: Bool {
        switch stage {
        case "watching", "unmatched", "failed": return true
        case "launched": return agentKey != nil
        default: return false
        }
    }

    /// The outcome is unknown (the connection dropped) and sending the task again is safe.
    public var canRetry: Bool { stage == "lost" || stage == "failed" && reason == "connection" }

    /// The Agent session this task became, once it showed up.
    public var foundAgent: Bool { agentKey != nil && (stage == "watching" || stage == "launched") }

    /// Something is still going on (a spinner is right).
    public var isActive: Bool { !isFinal && stage != "lost" }
}

/// What the user entered in the new task form.
public struct TaskDraft: Sendable, Equatable {
    public var workspaceId: String
    public var workspaceName: String
    public var agentKind: String
    public var agentLabel: String
    /// `default` or `yolo`.
    public var permission: String
    public var todoId: String?
    public var text: String
    /// The model id and effort the user picked; `nil` = "Default", which sends nothing.
    public var model: String?
    public var effort: String?
    public var speed: TaskSpeed?
    /// Cursor only: the task may run in Max mode. Off unless the user turned it on for this task.
    public var allowMax: Bool
    public var files: [UploadSource]
    public var skills: [String]
    /// The display name of the picked model (the progress page shows it).
    public var modelLabel: String?
    /// The mark the task's session wears from its first report; only an Agent that offers `markPreset` takes one.
    public var mark: MarkView?

    public init(
        workspaceId: String, workspaceName: String, agentKind: String, agentLabel: String, permission: String, todoId: String? = nil,
        model: String? = nil, effort: String? = nil, modelLabel: String? = nil, speed: TaskSpeed? = nil, allowMax: Bool = false,
        files: [UploadSource] = [], skills: [String] = [], mark: MarkView? = nil, text: String
    ) {
        self.workspaceId = workspaceId
        self.workspaceName = workspaceName
        self.agentKind = agentKind
        self.agentLabel = agentLabel
        self.permission = permission
        self.todoId = todoId
        self.text = text
        self.model = model
        self.effort = effort
        self.speed = speed
        self.allowMax = allowMax
        self.files = files
        self.skills = skills
        self.modelLabel = modelLabel
        self.mark = mark
    }
}

extension EngineState {
    public static func todosKey(macId: String, workspaceId: String) -> String { macId + "|" + workspaceId }

    /// The TODOs a Mac offered for a workspace; `nil` until they arrived.
    public func todos(macId: String, workspaceId: String) -> [TodoOption]? {
        taskTodos[Self.todosKey(macId: macId, workspaceId: workspaceId)]
    }

    public func agent(macId: String, agentKey: String) -> AgentItem? {
        agents.first { $0.macId == macId && $0.agentKey == agentKey }
    }
}

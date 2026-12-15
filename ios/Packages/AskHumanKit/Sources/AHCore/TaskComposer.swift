import Foundation
import Observation
import AHProtocol
import AHStore

/// How the user lets a new task act when the Mac asks every time.
public enum PermissionChoice: String, Sendable {
    /// The Agent asks before it acts.
    case standard = "default"
    /// The Agent skips its permission prompts.
    case yolo
}

public enum SkillChipState: Equatable, Sendable {
    case checking, available, unavailable
}

/// The reasoning efforts the form offers for the model chosen so far.
public struct EffortChoices: Equatable, Sendable {
    /// The levels, in the order the Mac gave them.
    public var levels: [String]
    /// The level "Default" stands for, when the Mac says (always one of `levels`).
    public var defaultLevel: String?

    public init(levels: [String], defaultLevel: String? = nil) {
        self.levels = levels
        self.defaultLevel = defaultLevel.flatMap { levels.contains($0) ? $0 : nil }
    }
}

/// The new task form: which Mac, workspace and Agent, how it may act, and what it should do.
@MainActor
@Observable
public final class TaskComposer {
    /// The longest task text the Mac accepts.
    public static let maxChars = 3000

    public var macId: String
    public var workspaceId: String?
    public var agentKind: String?
    /// What the user chose when the Mac lets the phone choose: nothing is preselected.
    public var permissionChoice: PermissionChoice?
    /// The model the user picked (`nil` = "Default"). Read it through `model(in:)`, which checks it is
    /// still offered. Submitted choices are remembered per Agent across all Macs on this phone.
    public private(set) var modelId: String?
    /// The reasoning effort the user picked (`nil` = "Default"); read it through `effort(in:)`.
    public var effortId: String? {
        get { pickedEffortId }
        set {
            pickedEffortId = newValue
            preserveUnavailablePreference = false
        }
    }
    private var pickedEffortId: String?
    @ObservationIgnored private var restoredAgentKind: String?
    @ObservationIgnored private var preserveUnavailablePreference = false
    public var todoId: String?
    /// An opt-in for this form only. Never persisted with model and effort preferences.
    public private(set) var fastMode = false
    public private(set) var fastWasReset = false
    /// Cursor only, and likewise an opt-in for this form: on the old request-based plan Max mode is
    /// billed at API rates, so it starts off for every task and is never remembered.
    public private(set) var allowMax = false
    /// The mark the task's session will wear, as the mark page holds it (`docs/specs/session-marks.md` D16). Like the Max
    /// switch it belongs to this form only: the next task starts without one. Read it through `mark(in:)`.
    public var markInput: MarkDraft?
    public var text = ""
    public private(set) var attachments: [DraftAttachment] = []
    public private(set) var selectedSkills: [String] = []
    public var isSending = false
    public var uploadProgress: Double?
    private var attachmentPreparations: Set<UUID> = []
    public var isPreparingAttachments: Bool { !attachmentPreparations.isEmpty }
    public var hasContent: Bool { !trimmedText.isEmpty || !attachments.isEmpty || !selectedSkills.isEmpty }
    public var canAttachMore: Bool { attachments.count < Wire.maxReplyAttachments }
    @ObservationIgnored private let directory: URL

    public init(macId: String) {
        self.macId = macId
        directory = FileManager.default.temporaryDirectory.appendingPathComponent("ah-task", isDirectory: true)
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
    }

    deinit { try? FileManager.default.removeItem(at: directory) }

    public func setAttachmentPreparation(_ id: UUID, active: Bool) {
        if active { attachmentPreparations.insert(id) } else { attachmentPreparations.remove(id) }
    }

    /// What the attachment menu is doing (photos loading, a video compressing). It belongs to the form, not to the
    /// row of the form that shows it: the list grows with every file added, and a row that scrolls out of sight must
    /// not stop the files that are still on their way.
    public let attachmentPreparation = AttachmentPreparationState()

    /// The form is closed: whatever was still being prepared for it stops.
    public func discard() {
        attachmentPreparation.cancel()
    }

    @discardableResult
    public func addAttachment(name: String, mime: String, data: Data, isImage: Bool) throws -> DraftAttachment {
        guard data.count <= Wire.maxAssetBytes else { throw BackendError.tooLarge }
        guard canAttachMore else { throw BackendError.invalid("At most \(Wire.maxReplyAttachments) attachments per task.") }
        let id = Bytes.newId()
        let safe = String(name.map { $0.isLetter || $0.isNumber || $0 == "." || $0 == "-" || $0 == "_" ? $0 : "_" }.prefix(80))
        let localName = id + "-" + safe
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try data.write(to: directory.appendingPathComponent(localName), options: .atomic)
        let name = AttachmentNames.unique(name, among: attachments.map(\.name))
        let file = DraftAttachment(id: id, name: name, mime: mime, size: data.count, isImage: isImage, localName: localName)
        attachments.append(file)
        return file
    }

    public func url(of file: DraftAttachment) -> URL { directory.appendingPathComponent(file.localName) }

    public func removeAttachment(id: String) {
        guard let index = attachments.firstIndex(where: { $0.id == id }) else { return }
        let removed = attachments.remove(at: index)
        try? FileManager.default.removeItem(at: url(of: removed))
    }

    public func sources() throws -> [UploadSource] {
        try attachments.map { UploadSource(name: $0.name, mime: $0.mime, data: try Data(contentsOf: url(of: $0)), isImage: $0.isImage) }
    }

    // MARK: skills

    public func addSkill(_ name: String) {
        guard selectedSkills.count < Wire.maxTaskSkills, !selectedSkills.contains(name) else { return }
        selectedSkills.append(name)
    }

    public func removeSkill(_ name: String) {
        selectedSkills.removeAll { $0 == name }
    }

    public func toggleSkill(_ name: String) {
        if selectedSkills.contains(name) {
            removeSkill(name)
        } else {
            addSkill(name)
        }
    }

    public func clearSkills() {
        selectedSkills.removeAll()
    }

    public func skillState(for name: String, skillsSupported: Bool, catalogState: TaskSkillsState?) -> SkillChipState {
        guard skillsSupported else { return .unavailable }
        guard case .ready(let catalog) = catalogState, catalog.status == "ok" else { return .checking }
        return catalog.skills.contains { $0.name == name } ? .available : .unavailable
    }

    public func hasUnavailableSkills(skillsSupported: Bool, catalogState: TaskSkillsState?) -> Bool {
        selectedSkills.contains { skillState(for: $0, skillsSupported: skillsSupported, catalogState: catalogState) == .unavailable }
    }

    public func deliveryMode(in catalogState: TaskSkillsState?) -> SkillDeliveryMode? {
        guard case .ready(let catalog) = catalogState, catalog.status == "ok" else { return nil }
        return catalog.deliveryMode
    }

    // MARK: choices

    /// Picks what the form starts with once a Mac's choices are known: the workspace and Agent used
    /// last time when they are still offered, else the first sensible ones. Restore this phone's model
    /// and effort preference once per Agent selection; later refreshes only discard stale picks.
    public func applyDefaults(options: TaskOptions, defaults: UserDefaults) {
        if workspaceId == nil || !options.workspaces.contains(where: { $0.id == workspaceId }) {
            let last = defaults.string(forKey: Self.workspaceKey(macId))
            workspaceId = options.workspaces.first { $0.id == last }?.id
                ?? options.workspaces.first(where: \.pinned)?.id
                ?? options.workspaces.first?.id
        }
        if agentKind == nil || !options.agents.contains(where: { $0.kind == agentKind }) {
            let last = defaults.string(forKey: Self.agentKey(macId))
            let kind = options.agents.first { $0.kind == last && $0.ready }?.kind
                ?? options.agents.first(where: \.ready)?.kind
                ?? options.agents.first?.kind
            if let kind { selectAgent(kind) }
        }
        if let agentKind, restoredAgentKind != agentKind {
            modelId = defaults.string(forKey: Self.modelKey(agentKind))
            pickedEffortId = defaults.string(forKey: Self.effortKey(agentKind))
            if agent(in: options)?.permissionSelectable == true {
                permissionChoice = defaults.string(forKey: Self.permissionKey(agentKind))
                    .flatMap(PermissionChoice.init(rawValue:))
            } else {
                permissionChoice = nil
            }
            restoredAgentKind = agentKind
            preserveUnavailablePreference = false
        }
        dropStalePicks(in: options)
    }

    /// Forgets the choices of the previous Mac.
    public func switchMac(to macId: String) {
        guard macId != self.macId else { return }
        self.macId = macId
        fastMode = false
        fastWasReset = false
        allowMax = false
        workspaceId = nil
        agentKind = nil
        todoId = nil
        permissionChoice = nil
        modelId = nil
        pickedEffortId = nil
        markInput = nil
        restoredAgentKind = nil
        preserveUnavailablePreference = false
    }

    /// Picks the Agent. Its saved model preference is restored by the next `applyDefaults` call.
    public func selectAgent(_ kind: String) {
        guard kind != agentKind else { return }
        agentKind = kind
        fastMode = false
        fastWasReset = false
        allowMax = false
        permissionChoice = nil
        modelId = nil
        pickedEffortId = nil
        restoredAgentKind = nil
        preserveUnavailablePreference = false
    }

    /// Picks the model (`nil` = "Default"). The effort stays when the new choice offers it, else it is
    /// "Default" again.
    public func selectModel(_ id: String?, in options: TaskOptions) {
        modelId = id
        restoredAgentKind = agentKind
        preserveUnavailablePreference = false
        dropStalePicks(in: options)
    }

    /// Called when Start is pressed, before the send, so a failed start still remembers the choice.
    public func remember(options: TaskOptions, defaults: UserDefaults) {
        if let workspaceId { defaults.set(workspaceId, forKey: Self.workspaceKey(macId)) }
        if let agentKind { defaults.set(agentKind, forKey: Self.agentKey(macId)) }
        if let agentKind, offersPermissionChoice(in: options), let permissionChoice {
            defaults.set(permissionChoice.rawValue, forKey: Self.permissionKey(agentKind))
        }
        guard let agentKind, offersModelChoice(in: options), !preserveUnavailablePreference,
              modelId == nil || model(in: options) != nil else { return }
        defaults.set(model(in: options)?.id, forKey: Self.modelKey(agentKind))
        defaults.set(effort(in: options), forKey: Self.effortKey(agentKind))
    }

    private static func workspaceKey(_ macId: String) -> String { "ah.task.workspace." + macId }
    private static func agentKey(_ macId: String) -> String { "ah.task.agent." + macId }
    private static func modelKey(_ kind: String) -> String { "ah.task.model." + kind }
    private static func effortKey(_ kind: String) -> String { "ah.task.effort." + kind }
    private static func permissionKey(_ kind: String) -> String { "ah.task.permission." + kind }

    /// A model or an effort the choices no longer offer is forgotten: what the form shows and what it
    /// sends always agree.
    private func dropStalePicks(in options: TaskOptions) {
        if modelId != nil, model(in: options) == nil {
            modelId = nil
            pickedEffortId = nil
            // A different Mac may still offer the saved model. A fallback is not a new preference.
            preserveUnavailablePreference = true
        }
        if effortId != nil, effort(in: options) == nil { pickedEffortId = nil }
        if fastMode, !supportsFast(in: options) {
            fastMode = false
            fastWasReset = true
        }
        // A Mac that stops controlling Max has no such switch to leave on.
        if allowMax, !offersMaxControl(in: options) { allowMax = false }
    }

    // MARK: derived

    public func workspace(in options: TaskOptions) -> WorkspaceOption? {
        options.workspaces.first { $0.id == workspaceId }
    }

    public func agent(in options: TaskOptions) -> AgentOption? {
        options.agents.first { $0.kind == agentKind }
    }

    /// The phone may pick the permission mode only when the Mac asks every time and the Agent has one.
    public func offersPermissionChoice(in options: TaskOptions) -> Bool {
        options.permissionMode == "ask" && agent(in: options)?.permissionSelectable == true
    }

    /// `default` or `yolo`, as the Mac's setting and the choice of the user decide.
    public func permission(in options: TaskOptions) -> String {
        switch options.permissionMode {
        case "yolo": return "yolo"
        case "agentDefault": return "default"
        default: return offersPermissionChoice(in: options) ? (permissionChoice ?? .standard).rawValue : "default"
        }
    }

    // MARK: model and effort

    /// The models of the picked Agent, in the Mac's order; empty when it gave none (an older Mac, or one
    /// that could not list them): then the form has neither a model row nor an effort row.
    public func models(in options: TaskOptions) -> [ModelOption] {
        agent(in: options)?.models ?? []
    }

    public func offersModelChoice(in options: TaskOptions) -> Bool {
        !models(in: options).isEmpty
    }

    public func offersSpeedControl(in options: TaskOptions) -> Bool {
        agentKind == "codex" && agent(in: options)?.speedControl == true
    }

    public func supportsFast(in options: TaskOptions) -> Bool {
        guard offersSpeedControl(in: options) else { return false }
        return model(in: options)?.fastSupported == true
    }

    public func setFastMode(_ enabled: Bool, in options: TaskOptions) {
        fastMode = enabled && supportsFast(in: options)
        fastWasReset = false
    }

    public func speed(in options: TaskOptions) -> TaskSpeed? {
        guard offersSpeedControl(in: options) else { return nil }
        return fastMode && supportsFast(in: options) ? .fast : .standard
    }

    // MARK: mark

    /// The form has a mark row when a task on the picked Agent would run in a terminal, the only route whose session the Mac
    /// can find again to mark it (`AgentOption.markPreset`).
    public func offersMark(in options: TaskOptions) -> Bool {
        agent(in: options)?.markPreset == true
    }

    /// The mark the task goes out with, `nil` when none was made or the Agent cannot carry one.
    public func mark(in options: TaskOptions) -> MarkView? {
        offersMark(in: options) ? markInput?.mark : nil
    }

    /// Whether what the mark page holds is a mark the Mac would take (it says so before the task goes out).
    public func markIsValid(in options: TaskOptions) -> Bool {
        guard offersMark(in: options), let markInput else { return true }
        return markInput.glyphIsValid && markInput.labelIsValid
    }

    // MARK: Max mode (Cursor)

    /// The form shows the Max switch and marks only when the Mac controls Max for Cursor tasks.
    public func offersMaxControl(in options: TaskOptions) -> Bool {
        agentKind == "cursor" && agent(in: options)?.maxControl == true
    }

    public func setAllowMax(_ enabled: Bool, in options: TaskOptions) {
        allowMax = enabled && offersMaxControl(in: options)
    }

    /// Whether what would run (the model picked, else the one "Default" stands for) needs Max:
    /// `true` = needs, `false` = does not, `nil` = the Mac cannot tell, or it does not control Max.
    public func maxRequired(in options: TaskOptions) -> Bool? {
        guard offersMaxControl(in: options) else { return nil }
        if modelId != nil { return model(in: options)?.maxRequired }
        return defaultModel(in: options)?.maxRequired
    }

    /// The Mac would refuse this task: its model needs Max and the task does not allow it.
    public func isBlockedByMax(in options: TaskOptions) -> Bool {
        offersMaxControl(in: options) && !allowMax && maxRequired(in: options) == true
    }

    /// What goes on the wire: only a Cursor task on a Mac that controls Max can carry the permission.
    public func allowsMax(in options: TaskOptions) -> Bool {
        offersMaxControl(in: options) && allowMax
    }

    /// The model picked, or `nil` for "Default".
    public func model(in options: TaskOptions) -> ModelOption? {
        guard let modelId else { return nil }
        return models(in: options).first { $0.id == modelId }
    }

    /// What "Default" stands for on the picked Agent, as far as the Mac told.
    public func defaultModel(in options: TaskOptions) -> DefaultModel? {
        agent(in: options)?.defaultModel
    }

    /// The efforts the form offers, or `nil` while it cannot tell: the picked model names them, or,
    /// with "Default", the model "Default" stands for does.
    public func effortChoices(in options: TaskOptions) -> EffortChoices? {
        guard offersModelChoice(in: options) else { return nil }
        let source: (efforts: [String]?, defaultEffort: String?)
        if let model = model(in: options) {
            source = (model.efforts, model.defaultEffort)
        } else {
            let standing = defaultModel(in: options)
            source = (standing?.efforts, standing?.defaultEffort)
        }
        guard let levels = source.efforts, !levels.isEmpty else { return nil }
        return EffortChoices(levels: levels, defaultLevel: source.defaultEffort)
    }

    /// The effort picked, or `nil` for "Default".
    public func effort(in options: TaskOptions) -> String? {
        guard let effortId, effortChoices(in: options)?.levels.contains(effortId) == true else { return nil }
        return effortId
    }

    public var trimmedText: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
    public var charCount: Int { trimmedText.unicodeScalars.count }
    public var overLimit: Bool { charCount > Self.maxChars }

    public func canSubmit(options: TaskOptions, skillsSupported: Bool = false, skillsState: TaskSkillsState? = nil) -> Bool {
        guard !isSending, !isPreparingAttachments else { return false }
        guard attachments.isEmpty || options.attachmentsSupported == true else { return false }
        guard options.enabled, workspace(in: options) != nil, let agent = agent(in: options), agent.ready else { return false }
        guard !overLimit else { return false }
        guard !isBlockedByMax(in: options) else { return false }
        guard markIsValid(in: options) else { return false }
        guard !hasUnavailableSkills(skillsSupported: skillsSupported, catalogState: skillsState) else { return false }
        if offersPermissionChoice(in: options), permissionChoice == nil { return false }
        return !trimmedText.isEmpty || todoId != nil || !selectedSkills.isEmpty
    }

    /// What to send, or `nil` while the form is incomplete.
    public func draft(options: TaskOptions, skillsSupported: Bool = false, skillsState: TaskSkillsState? = nil) -> TaskDraft? {
        guard canSubmit(options: options, skillsSupported: skillsSupported, skillsState: skillsState),
              let workspace = workspace(in: options), let agent = agent(in: options) else { return nil }
        let model = model(in: options)
        return TaskDraft(
            workspaceId: workspace.id, workspaceName: workspace.label, agentKind: agent.kind, agentLabel: agent.label,
            permission: permission(in: options), todoId: todoId, model: model?.id, effort: effort(in: options),
            modelLabel: model?.label, speed: speed(in: options), allowMax: allowsMax(in: options),
            skills: selectedSkills, mark: mark(in: options), text: trimmedText
        )
    }
}

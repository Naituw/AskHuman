import SwiftUI
import AHCore
import AHProtocol

/// The sheet of the Agents tab: the form of a new task, then how that task is going.
struct NewTaskSheet: View {
    @Environment(AppStore.self) private var store

    var body: some View {
        NavigationStack {
            if let taskId = store.viewingTask {
                TaskProgressScreen(id: taskId)
            } else if let composer = store.taskComposer {
                NewTaskForm(composer: composer)
            }
        }
        .presentationDetents([.large])
        .interactiveDismissDisabled(store.viewingTask == nil && (store.taskComposer.map { $0.hasContent || $0.isSending || $0.isPreparingAttachments } ?? false))
    }
}

private struct NewTaskForm: View {
    let composer: TaskComposer

    @Environment(AppStore.self) private var store
    @Environment(\.launchOptions) private var launch
    @State private var sending = false
    @State private var problem: String?
    @State private var confirmDiscard = false
    @State private var sentTick = 0
    @State private var textFocused = false
    @State private var activeSlashQuery: SlashSuggestion?
    @State private var showSkillPicker = false
    @State private var skillSuggestionReveal = InputRevealTarget()
    @State private var dropHighlight = DropHighlightState()

    private var taskAttachmentLimitMessage: String {
        BackendError.invalid("At most \(Wire.maxReplyAttachments) attachments per task.").userMessage
    }

    private func attachmentIntake(for options: TaskOptions) -> AttachmentIntake {
        AttachmentIntake(
            state: composer.attachmentPreparation,
            remaining: { Wire.maxReplyAttachments - composer.attachments.count },
            isEnabled: { options.attachmentsSupported == true && !sending },
            preparationChanged: { id, active in composer.setAttachmentPreparation(id, active: active) }
        ) { name, mime, data, isImage in
            try composer.addAttachment(name: name, mime: mime, data: data, isImage: isImage)
        }
    }

    private func attachmentBridge(for options: TaskOptions) -> CaretAttachmentBridge {
        CaretAttachmentBridge(
            intake: attachmentIntake(for: options),
            highlight: dropHighlight,
            limitReachedMessage: taskAttachmentLimitMessage
        )
    }

    private struct SlashSuggestion {
        let query: SkillSlashHelper.Query
        let replace: @MainActor (NSRange, String) -> Bool
    }

    var body: some View {
        let state = store.state.taskOptions[composer.macId]
        let canStart = canStart
        Form {
            if store.taskMacs.count > 1 {
                Section {
                    Picker("Target device", selection: Binding(get: { composer.macId }, set: { store.selectTaskMac($0) })) {
                        ForEach(store.taskMacs) { mac in Text(verbatim: mac.name).tag(mac.id) }
                    }
                    .accessibilityIdentifier("task-mac")
                }
            }
            switch state {
            case .ready(let options):
                if options.enabled {
                    fields(options)
                } else {
                    blockedSection(options.blocked)
                }
            case .failed(let reason):
                Section {
                    Label(TaskTexts.blocked(reason), systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.orange)
                    Button("Try again") { store.reloadTaskOptions() }
                }
            case .loading, nil:
                Section {
                    HStack(spacing: 10) {
                        ProgressView()
                        Text("Asking \(macName)…").foregroundStyle(.secondary)
                    }
                }
            }
        }
        .disabled(sending)
        .navigationTitle("New task")
        .navigationBarTitleDisplayMode(.inline)
        .navigationDestination(isPresented: $showSkillPicker) {
            SkillPickerScreen(composer: composer)
        }
        .scrollDismissesKeyboard(.interactively)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                CancelToolbarButton { cancel() }
                    .disabled(sending)
                    .accessibilityIdentifier("task-cancel")
            }
            ToolbarItem(placement: .confirmationAction) {
                if sending {
                    ProgressView()
                } else {
                    ConfirmToolbarButton("Start", systemImage: "arrow.up", emphasized: true) { start() }
                        .disabled(!canStart)
                        .accessibilityIdentifier("task-start")
                }
            }
        }
        .confirmationDialog("Discard this task?", isPresented: $confirmDiscard, titleVisibility: .visible) {
            Button("Discard", role: .destructive) { store.dismissNewTask() }
            Button("Keep editing", role: .cancel) {}
        }
        .alert("Could not start the task", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(problem ?? "")
        }
        .background { Color.clear.attachmentProblemAlert(for: composer.attachmentPreparation) }
        .sensoryFeedback(.success, trigger: sentTick)
        .onChange(of: textFocused) { _, focused in
            if !focused { activeSlashQuery = nil }
        }
        .onChange(of: store.state.taskOptions[composer.macId]) { _, _ in store.taskOptionsArrived() }
        .onAppear { store.taskOptionsArrived() }
    }

    private var macName: String {
        store.macs.first { $0.id == composer.macId }?.name ?? ""
    }

    private var canStart: Bool {
        guard case .ready(let options)? = store.state.taskOptions[composer.macId] else { return false }
        return !sending && composer.canSubmit(options: options, skillsSupported: skillsSupported, skillsState: skillsState)
    }

    private var skillsSupported: Bool { store.taskSkillsSupported(for: composer.macId) }
    private var skillsState: TaskSkillsState? { store.taskSkillsState(for: composer) }

    // MARK: fields

    @ViewBuilder
    private func fields(_ options: TaskOptions) -> some View {
        Section {
            Picker("Workspace", selection: Binding(get: { composer.workspaceId ?? "" }, set: { store.selectTaskWorkspace($0) })) {
                ForEach(options.workspaces) { workspace in
                    VStack(alignment: .leading, spacing: 1) {
                        HStack(spacing: 4) {
                            if workspace.pinned { Image(systemName: "pin.fill").imageScale(.small).foregroundStyle(.secondary) }
                            Text(verbatim: workspace.label)
                        }
                        Text(verbatim: workspace.subtitle).font(.caption).foregroundStyle(.secondary)
                    }
                    .tag(workspace.id)
                }
            }
            .pickerStyle(.navigationLink)
            .accessibilityIdentifier("task-workspace")
        }

        Section {
            ForEach(options.agents, id: \.kind) { agent in
                AgentChoiceRow(agent: agent, selected: composer.agentKind == agent.kind) {
                    store.selectTaskAgent(agent.kind)
                }
            }
        } header: {
            Text("Agent")
        }

        markSection(options)

        modelSection(options)

        if composer.agentKind == "codex" {
            Section {
                if composer.offersSpeedControl(in: options) {
                    Toggle("Fast mode", isOn: Binding(
                        get: { composer.fastMode },
                        set: { composer.setFastMode($0, in: options) }
                    ))
                    .disabled(!composer.supportsFast(in: options))
                    .accessibilityIdentifier("task-fast")
                    if !composer.supportsFast(in: options) {
                        Text(composer.model(in: options) == nil
                             ? "Choose a model to enable Fast mode."
                             : "Fast mode is not available for this model.")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                    if composer.fastWasReset {
                        Text("Fast mode was turned off because the model is no longer available or does not support it.")
                            .font(.footnote).foregroundStyle(.secondary)
                            .accessibilityIdentifier("task-fast-reset")
                    }
                } else {
                    Text("Update AskHuman and Codex on your paired device to choose a task speed.")
                        .font(.footnote).foregroundStyle(.secondary)
                        .accessibilityIdentifier("task-speed-unavailable")
                }
            } footer: {
                if composer.offersSpeedControl(in: options) {
                    Text("Fast is quicker, but uses more of your allowance. It starts off for each new task.")
                }
            }
        }

        if composer.offersMaxControl(in: options) {
            maxSection(options)
        }

        permissionSection(options)

        taskSection(options)
        taskAttachments(options)
    }

    private func taskSection(_ options: TaskOptions) -> some View {
        @Bindable var composer = composer
        let state = skillsState
        let supported = skillsSupported
        let selected = composer.selectedSkills
        let intake = attachmentIntake(for: options)
        return Section {
            if let todos = store.state.todos(macId: composer.macId, workspaceId: composer.workspaceId ?? ""), !todos.isEmpty {
                Picker("Start from", selection: $composer.todoId) {
                    Text("A new task I write").tag(String?.none)
                    ForEach(todos) { todo in
                        Text(verbatim: todo.text).lineLimit(2).tag(String?.some(todo.id))
                    }
                }
                .pickerStyle(.navigationLink)
                .accessibilityIdentifier("task-todo")
            }
            if !selected.isEmpty {
                FlowLayout {
                    ForEach(selected, id: \.self) { name in
                        skillChip(name, state: composer.skillState(for: name, skillsSupported: supported, catalogState: state))
                    }
                }
            }
            if supported {
                NavigationLink {
                    SkillPickerScreen(composer: composer)
                } label: {
                    if selected.isEmpty {
                        Label("Add Skill", systemImage: "plus")
                    } else {
                        LabeledContent("Skills", value: selected.count.formatted())
                    }
                }
                .accessibilityIdentifier("task-skills")
            }
            CaretTextView(
                placeholder: composer.todoId == nil ? String(localized: "Describe the task") : String(localized: "Anything to add? (optional)"),
                text: $composer.text, focused: $textFocused,
                lines: 4...12, identifier: "task-text", revealTarget: skillSuggestionReveal,
                onEditingChange: updateSlashQuery,
                attachmentBridge: options.attachmentsSupported == true ? attachmentBridge(for: options) : nil
            )
            .contentShape(Rectangle())
            .simultaneousGesture(TapGesture().onEnded { textFocused = true })
            .listRowBackground(
                dropHighlight.isTargeted
                    ? Color.accentColor.opacity(0.08)
                    : Color(.secondarySystemGroupedBackground)
            )
            if supported, let activeSlashQuery {
                skillSuggestions(activeSlashQuery, state: state)
                    .background(InputRevealAnchor(target: skillSuggestionReveal, part: .attachment))
            }
        } header: {
            Text("Task")
        } footer: {
            VStack(alignment: .leading, spacing: 6) {
                if composer.hasUnavailableSkills(skillsSupported: supported, catalogState: state) {
                    Label {
                        Text("Remove unavailable skills before starting the task.")
                    } icon: {
                        Image(systemName: "exclamationmark.triangle").accessibilityHidden(true)
                    }
                    .foregroundStyle(.red)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("task-skills-unavailable")
                }
                if let note = TaskTexts.skillDeliveryNote(composer.deliveryMode(in: state), count: selected.count) {
                    Text(note)
                        .accessibilityIdentifier("task-skills-delivery")
                }
                if composer.charCount > TaskComposer.maxChars - 500 {
                    Text("\(composer.charCount) / \(TaskComposer.maxChars)")
                        .foregroundStyle(composer.overLimit ? Color.red : Color.secondary)
                        .monospacedDigit()
                } else {
                    Text("The Agent starts on the target device.")
                }
            }
        }
        .attachmentDropSurface(intake: intake, highlight: dropHighlight, zone: "task-section", limitReachedMessage: taskAttachmentLimitMessage)
    }

    private func updateSlashQuery(_ edit: CaretTextView.EditSnapshot) {
        activeSlashQuery = skillsSupported
            ? SkillSlashHelper.query(in: edit.text, selection: edit.selection, hasMarkedText: edit.hasMarkedText)
                .map { SlashSuggestion(query: $0, replace: edit.replace) }
            : nil
    }

    private func skillSuggestions(_ suggestion: SlashSuggestion, state: TaskSkillsState?) -> some View {
        FlowLayout {
            if case .ready(let catalog)? = state, catalog.status == "ok" {
                let matches = SkillSlashHelper.groups(in: catalog.skills, matching: suggestion.query.text)
                    .flatMap(\.skills).prefix(5)
                if matches.isEmpty && !suggestion.query.text.isEmpty {
                    Text("No matching skills")
                        .foregroundStyle(.secondary)
                        .accessibilityIdentifier("task-skill-no-match")
                }
                ForEach(matches) { skill in
                    Button {
                        if suggestion.replace(suggestion.query.range, "") { composer.addSkill(skill.name) }
                    } label: {
                        Text(verbatim: "/\(skill.name)").lineLimit(1)
                    }
                    .disabled(composer.selectedSkills.count >= Wire.maxTaskSkills && !composer.selectedSkills.contains(skill.name))
                    .accessibilityIdentifier("task-skill-suggestion-\(skill.name)")
                }
            }
            Button("Show all") {
                textFocused = false
                activeSlashQuery = nil
                showSkillPicker = true
            }
            .accessibilityIdentifier("task-skill-show-all")
        }
        .font(.subheadline)
        .buttonStyle(.bordered)
    }

    private func skillChip(_ name: String, state: SkillChipState) -> some View {
        let tint: Color
        let label: LocalizedStringKey
        switch state {
        case .checking:
            tint = .secondary
            label = "Remove /\(name), checking availability"
        case .available:
            tint = .accentColor
            label = "Remove /\(name)"
        case .unavailable:
            tint = .red
            label = "Remove /\(name), unavailable"
        }
        return Button {
            composer.removeSkill(name)
        } label: {
            HStack(spacing: 6) {
                Text(verbatim: "/\(name)").lineLimit(1)
                Image(systemName: "xmark").imageScale(.small)
            }
            .font(.subheadline.weight(.medium))
            .foregroundStyle(tint)
            .padding(.horizontal, 10)
            .frame(minHeight: 36)
            .background(tint.opacity(0.12), in: Capsule())
        }
        .buttonStyle(.borderless)
        .accessibilityLabel(Text(label))
        .accessibilityIdentifier("task-skill-chip-\(name)")
    }

    @ViewBuilder
    private func taskAttachments(_ options: TaskOptions) -> some View {
        if options.attachmentsSupported == true || !composer.attachments.isEmpty {
            let intake = attachmentIntake(for: options)
            Section {
                ForEach(composer.attachments) { attachment in
                    ReplyAttachmentRow(attachment: attachment, url: composer.url(of: attachment)) {
                        composer.removeAttachment(id: attachment.id)
                    }
                }
                if options.attachmentsSupported == true {
                    AttachmentMenu(remaining: Wire.maxReplyAttachments - composer.attachments.count,
                        identifier: "task-attach", fillsRow: true, retainedPreparation: composer.attachmentPreparation,
                        showsProblemAlert: false,
                        preparationChanged: { id, active in
                            composer.setAttachmentPreparation(id, active: active)
                        }) { name, mime, data, isImage in
                            try composer.addAttachment(name: name, mime: mime, data: data, isImage: isImage)
                        }
                        .buttonStyle(.borderless)
                        .disabled(!composer.canAttachMore || sending)
                } else {
                    Text("Update AskHuman on the target device to start tasks with attachments.")
                        .font(.footnote).foregroundStyle(.secondary)
                        .accessibilityIdentifier("task-attachments-unavailable")
                }
                if let progress = composer.uploadProgress {
                    ProgressView(value: progress)
                        .accessibilityLabel("Uploading attachments")
                        .accessibilityIdentifier("task-attachment-upload")
                }
            } header: {
                Text("Attachments")
            } footer: {
                Text("Upload up to 5 files, 10 MB each. All attachments must upload before the task starts.")
            }
            .listRowBackground(
                dropHighlight.isTargeted
                    ? Color.accentColor.opacity(0.08)
                    : Color(.secondarySystemGroupedBackground)
            )
            .attachmentDropSurface(intake: intake, highlight: dropHighlight, zone: "task-attachments", limitReachedMessage: taskAttachmentLimitMessage)
        }
    }

    /// The mark the task's session will wear: only for an Agent whose task would run in a terminal, the one route whose
    /// session the Mac can find again (`docs/specs/session-marks.md` D16).
    @ViewBuilder
    private func markSection(_ options: TaskOptions) -> some View {
        if composer.offersMark(in: options), let agent = composer.agent(in: options) {
            Section {
                NavigationLink {
                    NewTaskMarkScreen(
                        composer: composer, agent: AgentRef(kind: agent.kind, label: agent.label),
                        context: store.newTaskMarkContext(composer)
                    )
                } label: {
                    NewTaskMarkRow(mark: composer.mark(in: options), invalid: !composer.markIsValid(in: options))
                }
                .accessibilityIdentifier("task-mark")
            }
        }
    }

    /// A ready Agent can still start with its default when the Mac lists no models.
    @ViewBuilder
    private func modelSection(_ options: TaskOptions) -> some View {
        if composer.offersModelChoice(in: options) {
            Section {
                let picked = composer.model(in: options)
                NavigationLink {
                    ModelPickerScreen(composer: composer)
                } label: {
                    ModelRow(
                        value: picked?.label ?? String(localized: "Default"),
                        detail: picked == nil
                            ? (composer.defaultModel(in: options)?.label ?? String(localized: "Agent's own setting"))
                            : nil
                    )
                }
                .accessibilityIdentifier("task-model")
                if let choices = composer.effortChoices(in: options) {
                    Picker(
                        "Effort",
                        selection: Binding(get: { composer.effort(in: options) }, set: { composer.effortId = $0 })
                    ) {
                        Text(verbatim: TaskTexts.defaultEffort(choices.defaultLevel)).tag(String?.none)
                        ForEach(choices.levels, id: \.self) { level in
                            Text(verbatim: TaskTexts.effort(level)).tag(String?.some(level))
                        }
                    }
                    .pickerStyle(.menu)
                    .accessibilityIdentifier("task-effort")
                }
            }
        } else if composer.agent(in: options)?.ready == true {
            Section {
                HStack {
                    Text("Model")
                    Spacer()
                    if store.isRefreshingTaskModels(for: composer.macId) {
                        ProgressView()
                    } else {
                        Button("Refresh", systemImage: "arrow.clockwise") {
                            store.refreshTaskModels()
                        }
                        .buttonStyle(.borderless)
                        .accessibilityIdentifier("task-model-refresh")
                    }
                }
            } footer: {
                Text("The model list could not be read. The Agent's default model will be used.")
            }
        }
    }

    /// Cursor on the old request-based plan: Max mode is billed at API rates, so it is off for every
    /// task unless allowed here, and a model that cannot run without Max does not start without it.
    @ViewBuilder
    private func maxSection(_ options: TaskOptions) -> some View {
        let name = composer.model(in: options)?.label
            ?? composer.defaultModel(in: options)?.label
            ?? String(localized: "Agent's own setting")
        Section {
            Toggle("Allow Max", isOn: Binding(
                get: { composer.allowMax },
                set: { composer.setAllowMax($0, in: options) }
            ))
            .accessibilityIdentifier("task-max")
            VStack(alignment: .leading, spacing: 2) {
                Text("Will use: \(name)")
                switch composer.maxRequired(in: options) {
                case true?:
                    Text("Needs Max").font(.caption).foregroundStyle(.orange)
                case false?:
                    Text("No Max needed").font(.caption).foregroundStyle(.secondary)
                case nil:
                    Text("Whether it needs Max is unknown").font(.caption).foregroundStyle(.secondary)
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("task-max-verdict")
            if composer.isBlockedByMax(in: options) {
                Label("\(name) needs Max. Turn on Allow Max, or choose another model.", systemImage: "exclamationmark.triangle")
                    .font(.footnote)
                    .foregroundStyle(.red)
                    .accessibilityIdentifier("task-max-blocked")
            }
        } footer: {
            Text("On the old request-based plan, Max is billed at API rates. The target device keeps Max off for each new task unless you allow it.")
        }
    }

    @ViewBuilder
    private func permissionSection(_ options: TaskOptions) -> some View {
        Section {
            switch options.permissionMode {
            case "yolo":
                Label("The target device lets new tasks skip permission prompts.", systemImage: "exclamationmark.shield")
                    .foregroundStyle(.orange)
            case "agentDefault":
                Label("The Agent asks before it acts, as its own settings say.", systemImage: "hand.raised")
            default:
                if composer.offersPermissionChoice(in: options) {
                    PermissionChoiceRow(
                        title: "Ask before acting", detail: "The Agent asks you before it runs commands or changes files.",
                        symbol: "hand.raised", tint: .accentColor, selected: composer.permissionChoice == .standard
                    ) { composer.permissionChoice = .standard }
                    .accessibilityIdentifier("task-permission-default")
                    PermissionChoiceRow(
                        title: "Skip permission prompts", detail: "The Agent runs commands and changes files without asking. Use it only for tasks you trust.",
                        symbol: "exclamationmark.shield", tint: .red, selected: composer.permissionChoice == .yolo
                    ) { composer.permissionChoice = .yolo }
                    .accessibilityIdentifier("task-permission-yolo")
                } else {
                    Label("This Agent follows its own permission settings.", systemImage: "hand.raised")
                }
            }
        } header: {
            Text("Permissions")
        } footer: {
            if composer.offersPermissionChoice(in: options), composer.permissionChoice == nil {
                Text("Choose how the Agent may act.")
            }
        }
    }

    private func blockedSection(_ reason: String?) -> some View {
        Section {
            Label(TaskTexts.blocked(reason), systemImage: "exclamationmark.triangle")
                .foregroundStyle(.orange)
        }
    }

    // MARK: actions

    private func cancel() {
        if composer.hasContent { confirmDiscard = true } else { store.dismissNewTask() }
    }

    private func start() {
        guard !sending, canStart else { return }
        sending = true
        Task {
            defer { sending = false }
            // Starting an Agent on a Mac is the one thing here that asks who is holding the phone.
            if !launch.mock {
                let allowed = await BiometricGate.confirm(reason: String(localized: "Confirm that it is you before an Agent is started on the target device."))
                guard allowed else { return }
            }
            do {
                if let id = try await store.createTask() {
                    sentTick += 1
                    store.presentTaskProgress(id)
                }
            } catch {
                if case BackendError.rejected(let reason) = error { problem = TaskTexts.failure(reason) }
                else { problem = error.userMessage }
            }
        }
    }
}

// MARK: rows

/// The model row: what is picked on the right, what "Default" stands for underneath while nothing is.
private struct ModelRow: View {
    let value: String
    let detail: String?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Model")
                if let detail {
                    Text(verbatim: detail)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 8)
            Text(verbatim: value)
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
    }
}

private struct AgentChoiceRow: View {
    let agent: AgentOption
    let selected: Bool
    var choose: () -> Void

    var body: some View {
        Button(action: choose) {
            HStack(spacing: 12) {
                AgentBadge(agent: AgentRef(kind: agent.kind, label: agent.label), size: 32)
                    .opacity(agent.ready ? 1 : 0.4)
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: agent.label).foregroundStyle(agent.ready ? Color.primary : Color.secondary)
                    if !agent.ready, let reason = agent.reason, !reason.isEmpty {
                        Text(verbatim: reason).font(.caption).foregroundStyle(.secondary)
                    } else if !agent.subtitle.isEmpty {
                        Text(verbatim: agent.subtitle).font(.caption).foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 0)
                if selected {
                    Image(systemName: "checkmark").foregroundStyle(Color.accentColor).fontWeight(.semibold)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!agent.ready)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("task-agent-\(agent.kind)")
    }
}

private struct PermissionChoiceRow: View {
    let title: LocalizedStringKey
    let detail: LocalizedStringKey
    let symbol: String
    let tint: Color
    let selected: Bool
    var choose: () -> Void

    var body: some View {
        Button(action: choose) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: symbol)
                    .foregroundStyle(tint)
                    .frame(width: 24)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).foregroundStyle(Color.primary)
                    Text(detail).font(.caption).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
                Image(systemName: selected ? "largecircle.fill.circle" : "circle")
                    .foregroundStyle(selected ? tint : Color.secondary)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

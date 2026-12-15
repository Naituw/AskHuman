import SwiftUI
import AHCore
import AHProtocol

/// The sheet that changes a session's mark and title together (docs/specs/session-marks.md §6.4). The Mac that owns the
/// session writes both; this phone sends what changed and shows the Mac's answer.
struct SessionMarkEditor: View {
    let target: SessionMarkTarget
    let context: MarkEditorContext

    @Environment(AppStore.self) private var store
    @Environment(\.dismiss) private var dismiss

    @State private var title: String
    @State private var draft: MarkDraft
    /// The mark the Mac holds as far as this sheet knows: what the draft is compared with, and what a partial save moves.
    @State private var savedMark: MarkView?
    @State private var savedTitle: String
    @State private var saving = false
    @State private var problem: String?
    /// How a saved title came out on each layer; set once the title was saved.
    @State private var report: SessionTitleView?
    @FocusState private var focus: MarkEditorField?

    init(target: SessionMarkTarget, context: MarkEditorContext) {
        self.target = target
        self.context = context
        let start = Self.collapsed(target.title ?? "")
        _title = State(initialValue: start)
        _savedTitle = State(initialValue: start)
        _savedMark = State(initialValue: context.current)
        _draft = State(initialValue: MarkDraft(of: context.current, suggested: context.suggestedColor))
    }

    private static func collapsed(_ text: String) -> String {
        text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    private var cleanTitle: String { Self.collapsed(title) }
    private var titleChanged: Bool { !cleanTitle.isEmpty && cleanTitle != savedTitle }
    private var markChanged: Bool { draft.mark != savedMark }
    private var inputsValid: Bool { draft.glyphIsValid && draft.labelIsValid }
    private var canSave: Bool { !saving && report == nil && inputsValid && (titleChanged || markChanged) }

    var body: some View {
        NavigationStack {
            Form {
                previewSection
                if let report {
                    reportSection(report)
                } else {
                    titleSection
                    markSection
                }
            }
            .scrollDismissesKeyboard(.interactively)
            .navigationTitle("Edit Session")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    if report == nil {
                        Button("Cancel") { dismiss() }.disabled(saving)
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    if report != nil {
                        Button("Done") { dismiss() }.fontWeight(.semibold).accessibilityIdentifier("mark-editor-done")
                    } else {
                        Button("Save") { save() }
                            .fontWeight(.semibold)
                            .disabled(!canSave)
                            .accessibilityIdentifier("mark-editor-save")
                    }
                }
            }
            .interactiveDismissDisabled(saving)
            // The Save button is at the top and the form is long: an alert is in view wherever the form was scrolled to.
            .alert("Could not save", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) {
                Button("OK", role: .cancel) {}
            } message: {
                Text(verbatim: problem ?? "")
            }
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        .accessibilityIdentifier("mark-editor")
    }

    // MARK: sections

    private var previewSection: some View {
        Section {
            HStack(spacing: 12) {
                AgentBadge(agent: target.agent, size: 44, mark: draft.mark, cutout: Color(.secondarySystemGroupedBackground))
                VStack(alignment: .leading, spacing: 3) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(verbatim: cleanTitle.isEmpty ? target.agent.label : cleanTitle)
                            .font(.headline)
                            .lineLimit(2)
                        if let mark = draft.mark, !mark.label.isEmpty { MarkLabelPill(mark: mark) }
                    }
                    Text(verbatim: [target.agent.label, target.macName].filter { !$0.isEmpty }.joined(separator: " · "))
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, 2)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("mark-editor-preview")
        }
    }

    private var titleSection: some View {
        Section {
            TextField("Session title", text: $title)
                .focused($focus, equals: .title)
                .submitLabel(.done)
                .onSubmit { focus = nil }
                .accessibilityIdentifier("mark-editor-title")
        } header: {
            Text("Title")
        } footer: {
            Text("Pinned once saved · the Agent’s later naming is skipped")
        }
    }

    private var markSection: some View {
        Section {
            SessionMarkFields(
                draft: $draft, common: context.common, canClear: savedMark != nil || draft.mark != nil, focus: $focus
            )
        } header: {
            Text("Mark")
        } footer: {
            Text("Symbol · colour · label (optional)")
        }
    }

    private func reportSection(_ report: SessionTitleView) -> some View {
        Section {
            ForEach(report.layers, id: \.id) { layer in
                HStack(spacing: 10) {
                    Image(systemName: Self.layerSymbol(layer)).foregroundStyle(Self.layerTint(layer))
                    Text(verbatim: layerName(layer))
                    Spacer(minLength: 8)
                    Text(Self.layerState(layer)).font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.trailing)
                }
                .accessibilityElement(children: .combine)
            }
        } header: {
            Text("Title synced")
        } footer: {
            Text("Pinned · the Agent’s later naming is skipped")
        }
        .accessibilityIdentifier("mark-editor-report")
    }

    // MARK: saving

    private func save() {
        focus = nil
        problem = nil
        saving = true
        let mark = draft.mark
        let wantsMark = markChanged
        let wantsTitle = titleChanged
        let newTitle = cleanTitle
        Task {
            do {
                if wantsMark {
                    let stored = try await store.setMark(mark, macId: target.macId, agentKey: target.agentKey)
                    // What the Mac stored is what a later try is compared with.
                    savedMark = stored
                    if let stored { draft = MarkDraft(of: stored, suggested: draft.color) }
                }
                if wantsTitle {
                    let stored = try await store.setTitle(newTitle, macId: target.macId, agentKey: target.agentKey)
                    savedTitle = stored.title
                    title = stored.title
                    report = stored
                }
                saving = false
                if report == nil { dismiss() }
            } catch {
                saving = false
                problem = error.markEditMessage
            }
        }
    }

    // MARK: words

    private func layerName(_ layer: SessionTitleLayer) -> String {
        switch layer.id {
        case "askhuman": String(localized: "AskHuman")
        case "terminal": String(localized: "Terminal")
        default: target.agent.label
        }
    }

    private static func layerState(_ layer: SessionTitleLayer) -> LocalizedStringKey {
        switch layer.state {
        case "done": "Updated"
        case "queued": "The Agent shows it later"
        case "failed": "Failed"
        case "skipped": layer.level == "none" ? "No write channel" : "Not synced"
        default: "Not synced"
        }
    }

    private static func layerSymbol(_ layer: SessionTitleLayer) -> String {
        switch layer.state {
        case "done": "checkmark.circle.fill"
        case "queued": "clock.fill"
        case "failed": "xmark.octagon.fill"
        default: "minus.circle"
        }
    }

    private static func layerTint(_ layer: SessionTitleLayer) -> Color {
        switch layer.state {
        case "done": .green
        case "queued": .orange
        case "failed": .red
        default: .secondary
        }
    }
}

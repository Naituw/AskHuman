import SwiftUI
import AHCore
import AHProtocol

/// The page of one todo: how it stands and who is on it, the thread of notes and questions between the person and the
/// Agents, and the few things the person does there (docs/specs/todo-collaboration.md D5-D7). It is reached from a link in a
/// message, from the edit sheet of a todo, and from a finished todo of the history.
struct TodoDetailView: View {
    @State private var model: TodoDetailStore
    @Environment(AppStore.self) private var store
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    init(macId: String, todoId: String, backend: RemoteBackend) {
        _model = State(initialValue: TodoDetailStore(backend: backend, macId: macId, todoId: todoId))
    }

    private var mac: MacState? { store.macs.first { $0.id == model.macId } }
    private var macName: String { mac?.name ?? String(localized: "The computer") }
    /// Whether the Mac takes a write now (writes are not queued for later).
    private var canWrite: Bool { mac.map { $0.link == .online && $0.caps.todos && $0.caps.messageRefs } ?? false }

    var body: some View {
        ScrollViewReader { proxy in
            List { content }
                .listStyle(.insetGrouped)
                .scrollDismissesKeyboard(.interactively)
                .navigationTitle("Todo details")
                .navigationBarTitleDisplayMode(.inline)
                .accessibilityIdentifier("todo-detail")
                .onAppear { store.setTodoDetail(model, visible: true) }
                .onDisappear { store.setTodoDetail(model, visible: false) }
                .task { await model.load() }
                .refreshable { await model.load() }
                // A note just written is the end of the thread: the page follows it.
                .onChange(of: model.lastSentNoteID) { _, new in
                    guard let new else { return }
                    withAnimation { proxy.scrollTo(new, anchor: .bottom) }
                }
                .actionBar(forList: true) { TodoNoteBar(model: model, canWrite: canWrite) }
                .overlay(alignment: .bottom) { TodoDetailNotice(model: model) }
        }
    }

    // MARK: content

    @ViewBuilder
    private var content: some View {
        if let detail = model.detail {
            if detail.found {
                standing(detail)
                if model.releasable != nil || model.remindable { actions(detail) }
                thread
            } else {
                Section { TodoGoneNotice(macName: macName) }
            }
        } else {
            switch model.phase {
            case .failed(let failure):
                Section { TodoDetailFailure(failure: failure, macName: macName) { Task { await model.load() } } }
            default:
                SkeletonRows()
            }
        }
    }

    // MARK: standing

    private func standing(_ detail: TodoDetail) -> some View {
        let accessible = dynamicTypeSize.isAccessibilitySize
        let title = Text(verbatim: detail.text)
            .font(accessible ? .headline : .title3.weight(.semibold))
            .fixedSize(horizontal: false, vertical: true)
            .textSelection(.enabled)
            .accessibilityIdentifier("todo-detail-text")
        let status = TodoStandingLine(detail: detail)
        let sources = accessible
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8))
            : AnyLayout(FlowLayout(spacing: 16, lineSpacing: 8))

        return Section {
            VStack(alignment: .leading, spacing: 10) {
                ViewThatFits(in: .horizontal) {
                    if !accessible {
                        HStack(spacing: 0) {
                            title
                            Spacer(minLength: 12)
                            status
                        }
                    }
                    VStack(alignment: .leading, spacing: 10) {
                        title
                        status
                    }
                }
                sources {
                    if let project = detail.project { Label(project.name, systemImage: "folder") }
                    Label(macName, systemImage: store.macIcon(for: model.macId).sfSymbol)
                    if let agent = detail.agent {
                        Label("Created by \(TodoAgentName.label(agent))", systemImage: "person")
                    }
                }
                .labelStyle(TodoDetailNameStyle())
                .font(accessible ? .caption : .subheadline)
                .foregroundStyle(.secondary)
                if detail.att > 0 || detail.reminderOnly { FlowLayout { flags(detail) } }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 4)
        }
    }

    @ViewBuilder
    private func flags(_ detail: TodoDetail) -> some View {
        if detail.att > 0 { Chip(verbatim: "\(detail.att)", systemImage: "paperclip") }
        if detail.reminderOnly { Chip(text: "Reminder only", systemImage: "bell") }
    }

    // MARK: actions

    @ViewBuilder
    private func actions(_ detail: TodoDetail) -> some View {
        if model.releasable != nil {
            Section {
                Button {
                    Task { await model.release() }
                } label: {
                    Label("Release the claim", systemImage: "arrow.uturn.backward")
                }
                .disabled(!canWrite || model.writing)
                .accessibilityIdentifier("todo-detail-release")
            } footer: {
                Text("The todo goes back to the queue for any Agent to take.")
            }
        }
        if model.remindable {
            Section {
                Toggle(
                    "Reminder only",
                    isOn: Binding(get: { detail.reminderOnly }, set: { on in Task { await model.setReminder(on) } })
                )
                .disabled(!canWrite || model.writing)
                .accessibilityIdentifier("todo-detail-reminder")
            } footer: {
                Text("Agents will not claim or complete it.")
            }
        }
    }

    // MARK: thread

    private var thread: some View {
        Section {
            if model.entries.isEmpty {
                Text("Nothing here yet. Write a note: an Agent that works on this todo reads it.")
                    .foregroundStyle(.secondary)
                    .accessibilityIdentifier("todo-thread-empty")
            }
            ForEach(model.entries) { entry in
                TodoThreadRow(entry: entry)
                    .id(entry.id)
                    .accessibilityIdentifier("todo-thread-entry-" + entry.id)
            }
        } header: {
            HStack(spacing: 6) {
                Text("Thread")
                if let total = model.detail?.threadTotal, total > 0 { Text("\(total)").foregroundStyle(.secondary) }
            }
            .font(.footnote.weight(.semibold))
            .textCase(nil)
        } footer: {
            if model.leftOut > 0, let total = model.detail?.threadTotal {
                Text("Showing the latest \(model.entries.count) of \(total).")
            }
        }
    }
}

// MARK: pieces

/// Keep the source icons close to their names, aligned with the first line on wrapping.
private struct TodoDetailNameStyle: LabelStyle {
    @ScaledMetric(relativeTo: .subheadline) private var lineHeight: CGFloat = 19

    func makeBody(configuration: Configuration) -> some View {
        HStack(alignment: .top, spacing: 8) {
            configuration.icon.imageScale(.small).frame(width: lineHeight * 0.8, height: lineHeight)
            configuration.title.fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// Where the todo stands, in a line: the state, who is on it or finished it.
private struct TodoStandingLine: View {
    let detail: TodoDetail
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    var body: some View {
        let words = self.words
        let accessible = dynamicTypeSize.isAccessibilitySize
        HStack(spacing: 6) {
            if let agent = detail.claimedBy.flatMap(TodoAgentName.badge) {
                AgentBadge(agent: agent, size: accessible ? 32 : 20)
            } else {
                Image(systemName: words.symbol).foregroundStyle(words.tint)
            }
            VStack(alignment: .leading, spacing: 2) {
                words.title.font(.subheadline.weight(.semibold)).foregroundStyle(words.tint)
                if let subtitle = words.subtitle { subtitle.font(.caption).foregroundStyle(.secondary) }
                if let date = doneDate { RelativeTimeText(date: date).font(.caption).foregroundStyle(.secondary) }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.vertical, accessible ? 0 : 5)
        .padding(.horizontal, accessible ? 0 : 9)
        .background(words.tint.opacity(accessible ? 0 : 0.12), in: RoundedRectangle(cornerRadius: 12))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("todo-detail-state-" + detail.state)
    }

    private struct Words {
        var title: Text
        var subtitle: Text?
        var symbol: String
        var tint: Color
    }

    private var words: Words {
        switch TodoStanding(wire: detail.state) {
        case .waiting:
            return Words(
                title: Text("Waiting for your reply"), subtitle: working,
                symbol: "bubble.left.and.exclamationmark.bubble.right", tint: .orange
            )
        case .claimed:
            return Words(title: working ?? Text("In progress"), subtitle: nil, symbol: "sparkles", tint: .accentColor)
        case .done:
            let title = detail.doneBy.map { Text("Completed by \(TodoAgentName.label($0))") } ?? Text("Done")
            return Words(title: title, subtitle: nil, symbol: "checkmark.circle.fill", tint: .green)
        case .gone:
            return Words(title: Text("Not on this computer"), subtitle: nil, symbol: "questionmark.circle", tint: .secondary)
        case .pending, .unknown:
            return Words(title: Text("To do"), subtitle: nil, symbol: "circle", tint: .secondary)
        }
    }

    /// "In progress · Cursor", when an Agent has the todo.
    private var working: Text? {
        detail.claimedBy.map { Text("In progress · \(TodoAgentName.label($0))") }
    }

    /// When a finished todo was finished.
    private var doneDate: Date? {
        guard TodoStanding(wire: detail.state) == .done, detail.doneAtMs > 0 else { return nil }
        return Date(timeIntervalSince1970: Double(detail.doneAtMs) / 1000)
    }
}

/// One entry of the thread: a note, or a question with what was answered.
private struct TodoThreadRow: View {
    let entry: TodoThreadEntry

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                author.font(.footnote.weight(.semibold))
                RelativeTimeText(date: Date(timeIntervalSince1970: Double(entry.atMs) / 1000))
                    .font(.caption).foregroundStyle(.tertiary)
                Spacer(minLength: 0)
                if entry.kind == "question" { Chip(text: "Question", systemImage: "questionmark.bubble", tint: .accentColor) }
            }
            Text(TodoThreadText.attributed(entry.text))
                .font(.subheadline)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
            if !entry.files.isEmpty {
                FlowLayout(spacing: 6) {
                    ForEach(Array(entry.files.enumerated()), id: \.offset) { _, file in
                        Chip(verbatim: file.name, systemImage: "paperclip")
                    }
                }
            }
            if entry.kind == "question" { question }
        }
        .padding(.vertical, 3)
    }

    private var author: Text {
        if entry.human { return Text("You") }
        if let by = entry.by { return Text(verbatim: TodoAgentName.label(by)) }
        return Text("Agent")
    }

    @ViewBuilder
    private var question: some View {
        if !entry.options.isEmpty {
            FlowLayout(spacing: 6) {
                ForEach(Array(entry.options.enumerated()), id: \.offset) { _, option in
                    let picked = entry.answer?.selected.contains(option.text) == true
                    Chip(
                        verbatim: option.text, systemImage: picked ? "checkmark" : (option.recommended ? "star.fill" : nil),
                        tint: picked ? .green : .secondary
                    )
                }
            }
        }
        if let answer = entry.answer {
            VStack(alignment: .leading, spacing: 2) {
                if answer.human {
                    Text("You answered")
                } else if let by = answer.by {
                    Text("\(TodoAgentName.label(by)) answered")
                } else {
                    Text("Answered")
                }
                if let text = answer.text, !text.isEmpty {
                    Text(verbatim: text).foregroundStyle(.primary)
                }
            }
            .font(.caption)
            .foregroundStyle(.secondary)
        } else {
            Label("No answer", systemImage: "hourglass")
                .font(.caption)
                .foregroundStyle(.orange)
        }
    }
}

/// A thread's text as the page shows it: the inline Markdown an Agent may write (emphasis, code), with the links taken out
/// (a link in a thread does not leave the page; its label stays).
enum TodoThreadText {
    static func attributed(_ raw: String) -> AttributedString {
        let options = AttributedString.MarkdownParsingOptions(
            allowsExtendedAttributes: false, interpretedSyntax: .inlineOnlyPreservingWhitespace, failurePolicy: .returnPartiallyParsedIfPossible
        )
        guard var text = try? AttributedString(markdown: raw, options: options) else { return AttributedString(raw) }
        for run in text.runs where run.link != nil { text[run.range].link = nil }
        return text
    }
}

private struct TodoGoneNotice: View {
    let macName: String

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: "questionmark.folder").font(.title2).foregroundStyle(.secondary)
            Text("Not on this computer").font(.headline)
            Text("It was removed, or it has not reached \(macName) yet.")
                .font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 12)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("todo-detail-gone")
    }
}

private struct TodoDetailFailure: View {
    let failure: TodoFailure
    let macName: String
    let retry: () -> Void

    var body: some View {
        let texts = TodoFailureTexts(failure, name: macName)
        VStack(spacing: 8) {
            Image(systemName: texts.symbol).font(.title2).foregroundStyle(.secondary)
            Text(texts.title).font(.headline)
            texts.detail.font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center)
            if texts.canRetry { Button("Try again", action: retry).buttonStyle(.bordered) }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 12)
        .accessibilityIdentifier("todo-detail-failure")
    }
}

/// The few words a refused or lost write leaves behind, for a moment.
private struct TodoDetailNotice: View {
    let model: TodoDetailStore

    var body: some View {
        ZStack {
            if let item = model.notice {
                Text(item.notice.message)
                    .font(.footnote.weight(.medium))
                    .multilineTextAlignment(.center)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(.thinMaterial, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .padding(.horizontal, 24)
                    .padding(.bottom, 90)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                    .accessibilityIdentifier("todo-detail-notice")
                    .task(id: item.id) {
                        try? await Task.sleep(for: .seconds(4))
                        if !Task.isCancelled { model.dismissNotice(item.id) }
                    }
            }
        }
        .animation(.snappy, value: model.notice?.id)
    }
}

// MARK: note bar

/// The field at the foot of the page: the next note on the thread, written as the person.
private struct TodoNoteBar: View {
    let model: TodoDetailStore
    let canWrite: Bool
    @State private var text = ""
    @FocusState private var focused: Bool

    var body: some View {
        if model.acceptsNotes {
            if canWrite {
                GlassGroup(spacing: 4) {
                    VStack(spacing: 6) {
                        HStack(alignment: .bottom, spacing: 8) {
                            TextField("Write a note on this todo…", text: $text, axis: .vertical)
                                .lineLimit(1...5)
                                .focused($focused)
                                .accessibilityIdentifier("todo-note-field")
                                .barFieldBox(focus: $focused)
                            BarSendButton(label: "Send", identifier: "todo-note-send", sending: model.writing, action: send)
                                .disabled(!valid || model.writing)
                        }
                        if trimmedCount > Wire.todoTextMaxChars - 500 {
                            Text("\(trimmedCount) / \(Wire.todoTextMaxChars)")
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(trimmedCount > Wire.todoTextMaxChars ? Color.red : Color.secondary)
                                .barStatusChip(compact: true)
                                .frame(maxWidth: .infinity, alignment: .trailing)
                        }
                    }
                }
                .pageMargins(fallback: BottomBar.floats ? 16 : 12)
                .padding(.vertical, 8)
                .classicBarBacking(hairline: false)
            } else {
                Text("Notes can be written when the computer is reachable.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(BottomBar.floats ? .center : .leading)
                    .barStatusChip(compact: true)
                    .frame(maxWidth: .infinity)
                    .pageMargins()
                    .padding(.vertical, BottomBar.floats ? 8 : 12)
                    .classicBarBacking(hairline: false)
                    .accessibilityIdentifier("todo-note-unavailable")
            }
        }
    }

    private var trimmedCount: Int { text.trimmingCharacters(in: .whitespacesAndNewlines).count }

    private var valid: Bool {
        if case .success = TodoText.validate(text) { return true }
        return false
    }

    private func send() {
        let draft = text
        // This bar's field is the only text input on the page, so it is the one that has the keyboard.
        FocusedTextInput.clear()
        text = ""
        Task {
            // A note the Mac did not take is still the person's: it goes back into the field, unless they have begun another.
            if case .failed = await model.addNote(draft), text.isEmpty { text = draft }
        }
    }
}

// MARK: sheet

/// A todo whose page is open in a sheet.
struct TodoDetailTarget: Identifiable, Equatable {
    let macId: String
    let todoId: String
    var id: String { macId + "|" + todoId }
}

/// The page of a todo in a sheet of its own, for the link in a message: it can be opened from anywhere in the app.
struct TodoDetailSheet: View {
    let macId: String
    let todoId: String
    @Environment(AppStore.self) private var store
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            TodoDetailView(macId: macId, todoId: todoId, backend: store.backend)
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Done") { dismiss() }
                            .accessibilityIdentifier("todo-detail-done")
                    }
                }
        }
    }
}

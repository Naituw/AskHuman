import SwiftUI
import AHCore
import AHProtocol

/// Edits one todo: its text, or removes it.
struct TodoEditSheet: View {
    let item: TodoItem
    @Environment(AppStore.self) private var store
    @Environment(\.dismiss) private var dismiss
    @State private var text: String
    @State private var confirmDelete = false
    @FocusState private var focused: Bool
    /// The page of the todo's thread, once it is open, and how tall the sheet is: the thread has room to read in.
    @State private var path: [ThreadRoute] = []
    @State private var detent = PresentationDetent.medium

    /// The thread page, on the Mac that has the todo.
    private struct ThreadRoute: Hashable {
        let macId: String
    }

    init(item: TodoItem) {
        self.item = item
        _text = State(initialValue: item.text)
    }

    var body: some View {
        NavigationStack(path: $path) {
            Form {
                Section {
                    TextField("Todo", text: $text, axis: .vertical)
                        .lineLimit(3...12)
                        .focused($focused)
                        .accessibilityIdentifier("todo-edit-field")
                } footer: {
                    if count > Wire.todoTextMaxChars - 500 {
                        Text("\(count) / \(Wire.todoTextMaxChars)")
                            .monospacedDigit()
                            .foregroundStyle(count > Wire.todoTextMaxChars ? Color.red : Color.secondary)
                    }
                }
                // The page of the todo, for its thread of notes and questions (when the Mac has pages of todos).
                if let macId = store.todos.detailMacId {
                    Section {
                        NavigationLink(value: ThreadRoute(macId: macId)) {
                            HStack {
                                Label("Thread", systemImage: "bubble.left.and.bubble.right")
                                Spacer(minLength: 0)
                                if item.thread > 0 { Text("\(item.thread)").foregroundStyle(.secondary) }
                            }
                        }
                        .accessibilityIdentifier("todo-edit-thread")
                    }
                }
                Section {
                    Button("Delete todo", role: .destructive) { confirmDelete = true }
                        .accessibilityIdentifier("todo-edit-delete")
                }
            }
            .navigationTitle("Edit todo")
            .navigationBarTitleDisplayMode(.inline)
            .navigationDestination(for: ThreadRoute.self) { route in
                TodoDetailView(macId: route.macId, todoId: item.id, backend: store.backend)
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    CancelToolbarButton { dismiss() }
                        .accessibilityIdentifier("todo-edit-cancel")
                }
                ToolbarItem(placement: .confirmationAction) {
                    ConfirmToolbarButton("Save", systemImage: "checkmark", action: save)
                        .disabled(!canSave)
                        .accessibilityIdentifier("todo-edit-save")
                }
            }
            .confirmationDialog("Delete this todo?", isPresented: $confirmDelete, titleVisibility: .visible) {
                Button("Delete", role: .destructive) {
                    store.todos.remove(item.id)
                    dismiss()
                }
            }
            .onAppear { focused = true }
            // The page of the todo is a screen of its own: the keyboard does not stay behind for it.
            .onDisappear { focused = false }
        }
        .presentationDetents([.medium, .large], selection: $detent)
        .onChange(of: path) { _, path in
            if !path.isEmpty { detent = .large }
        }
    }

    private var count: Int { text.trimmingCharacters(in: .whitespacesAndNewlines).count }

    private var changed: Bool {
        text.trimmingCharacters(in: .whitespacesAndNewlines) != item.text
    }

    private var canSave: Bool {
        guard changed, store.todos.canWrite else { return false }
        if case .success = TodoText.validate(text) { return true }
        return false
    }

    private func save() {
        let todos = store.todos
        if text.trimmingCharacters(in: .whitespacesAndNewlines) != item.text {
            guard todos.edit(item.id, text: text) == nil else { return }
        }
        dismiss()
    }
}

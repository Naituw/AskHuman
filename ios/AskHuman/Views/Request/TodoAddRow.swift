import SwiftUI
import AHCore
import AHProtocol

// The last row of a todo list on a request page: a dashed line that becomes a multi-line input in place, with a send button
// at its end (docs/specs/todo-list-actions.md D6/D7). Sending adds the todo at the end of the queue and keeps a focused
// input open for the next one. A todo added here is text only (no ⚡, no attachments) and is never picked: adding is not
// answering.

struct TodoAddRow: View {
    static let scrollID = "todo-add"

    let picker: RequestTodoPicker
    @Environment(\.projectAddHeight) private var editorHeight
    @Environment(\.projectAddSite) private var site

    private let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)

    var body: some View {
        Group {
            if site === picker {
                Color.clear
                    .frame(height: editorHeight)
                    .accessibilityHidden(true)
                    .background(TodoScrollTarget(key: Self.scrollID))
                    .anchorPreference(key: ProjectAddSite.self, value: .bounds) { $0 }
            } else if site == nil {
                line
            }
        }
        .id(Self.scrollID)
    }

    /// "Add todo" as a dashed line, which opens the input.
    private var line: some View {
        Button {
            withAnimation(.snappy(duration: 0.2)) { picker.beginAdd() }
        } label: {
            Label("Add todo", systemImage: "plus")
                .font(.body)
                .foregroundStyle(picker.canWrite ? Color.accentColor : Color.secondary)
                .frame(maxWidth: .infinity, minHeight: 44)
                .overlay {
                    shape.strokeBorder(
                        (picker.canWrite ? Color.accentColor : Color.secondary).opacity(0.5),
                        style: StrokeStyle(lineWidth: 1, dash: [5, 4])
                    )
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!picker.canWrite)
        .accessibilityIdentifier("todo-add-row")
    }
}

private struct ProjectAddSite: PreferenceKey {
    static let defaultValue: Anchor<CGRect>? = nil
    static func reduce(value: inout Anchor<CGRect>?, nextValue: () -> Anchor<CGRect>?) {
        if let site = nextValue() { value = site }
    }
}

extension EnvironmentValues {
    @Entry fileprivate var projectAddHeight: CGFloat = 0
    @Entry var projectAddSite: RequestTodoPicker?
}

/// The site reserves exactly the height of the one native editor, wherever it sits in the scroll content.
struct ProjectAddEditor: ViewModifier {
    let picker: RequestTodoPicker?
    let site: RequestTodoPicker?
    let disabled: Bool
    let ended: Bool
    let reveal: InputRevealTarget
    let add: () -> Void
    @State private var height: CGFloat = 0
    @State private var lastSite: CGRect?

    func body(content: Content) -> some View {
        content
            .environment(\.projectAddHeight, height)
            .environment(\.projectAddSite, picker?.isAdding == true ? site : nil)
            .overlayPreferenceValue(ProjectAddSite.self) { anchor in
                GeometryReader { geometry in
                    let bounds = anchor.map { geometry[$0] }
                    if let picker, picker.isAdding, site?.isExpanded == true, let frame = bounds ?? lastSite {
                        ProjectAddInput(picker: picker, reveal: reveal, add: add)
                            .frame(width: frame.width)
                            .fixedSize(horizontal: false, vertical: true)
                            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
                            .onGeometryChange(for: CGPoint.self) { $0.frame(in: .named("project-add-content")).origin } action: { _ in
                                reveal.geometryChanged()
                            }
                            .offset(x: frame.minX, y: frame.minY)
                            .disabled(disabled)
                            .endedDimming(ended)
                    }
                    Color.clear
                        .allowsHitTesting(false)
                        .onChange(of: bounds, initial: true) { _, new in
                            if let new { lastSite = new }
                        }
                }
            }
            .coordinateSpace(name: "project-add-content")
    }
}

private struct ProjectAddInput: View {
    let picker: RequestTodoPicker
    let reveal: InputRevealTarget
    let add: () -> Void
    private let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            input
            if picker.addProblem == .tooLong {
                Text("That todo is too long.")
                    .font(.caption)
                    .foregroundStyle(.red)
                    .padding(.horizontal, 4)
                    .accessibilityIdentifier("todo-add-problem")
            }
        }
        .onChange(of: ObjectIdentifier(picker)) { _, _ in
            // An explicit Add or discard finished the previous composition in this same field.
            if let view = reveal.textView {
                let saved = picker.addText
                view.text = saved
                view.selectedRange = NSRange(location: saved.utf16.count, length: 0)
                view.updatePlaceholder()
                view.invalidateIntrinsicContentSize()
            }
        }
        .onChange(of: picker.draftClearSerial) { _, _ in
            if picker.addText.isEmpty { reveal.textView?.clearText() }
        }
    }

    private var input: some View {
        HStack(alignment: .bottom, spacing: 8) {
            Image(systemName: "plus")
                .font(.body.weight(.semibold))
                .foregroundStyle(Color.accentColor)
                .frame(width: 22, height: 22)
                .padding(.bottom, 11)
                .accessibilityHidden(true)
            CaretTextView(
                placeholder: String(localized: "New todo"),
                text: Binding(
                    get: { picker.addText },
                    set: {
                        picker.addText = $0
                        picker.addTextChanged()
                    }
                ),
                focused: Binding(get: { picker.addFocused }, set: { picker.addFocusChanged($0) }),
                lines: 1...5, identifier: "todo-add-field", revealTarget: reveal
            )
            .padding(.vertical, 11)
            .background(InputRevealAnchor(target: reveal, part: .editor))
            Button(action: add) {
                Image(systemName: "arrow.up.circle.fill")
                    .font(.system(size: 30))
                    .foregroundStyle(canSend ? Color.accentColor : Color(.tertiaryLabel))
                    .frame(width: 34, height: 34)
            }
            .buttonStyle(.plain)
            .disabled(!canSend)
            .padding(.bottom, 5)
            .accessibilityLabel("Add")
            .accessibilityIdentifier("todo-add-send")
        }
        .padding(.leading, 12)
        .padding(.trailing, 6)
        .background(shape.fill(Color(.tertiarySystemFill)))
        .overlay(shape.strokeBorder(Color.accentColor.opacity(0.7), lineWidth: 1.5))
    }

    private var canSend: Bool {
        picker.canWrite && picker.hasDraft
    }
}

/// The one line that stands for the whole list of a project that has no todos: it opens the add row.
struct TodoEmptyEntry: View {
    let picker: RequestTodoPicker

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Button {
                withAnimation(.snappy(duration: 0.25)) { picker.beginAdd() }
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: "plus.circle.fill")
                        .accessibilityHidden(true)
                    Text("Add todo").font(.body.weight(.semibold))
                    Spacer(minLength: 0)
                }
                .foregroundStyle(picker.canWrite ? Color.accentColor : Color.secondary)
                .frame(minHeight: 28)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!picker.canWrite)
            .accessibilityIdentifier("todo-empty-entry")
            if picker.isOffline {
                Text("Todos can be changed when the Mac is reachable.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .accessibilityIdentifier("todo-offline-note")
            }
        }
        .card()
    }
}

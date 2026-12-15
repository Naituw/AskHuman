import SwiftUI
import AHCore
import AHProtocol

/// The page of the new task form where the mark of the task's session is made (`docs/specs/session-marks.md` D16). What is
/// picked goes to the form at once; the Mac puts the mark on the session when the Agent first reports, and "Start" sends it
/// with the task.
struct NewTaskMarkScreen: View {
    let composer: TaskComposer
    let agent: AgentRef
    let context: MarkEditorContext

    @State private var draft: MarkDraft
    @FocusState private var focus: MarkEditorField?

    init(composer: TaskComposer, agent: AgentRef, context: MarkEditorContext) {
        self.composer = composer
        self.agent = agent
        self.context = context
        _draft = State(initialValue: composer.markInput ?? MarkDraft(of: nil, suggested: context.suggestedColor))
    }

    var body: some View {
        Form {
            Section {
                HStack(spacing: 12) {
                    AgentBadge(agent: agent, size: 44, mark: draft.mark, cutout: Color(.secondarySystemGroupedBackground))
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text(verbatim: agent.label).font(.headline)
                            if let mark = draft.mark, !mark.label.isEmpty { MarkLabelPill(mark: mark) }
                        }
                        Text("New session")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 2)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("task-mark-preview")
            }
            Section {
                SessionMarkFields(draft: $draft, common: context.common, canClear: draft.mark != nil, focus: $focus)
            } footer: {
                Text("Once the task starts, its session wears this mark so you can tell it apart from the others.")
            }
        }
        .navigationTitle("Mark")
        .navigationBarTitleDisplayMode(.inline)
        .scrollDismissesKeyboard(.interactively)
        .onChange(of: draft) { _, edited in composer.markInput = edited }
        .accessibilityIdentifier("task-mark-page")
    }
}

/// The mark row of the new task form: what the session will wear, or that nothing is chosen.
struct NewTaskMarkRow: View {
    let mark: MarkView?
    /// What the page holds is not a mark the Mac would take.
    let invalid: Bool

    var body: some View {
        HStack(spacing: 8) {
            Text("Mark")
            Spacer(minLength: 8)
            if invalid {
                Text("Check the mark")
                    .foregroundStyle(.red)
            } else if let mark {
                MarkTile(mark: mark, side: 22)
                if let label = mark.spokenLabel {
                    Text(verbatim: label)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            } else {
                Text("None")
                    .foregroundStyle(.secondary)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

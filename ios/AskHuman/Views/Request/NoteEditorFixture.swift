#if DEBUG
import SwiftUI
import AHCore
import AHMock

/// XCTest releases each mock event after inspecting the responder on the preceding layout.
struct NoteEditorFixture: View {
    let fieldID: String
    let store: AppStore
    let backend: MockBackend
    @State private var probe = ArrivalCompositionProbe()
    @State private var armed = ""
    @State private var reading = ""

    var body: some View {
        HStack {
            Button { arm() } label: { Text(verbatim: "Arm") }
                .accessibilityValue(Text(verbatim: armed))
            Button { Task { await backend.simulateNoteGroupArrival() } } label: { Text(verbatim: "Admit") }
            Button { Task { await backend.simulateFinishedElsewhere(requestId: "req-note-group-5") } } label: { Text(verbatim: "Finish") }
            Button { Task { await sample() } } label: { Text(verbatim: "Sample") }
                .accessibilityValue(Text(verbatim: reading))
        }
        .buttonStyle(.bordered)
    }

    private func arm() {
        let window = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows).first(where: \.isKeyWindow)!
        guard armed.isEmpty, store.noteVisit?.members.map(\.requestId) == ["req-note-group-1"] else {
            armed = "missed initial membership"
            return
        }
        let mark = probe.arm(in: window, identifier: fieldID, selection: NSRange(location: 1, length: 3)) ?? "missing original responder or composition"
        armed = [mark, probe.inputLanguage].compactMap { $0 }.joined(separator: ";")
    }

    private func sample() async {
        let members = store.noteVisit!.members
        let picker = store.projectPicker(for: store.noteVisit!.id)!
        let owner = members.first { store.todoPicker(for: $0) === picker }!
        let adds = await backend.todoOps.filter { $0.op == "add" }.compactMap(\.text)
        reading = [
            members.map(\.requestId).joined(separator: ","),
            probe.sample ?? "lost responder or composition",
            picker.addFocused ? owner.requestId : "-",
            String(picker.draftClearSerial),
            adds.joined(separator: "|")
        ].joined(separator: ";")
    }
}
#endif

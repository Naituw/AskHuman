import SwiftUI
import AHCore
import AHProtocol

/// The todos the message being drawn links to and the Mac they are on (docs/specs/todo-collaboration.md D7, D8). Set
/// where a request or an exchange of the history is shown; a link to a todo found without it opens nothing.
private struct TodoRefsKey: EnvironmentKey {
    static let defaultValue: TodoRefs? = nil
}

extension EnvironmentValues {
    var todoRefs: TodoRefs? {
        get { self[TodoRefsKey.self] }
        set { self[TodoRefsKey.self] = newValue }
    }
}

extension View {
    /// Tells the links of the messages below which Mac their todos are on, and how each stands.
    func todoLinks(macId: String, refs: [RefView]) -> some View {
        environment(\.todoRefs, TodoRefs(macId: macId, refs: refs))
    }
}

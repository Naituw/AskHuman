import SwiftUI
import AHCore
import AHProtocol

/// The Mac and pinned `RefView` sidecars for the message being drawn (`docs/specs/agent-refs.md` §3, §7).
/// Markdown views read this alongside live `AppStore` agents so chips track live titles and states without
/// causing unrelated screens to re-render when `AppStore.agents` changes.
struct AgentRefContext: Equatable, Sendable {
    let macId: String
    let refs: [RefView]

    var hasAgentSidecars: Bool {
        refs.contains { $0.kind == "agent" }
    }
}

private struct AgentRefContextKey: EnvironmentKey {
    static let defaultValue: AgentRefContext? = nil
}

extension EnvironmentValues {
    var agentRefContext: AgentRefContext? {
        get { self[AgentRefContextKey.self] }
        set { self[AgentRefContextKey.self] = newValue }
    }
}

extension View {
    /// Tells the links of the messages below which Mac their referenced Agent sessions belong to,
    /// along with the message's pinned `RefView` sidecars.
    func agentLinks(macId: String, refs: [RefView]) -> some View {
        environment(\.agentRefContext, AgentRefContext(macId: macId, refs: refs))
    }
}

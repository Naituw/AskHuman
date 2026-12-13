import SwiftUI
import AHProtocol

extension EnvironmentValues {
    @Entry var chipContentMinHeight: CGFloat?
}

/// A small rounded label: a count, a flag or a status. It keeps to one line and shortens its text
/// when the space runs out, so a long label (a tool name, a command) never widens the row it is in.
struct Chip: View {
    static let agentSize: CGFloat = 16
    @Environment(\.chipContentMinHeight) private var contentMinHeight

    let label: Text
    var systemImage: String?
    var agent: AgentRef?
    var tint: Color = .secondary

    var fill: Color?

    init(text: LocalizedStringKey, systemImage: String? = nil, tint: Color = .secondary, fill: Color? = nil,
         agent: AgentRef? = nil) {
        self.agent = agent
        label = Text(text)
        self.systemImage = systemImage
        self.tint = tint
        self.fill = fill
    }

    /// A label that is shown exactly as given (not looked up, not read as Markdown).
    init(verbatim: String, systemImage: String? = nil, tint: Color = .secondary, fill: Color? = nil) {
        label = Text(verbatim: verbatim)
        self.systemImage = systemImage
        self.tint = tint
        self.fill = fill
    }

    var body: some View {
        HStack(spacing: 3) {
            if let agent {
                AgentBadge(agent: agent, size: Self.agentSize)
            } else if let systemImage {
                Image(systemName: systemImage).imageScale(.small)
            }
            label
                .lineLimit(1)
                .truncationMode(.tail)
        }
        .fixedSize(horizontal: false, vertical: true)
        // Next to a greedy sibling the chip keeps its own width and the sibling gives way.
        .layoutPriority(1)
        .font(.caption2.weight(.medium))
        .foregroundStyle(tint)
        .frame(minHeight: contentMinHeight)
        .padding(.horizontal, 6)
        .padding(.vertical, 2.5)
        .background((fill ?? tint).opacity(0.12), in: Capsule())
    }
}

/// A filled dot with a status color.
struct StatusDot: View {
    let color: Color

    var body: some View {
        Circle().fill(color).frame(width: 8, height: 8)
    }
}

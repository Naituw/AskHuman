import SwiftUI

extension EnvironmentValues {
    @Entry var cardOverlay: Color?
}

extension View {
    /// A rounded grouped-background card, the building block of the forms.
    func card(padding: CGFloat = 14, tint: Color? = nil) -> some View {
        let shape = RoundedRectangle(cornerRadius: 16, style: .continuous)
        let overlay = tint?.opacity(0.09)
        return self
            .environment(\.cardOverlay, overlay)
            .padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background {
                shape.fill(Color(.secondarySystemGroupedBackground))
                    .overlay {
                        if let tint, let overlay {
                            shape.fill(overlay)
                            shape.strokeBorder(tint.opacity(0.24))
                        }
                    }
            }
    }
}

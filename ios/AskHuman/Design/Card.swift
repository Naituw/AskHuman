import SwiftUI

extension View {
    /// A rounded grouped-background card, the building block of the forms.
    func card(padding: CGFloat = 14, tint: Color? = nil) -> some View {
        let shape = RoundedRectangle(cornerRadius: 16, style: .continuous)
        return self
            .padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background {
                shape.fill(Color(.secondarySystemGroupedBackground))
                    .overlay {
                        if let tint {
                            shape.fill(tint.opacity(0.09))
                            shape.strokeBorder(tint.opacity(0.24))
                        }
                    }
            }
    }
}

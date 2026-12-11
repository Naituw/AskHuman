import SwiftUI
import AHProtocol

struct HistoryNoteReceived: View {
    var body: some View {
        Label("note.received", systemImage: "checkmark")
            .font(.caption.weight(.semibold))
            .foregroundStyle(NoteAppearance.ink)
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(Color.teal.opacity(0.14), in: Capsule())
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text("note.received"))
    }
}

struct HistoryNoteReply<Details: View>: View {
    let text: String
    var delivery: SessionNoteReply.Delivery?
    var expanded = true
    var textFont: Font = .body
    @ViewBuilder let details: () -> Details

    var deliveryLabel: String? { route ?? delivery?.rawValue }

    private var route: String? {
        switch delivery {
        case .interject: return String(localized: "Interjected")
        case .wake: return String(localized: "Woke the Agent")
        case .unknown, nil: return nil
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text("Your reply").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                if let route {
                    Chip(verbatim: route, tint: NoteAppearance.ink)
                } else if case .unknown(let value) = delivery {
                    Text(verbatim: value).font(.caption).foregroundStyle(.secondary)
                }
            }
            if !text.isEmpty {
                if expanded {
                    FindableText(text: text).font(textFont).textSelection(.enabled)
                } else {
                    Text(verbatim: text).font(textFont).lineLimit(2)
                }
            }
            details()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

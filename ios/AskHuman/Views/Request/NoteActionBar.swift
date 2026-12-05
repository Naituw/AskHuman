import SwiftUI
import UIKit
import AHCore

enum NoteAppearance {
    static let ink = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.53, green: 0.83, blue: 0.90, alpha: 1)
            : UIColor(red: 0.08, green: 0.39, blue: 0.46, alpha: 1)
    })
}

enum AwayAppearance {
    static let ink = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0xf7/255, green: 0xc2/255, blue: 0x7a/255, alpha: 1)
            : UIColor(red: 0xb3/255, green: 0x62/255, blue: 0x0a/255, alpha: 1)
    })
    static let tint = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0xf2/255, green: 0xa7/255, blue: 0x4a/255, alpha: 1)
            : UIColor(red: 0xe8/255, green: 0x91/255, blue: 0x2d/255, alpha: 1)
    })
}

extension AgentNote {
    var noteLabel: LocalizedStringKey { LocalizedStringKey(noteTitle.key) }
    var noteMessageLabel: LocalizedStringKey { LocalizedStringKey(noteMessageTitle.key) }
    var noteSymbol: String { awayReport ? "moon" : "envelope" }
    var noteInk: Color { awayReport ? AwayAppearance.ink : NoteAppearance.ink }
    var noteTint: Color { awayReport ? AwayAppearance.tint : .teal }
    var noteChipFill: Color? { awayReport ? AwayAppearance.tint : nil }

    var noteChip: Chip { Chip(text: noteLabel, systemImage: noteSymbol, tint: noteInk, fill: noteChipFill) }
}

struct NoteActionBar: View {
    let annotationCount: Int
    let uploadProgress: Double?
    let isPreparingAttachments: Bool
    let finishesReply: Bool
    let isAll: Bool
    let action: AnswerComposer.NoteAction
    let allowsAnnotations: Bool
    let busy: Bool
    let ended: Bool
    let connection: RequestConnection
    let onPress: () -> Void
    let onAnnotations: () -> Void

    var body: some View {
        VStack(spacing: 8) {
            if let progress = uploadProgress {
                ProgressView(value: progress).progressViewStyle(.linear)
            }
            GlassGroup(spacing: 8) {
                if BottomBar.floats {
                    ButtonRow { buttons }
                } else {
                    HStack(spacing: ButtonRow.spacing) { buttons }
                }
            }
            // The row is as tall as its buttons, not as tall as the room the bar is offered (as in `SendBar`).
            .fixedSize(horizontal: false, vertical: true)
            .annotationBadge(count: annotationCount, dimmed: !allowsAnnotations)
        }
        .pageMargins()
        // The floating bar has no padding above its controls: a button on a `safeAreaBar` takes every tap on the
        // bar's own frame in its column, padding included (the system styles do, and so does a style that draws
        // a shape), so a tap meant for the card above, up to 10 pt over the button, would press it. The gap
        // above is the page's: its content ends that much higher (`SessionRequestPage`). The classic bar keeps its padding.
        .padding(.top, BottomBar.floats ? 0 : 10)
        .padding(.bottom, 10)
        .classicBarBacking()
    }

    @ViewBuilder
    private var buttons: some View {
        if annotationCount > 0 {
            AnnotationBarButton(count: annotationCount, action: onAnnotations)
                .disabled(!allowsAnnotations || busy || ended)
                .opacity(allowsAnnotations ? 1 : 0.5)
        }
        primaryButton
            .disabled(ended || busy || (!finishesReply && (connection != .ready || isPreparingAttachments)))
            .accessibilityIdentifier(finishesReply ? "note-reply-done" : "note-action")
    }

    @ViewBuilder
    private var primaryButton: some View {
        // "Received" and "All received" are the quiet button (nothing to say); only a reply makes it solid.
        if action == .received && !finishesReply {
            Button(action: onPress) { buttonLabel }
                .buttonStyle(NoteReceivedStyle())
        } else {
            Button(action: onPress) { buttonLabel }
                .barPrimaryButton()
        }
    }

    private var buttonLabel: some View {
        HStack(spacing: 6) {
            if busy { ProgressView().controlSize(.small) }
            Text(title)
                .font(.headline)
                .lineLimit(1)
                .minimumScaleFactor(0.7)
        }
        .frame(maxWidth: .infinity, maxHeight: BottomBar.floats ? .infinity : nil)
    }

    private var title: String {
        if finishesReply { return String(localized: "Done") }
        switch action {
        case .received where isAll: return String(localized: "All received")
        case .received: return String(localized: "note.received", defaultValue: "Received")
        case .interject: return String(localized: "Interject")
        case .wake: return String(localized: "Wake")
        }
    }
}

private struct NoteReceivedStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, 14)
            .frame(minHeight: BottomBar.rowHeight)
            .foregroundStyle(NoteAppearance.ink)
            .background {
                Capsule().fill(Color(.secondarySystemGroupedBackground))
                    .overlay { Capsule().fill(Color.teal.opacity(configuration.isPressed ? 0.28 : 0.16)) }
            }
            .overlay { Capsule().strokeBorder(Color.teal.opacity(0.38)) }
            .contentShape(Capsule())
            .opacity(enabled ? 1 : 0.55)
    }
}

import SwiftUI
import AHCore
import AHProtocol

/// The message field at the bottom of a working Agent's page.
struct InterjectBar: View {
    let composer: InterjectComposer
    var onSend: () -> Void

    @State private var focused = false
    @State private var dropHighlight = DropHighlightState()

    private var limitReachedMessage: String {
        BackendError.invalid("At most \(Wire.maxReplyAttachments) attachments per message.").userMessage
    }

    private var attachmentIntake: AttachmentIntake {
        AttachmentIntake(
            state: composer.attachmentPreparation,
            remaining: { Wire.maxReplyAttachments - composer.attachments.count },
            isEnabled: { !composer.isDraftLocked },
            preparationChanged: { id, active in composer.setAttachmentPreparation(id, active: active) }
        ) { name, mime, data, isImage in
            try composer.addAttachment(name: name, mime: mime, data: data, isImage: isImage)
        }
    }

    private var attachmentBridge: CaretAttachmentBridge {
        CaretAttachmentBridge(
            intake: attachmentIntake,
            highlight: dropHighlight,
            limitReachedMessage: limitReachedMessage
        )
    }

    var body: some View {
        @Bindable var composer = composer
        let preparing = composer.attachmentPreparation.working
        GlassGroup(spacing: 4) {
            VStack(spacing: 8) {
                if BottomBar.floats {
                    // The files and their upload are one panel of glass: on their own they would sit straight on
                    // the content that scrolls by underneath.
                    if !composer.attachments.isEmpty || composer.uploadProgress != nil || preparing {
                        VStack(spacing: 8) {
                            attachmentRows
                            uploadProgress
                            preparationProgress
                        }
                        .barPanel()
                    }
                } else {
                    attachmentRows
                    uploadProgress
                    preparationProgress
                }
                HStack(alignment: .bottom, spacing: BottomBar.floats ? 8 : 6) {
                    AttachmentMenu(remaining: Wire.maxReplyAttachments - composer.attachments.count, identifier: "interject-attach", compact: true, retainedPreparation: composer.attachmentPreparation, showsProblemAlert: false, preparationChanged: { id, active in
                        composer.setAttachmentPreparation(id, active: active)
                    }) { name, mime, data, isImage in
                        try composer.addAttachment(name: name, mime: mime, data: data, isImage: isImage)
                    }
                    .disabled(!composer.canAttachMore || composer.isDraftLocked)
                    CaretTextView(
                        placeholder: String(localized: "Message to the Agent"),
                        text: $composer.text,
                        focused: $focused,
                        lines: 1...5,
                        identifier: "interject-field",
                        attachmentBridge: attachmentBridge
                    )
                    .barFieldBox(focus: $focused)
                    .disabled(composer.isDraftLocked)
                    BarSendButton(label: "Send message", identifier: "interject-send", sending: composer.isSending) {
                        focused = false
                        onSend()
                    }
                    .disabled(!composer.canSend)
                }
                if composer.trimmedText.count > InterjectComposer.maxChars - 1_000 {
                    Text("\(composer.trimmedText.count) / \(InterjectComposer.maxChars)")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(composer.overLimit ? Color.red : Color.secondary)
                        .barStatusChip(compact: true)
                        .frame(maxWidth: .infinity, alignment: .trailing)
                }
            }
            .overlay {
                AttachmentDropHighlight(active: dropHighlight.isTargeted, cornerRadius: BottomBar.floats ? 24 : 18)
                    .padding(-4)
            }
        }
        .pageMargins(fallback: BottomBar.floats ? 16 : 12)
        // Keep zero top padding on floating bars so `safeAreaBar` does not steal taps above controls.
        .padding(.top, BottomBar.floats ? 0 : 8)
        .padding(.bottom, 8)
        .classicBarBacking(hairline: false)
        .attachmentDropSurface(intake: attachmentIntake, highlight: dropHighlight, zone: "interject-bar", limitReachedMessage: limitReachedMessage)
        .attachmentProblemAlert(for: composer.attachmentPreparation)
    }

    @ViewBuilder
    private var attachmentRows: some View {
        if !composer.attachments.isEmpty {
            VStack(spacing: 6) {
                ForEach(composer.attachments) { attachment in
                    ReplyAttachmentRow(attachment: attachment, url: composer.url(of: attachment)) {
                        composer.removeAttachment(id: attachment.id)
                    }
                    .disabled(composer.isDraftLocked)
                }
            }
        }
    }

    @ViewBuilder
    private var preparationProgress: some View {
        let state = composer.attachmentPreparation
        if state.working {
            AttachmentPreparationView(preparation: AttachmentPreparation(status: state.status, fraction: state.fraction, cancel: { state.cancel() }))
        }
    }

    @ViewBuilder
    private var uploadProgress: some View {
        if let progress = composer.uploadProgress {
            ProgressView(value: progress)
                .accessibilityLabel("Uploading attachments")
        }
    }
}

import SwiftUI
import AHCore
import AHProtocol
import AHStore

extension Error {
    /// A sentence for the user (the engine's errors are English constants for logs and tests).
    var userMessage: String {
        if let video = self as? VideoAttachmentError {
            switch video {
            case .unreadable: return String(localized: "This video could not be read or prepared. Choose another video.")
            case .cannotFit: return String(localized: "This video may exceed 10 MB after compression. Trim it before attaching.")
            case .compressionFailed: return String(localized: "The video could not be compressed. Try a shorter video.")
            }
        }
        guard let error = self as? BackendError else { return localizedDescription }
        switch error {
        case .macOffline: return String(localized: "The computer is offline. Your draft is kept. Try again when it is back.")
        case .unknownRequest: return String(localized: "This request is no longer available.")
        case .unknownMac: return String(localized: "This computer is no longer paired.")
        case .tooLarge: return String(localized: "That file is too large (limit 10 MB).")
        case .invalid(let reason): return reason
        case .timedOut: return String(localized: "The computer did not answer in time.")
        case .cancelled: return String(localized: "Cancelled.")
        case .unavailable(let reason): return reason
        case .rejected(let reason): return Self.rejectionMessage(reason)
        }
    }

    /// The short codes a Mac gives when it refuses a message to an Agent.
    private static func rejectionMessage(_ reason: String) -> String {
        switch reason {
        case "idleUnsupported": String(localized: "This session cannot receive messages while idle. Continue it in the original Agent.")
        case "nativeUnavailable": String(localized: "The original Agent is unavailable or does not support this action.")
        case "controlStarting": String(localized: "A message is waiting for the Agent to start.")
        case "stateChanged", "resultChanged": String(localized: "The session has changed. Refresh its state before continuing.")
        case "notWorking": String(localized: "The Agent is not working right now. Messages can only be sent while it works.")
        case "unsupported": String(localized: "This Agent cannot receive messages from this device.")
        case "ended": String(localized: "This session has ended.")
        case "notFound": String(localized: "The computer no longer has this session.")
        case "empty": String(localized: "There is nothing to send.")
        case "tooLong": String(localized: "That message is too long.")
        case "attachment": String(localized: "An attachment could not be used. Remove it and try again.")
        case "desktopDisconnected": String(localized: "Codex Desktop is disconnected. Open the chat on your computer and try again.")
        case "desktopSendFailed": String(localized: "Codex Desktop could not accept the message. Your draft is kept; try again.")
        case "terminalUnavailable": String(localized: "The terminal of this session could not be used, so nothing was sent.")
        case "terminalNotReady": String(localized: "The Agent’s terminal input box is not ready right now, so nothing was sent.")
        case "terminalDraft": String(localized: "The terminal’s input box has an unsent draft, so nothing was sent to avoid overwriting it.")
        case "terminalRefusedText": String(localized: "This message cannot be typed into the terminal as it is, so nothing was sent.")
        case "terminalLeftover": String(localized: "The message was typed into the terminal’s input box, but it could not be sent or cleared. Check the terminal before sending another message.")
        case "queueChanged": String(localized: "The queued message changed or was already read by the Agent while you were editing, so nothing was sent.")
        case "silent": String(localized: "This session is silent and cannot receive queued messages.")
        case "desktopUnknown", "controlUnknown", "conflict", "interrupted": String(localized: "The message may have been sent. Check the original chat before sending another message.")
        default: String(localized: "The computer refused it (\(reason)).")
        }
    }
}

extension MacLink {
    var title: LocalizedStringKey {
        switch self {
        case .online: "Connected"
        case .connecting: "Connecting…"
        case .macOffline: "Computer offline"
        case .brokerDown: "Broker unreachable"
        }
    }

    var color: Color {
        switch self {
        case .online: .green
        case .connecting: .orange
        case .macOffline: .gray
        case .brokerDown: .red
        }
    }
}

extension HistoryEntry {
    var outcomeTitle: String {
        isNoteReceivedOnly ? String(localized: "note.received", defaultValue: "Received") : outcome.title(by: by)
    }

    var outcomeColor: Color {
        isNoteReceivedOnly ? NoteAppearance.ink : outcome.color
    }

    var outcomeSymbol: String {
        outcome.symbol
    }
}

extension HistoryOutcome {
    func title(by: String?) -> String {
        switch self {
        case .answered: String(localized: "Answered")
        case .cancelled: String(localized: "Cancelled")
        case .expired: String(localized: "Expired")
        case .answeredElsewhere:
            by.map { String(localized: "Answered on \($0)") } ?? String(localized: "Answered elsewhere")
        case .dismissed: String(localized: "Dismissed")
        case .ended: String(localized: "Ended")
        }
    }

    var color: Color {
        switch self {
        case .answered: .green
        case .cancelled, .dismissed: .orange
        case .expired, .ended: .gray
        case .answeredElsewhere: .blue
        }
    }

    var symbol: String {
        switch self {
        case .answered: "checkmark.circle.fill"
        case .cancelled, .dismissed: "xmark.circle.fill"
        case .expired: "clock.badge.xmark.fill"
        case .answeredElsewhere: "arrow.triangle.branch"
        case .ended: "flag.checkered"
        }
    }
}

extension ByteCountFormatStyle {
    static var file: ByteCountFormatStyle { .init(style: .file) }
}

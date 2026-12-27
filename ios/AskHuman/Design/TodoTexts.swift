import SwiftUI
import AHCore
import AHProtocol

// What the Todos tab says. The words follow the desktop's todo window (`src/i18n`), so a phone and a Mac
// call the same thing by the same name.

extension TodoNotice {
    /// One sentence for the capsule that shows for a moment.
    var message: String {
        switch self {
        case .changedElsewhere: String(localized: "That todo was already handled elsewhere. The list is up to date now.")
        case .refused(let reason): Self.refusal(reason)
        case .notSaved: String(localized: "The computer could not save that.")
        case .offline: String(localized: "The computer is offline. Try again when it is back.")
        case .unconfirmed: String(localized: "The computer did not confirm that. The list shows what it has now.")
        }
    }

    private static func refusal(_ reason: String) -> String {
        switch reason {
        case "empty": String(localized: "There is nothing to add.")
        case "tooLong": String(localized: "That todo is too long.")
        case "unknownProject", "notFound": String(localized: "This project is no longer there.")
        default: String(localized: "The computer refused it (\(reason)).")
        }
    }
}

extension TodoSyncLine {
    /// The status line of an iCloud source.
    @ViewBuilder
    var text: some View {
        switch self {
        case .notYet: Text("Waiting for the first sync")
        case .synced(let date):
            HStack(spacing: 4) {
                Text("Synced ·")
                RelativeTimeText(date: date)
            }
        case .syncing: Text("Syncing…")
        case .waiting(let count): Text("Offline · \(count) waiting to upload")
        case .notSignedIn: Text("Not signed in to iCloud")
        case .accountChanged: Text("Apple ID changed")
        case .zoneMissing: Text("iCloud data was cleared")
        case .quota: Text("iCloud storage is full")
        case .helperNotRunning: Text("Sync helper is not running")
        case .helperIncompatible: Text("Sync helper cannot use iCloud")
        case .helperUnsupported: Text("Sync helper not installed")
        }
    }

    var symbol: String {
        switch self {
        case .synced: "checkmark.icloud"
        case .syncing, .notYet: "arrow.triangle.2.circlepath.icloud"
        case .waiting: "icloud.slash"
        default: "exclamationmark.icloud"
        }
    }
}

extension TodoSourceChoice {
    var titleText: Text {
        switch source {
        case .icloud: Text("iCloud")
        case .mac: Text(verbatim: title ?? "")
        }
    }

    var subtitleText: Text? {
        switch (source, availability) {
        case (.icloud, .noSync): Text("No Mac has iCloud sync on")
        case (.icloud, _): members.isEmpty ? Text("All your synced todos") : Text(verbatim: membersLine)
        case (.mac, .offline): Text("Offline")
        case (.mac, .needsUpdate): Text("Needs an update")
        case (.mac, .available): syncs ? Text("Online · iCloud sync on") : Text("Online")
        case (.mac, .noSync): nil
        }
    }

    /// The Macs iCloud is made of, which have no entries of their own: "MacBook Pro · Mac Studio (offline)".
    private var membersLine: String {
        members.map { $0.online ? $0.name : String(localized: "\($0.name) (offline)") }.joined(separator: " · ")
    }

    var symbol: String {
        switch source {
        case .icloud: "icloud"
        case .mac: "desktopcomputer"
        }
    }

    /// Whether choosing it can show anything.
    var isChoosable: Bool {
        switch availability {
        case .available, .offline: true
        case .needsUpdate, .noSync: false
        }
    }
}

extension TodoSection {
    /// The heading of a group of projects: the Todos tab and the project choice of the developer mode name
    /// their groups alike. `macName` is the Mac of a group of projects that are only on one Mac.
    func title(macName: String?) -> Text {
        switch kind {
        case .withTodos: Text("Todo projects")
        case .synced: Text("Synced with iCloud")
        case .recent: Text("Recent projects")
        case .empty: Text("No todos yet")
        case .localOnly: Text("Only on \(macName ?? String(localized: "this computer"))")
        }
    }
}

extension TodoActivity {
    /// The colors of the Agents tab: orange waits for you, green is at work, gray is idle.
    var color: Color {
        switch self {
        case .waiting: .orange
        case .working: .green
        case .idle: .gray
        }
    }

    /// What a screen reader says about the dot.
    var label: Text {
        switch self {
        case .waiting: Text("An Agent is waiting for you here")
        case .working: Text("An Agent is working here")
        case .idle: Text("An Agent is idle here")
        }
    }
}

/// What an empty Todos tab tells, for a source that cannot be shown.
struct TodoFailureTexts {
    var title: LocalizedStringKey
    var detail: Text
    var symbol: String
    var canRetry: Bool

    init(_ failure: TodoFailure, name: String?) {
        let who = name ?? String(localized: "Your computer")
        switch failure {
        case .noMacs:
            title = "No computer paired"
            detail = Text("Add a computer to see its todos here.")
            symbol = "desktopcomputer"
            canRetry = false
        case .offline:
            title = "Computer not reachable"
            detail = Text("\(who) is not reachable. Its todos show up here when it is back.")
            symbol = "desktopcomputer.trianglebadge.exclamationmark"
            canRetry = false
        case .timedOut:
            title = "The computer did not answer"
            detail = Text("Pull down to try again.")
            symbol = "hourglass"
            canRetry = true
        case .needsUpdate:
            title = "This computer needs an update"
            detail = Text("Update AskHuman on \(who) to manage its todos from this device.")
            symbol = "arrow.down.app"
            canRetry = false
        case .noSyncMac(let anyOnline):
            if anyOnline {
                title = "iCloud sync is off"
                detail = Text("None of your online Macs sync their todos through iCloud. Turn on sync in AskHuman Settings on a Mac, or choose a computer above.")
            } else {
                title = "Your computers are not reachable"
                detail = Text("iCloud todos are served by a Mac that has sync on. Bring one online, or choose a computer above.")
            }
            symbol = "icloud.slash"
            canRetry = false
        case .other(let reason):
            title = "Could not load todos"
            detail = Text(verbatim: reason)
            symbol = "exclamationmark.triangle"
            canRetry = true
        }
    }
}

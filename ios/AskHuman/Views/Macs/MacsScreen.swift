import SwiftUI
import UserNotifications
import AHCore
import AHProtocol
import AHStore

/// The Macs tab: paired Macs, adding one, and the app's settings.
struct MacsScreen: View {
    @Binding var showPairing: Bool
    /// The Mac whose page is open: pushed over the list on a phone, beside it in a wide window. Both ends
    /// read it from here, so a window that changes from one to the other keeps what was open.
    @State private var opened: String?

    var body: some View {
        ColumnsOrStack {
            MacsColumns(showPairing: $showPairing, opened: $opened)
        } stack: {
            NavigationStack(path: Binding(get: { opened.map { [$0] } ?? [] }, set: { opened = $0.last })) {
                MacsList(showPairing: $showPairing)
                    .awayStrip()
                    .navigationDestination(for: String.self) { id in
                        MacDetailScreen(macId: id).prefersToolbarItemsOverTabBar()
                    }
                    .prefersToolbarItemsOverTabBar()
            }
        }
    }
}

/// A wide window: the Macs and the settings on the left, and on the right the Mac that was picked.
private struct MacsColumns: View {
    @Environment(AppStore.self) private var store
    @Binding var showPairing: Bool
    @Binding var opened: String?

    var body: some View {
        let mac = opened.flatMap { id in store.macs.first { $0.id == id } }
        ListDetailColumns(opened: mac?.id) {
            MacsList(showPairing: $showPairing, selection: $opened)
                .awayStrip()
        } detail: {
            if let mac {
                MacDetailScreen(macId: mac.id)
                    // Each Mac has its own page: what was being typed on one is not carried to the next.
                    .id(mac.id)
            } else {
                DetailPlaceholder(
                    title: "Select a computer", symbol: "desktopcomputer",
                    message: "Pick one from the list to see how it is doing and to manage it."
                )
            }
        }
        // A Mac that was unpaired is no longer the one that is open.
        .onChange(of: mac == nil, initial: true) { _, gone in
            if gone, opened != nil { opened = nil }
        }
    }
}

private struct MacsList: View {
    @Environment(AppStore.self) private var store
    @Binding var showPairing: Bool
    /// Set where the list is the left column of two: a Mac is picked, not pushed.
    var selection: Binding<String?>?
    @State private var confirmForget = false
    @State private var deviceName = DeviceName.current
    @State private var deviceIconOverride = DeviceIconPreference.override

    var body: some View {
        @Bindable var store = store
        let counts = store.inboxRowCountsByMac
        List {
            Section {
                ForEach(store.macs) { mac in
                    row(mac, pendingCount: counts[mac.id, default: 0])
                        .accessibilityIdentifier("mac-row-\(mac.id)")
                }
                Button {
                    showPairing = true
                } label: {
                    Label("Add a computer", systemImage: "plus.circle.fill")
                }
                .accessibilityIdentifier("add-mac")
            } header: {
                Text("Paired computers")
            } footer: {
                if store.macs.isEmpty { Text("No computer is paired yet.") }
            }

            Section("Notifications") {
                NotificationRow()
            }

            Section {
                // It moves the page on in two cases (docs/specs/ios-answer-flow.md §3.8): after a send, and when the request
                // being read ends somewhere else. The line under the label says both.
                Toggle(isOn: $store.autoAdvance) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Open the next request automatically")
                        Text("Opens it after you send an answer, and a few seconds after the request you are reading ends somewhere else.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                }
                .accessibilityIdentifier("auto-advance-toggle")
                LabeledContent("This device's name") {
                    TextField("Name", text: $deviceName)
                        .multilineTextAlignment(.trailing)
                        .submitLabel(.done)
                        .onSubmit { saveDeviceName() }
                }
                DeviceIconMenuRow(
                    title: "This device's icon",
                    selected: deviceIconOverride,
                    defaultIcon: DeviceIconPreference.detected,
                    defaultBadge: String(localized: "Detected"),
                    fallback: DeviceIconPreference.detected
                ) { chosen in
                    deviceIconOverride = chosen
                    DeviceIconPreference.override = chosen
                    Task { await store.setDeviceIcon(DeviceIconPreference.current.rawValue) }
                }
                .accessibilityIdentifier("this-device-icon-picker")
            } header: {
                Text("General")
            } footer: {
                Text("Computers you pair with from now on will show this name for this device.")
            }

            Section {
                Toggle("Developer mode", isOn: $store.developerMode)
                    .accessibilityIdentifier("developer-mode-toggle")
            } header: {
                Text("Developer")
            } footer: {
                Text("Puts a button above every screen. Press and hold it, then slide to a shortcut and let go. Drag it to move it.")
            }

            if !store.brokerMacs.isEmpty { TrafficSection() }

            Section {
                LabeledContent("Version", value: Self.version)
                Link("Privacy Policy", destination: Self.privacyURL)
                    .accessibilityIdentifier("privacy-policy")
                Link("Beta setup guide", destination: Self.betaGuideURL)
                    .accessibilityIdentifier("beta-setup-guide")
                if let host = store.state.brokerHost {
                    LabeledContent("Broker", value: host)
                }
                if store.hasPairedMacs || store.state.brokerHost != nil {
                    Button("Forget all pairings", role: .destructive) { confirmForget = true }
                }
            } header: {
                Text("About")
            }
        }
        // The list of a column is a sidebar by default: the settings keep the cards they have on a phone.
        .listStyle(.insetGrouped)
        .navigationTitle("Computers")
        .confirmationDialog("Forget all pairings?", isPresented: $confirmForget, titleVisibility: .visible) {
            Button("Forget all pairings", role: .destructive) { Task { await store.forgetAll() } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("This removes all paired computers and the broker account from this device. Your computers are notified, and you can pair again at any time. Usage already recorded this month is kept.")
        }
        .onChange(of: deviceName) { _, _ in }
        .onDisappear { saveDeviceName() }
        // The usage section is part of this page. The Macs do not send their records on every session, so they are asked
        // when the page opens, and again when one of them becomes ready while it is open.
        .task(id: store.brokerMacs.filter { $0.link == .online && $0.caps.trafficUsage }.map(\.id)) {
            await store.refreshTraffic()
        }
    }

    @ViewBuilder
    private func row(_ mac: MacState, pendingCount: Int) -> some View {
        let content = MacRow(mac: mac, pendingCount: pendingCount)
        if let selection {
            content
                .pickable(picked: selection.wrappedValue == mac.id) { selection.wrappedValue = mac.id }
        } else {
            NavigationLink(value: mac.id) { content }
        }
    }

    private func saveDeviceName() {
        DeviceName.current = deviceName
        Task { await store.setDeviceName(DeviceName.current) }
    }



    private static var version: String {
        let info = Bundle.main.infoDictionary
        let short = info?["CFBundleShortVersionString"] as? String ?? "0"
        let build = info?["CFBundleVersion"] as? String ?? "0"
        return "\(short) (\(build))"
    }

    private static var privacyURL: URL {
        URL(string: "https://naituw.github.io/AskHuman/" + (usesChinese ? "privacy-zh/" : "privacy/"))!
    }

    private static var betaGuideURL: URL {
        URL(string: "https://naituw.github.io/AskHuman/" + (usesChinese ? "beta-zh/" : "beta/"))!
    }

    private static var usesChinese: Bool { Bundle.main.preferredLocalizations.first?.hasPrefix("zh") == true }
}

private struct MacRow: View {
    let mac: MacState
    let pendingCount: Int

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: mac.effectiveIcon.sfSymbol)
                .font(.title3)
                .foregroundStyle(.white)
                .frame(width: 38, height: 38)
                .background(Color.accentColor.gradient, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            VStack(alignment: .leading, spacing: 3) {
                Text(mac.name)
                    .font(.headline)
                    .lineLimit(1)
                HStack(spacing: 6) {
                    StatusDot(color: mac.isUpdating ? .secondary : mac.link.color)
                    Group {
                        if mac.isUpdating { Text("Updating…") }
                        else if mac.update == "pending" { Text("Update pending") }
                        else { Text(mac.link.title) }
                    }
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    if mac.away?.muteAll == true {
                        Text("·").foregroundStyle(.secondary)
                        Text("AskHuman paused").foregroundStyle(AwayStyle.paused)
                    } else if mac.away?.global != nil {
                        Text("·").foregroundStyle(.secondary)
                        Text("Away").foregroundStyle(AwayStyle.tint)
                    } else if mac.link != .online, let seen = mac.lastSeenAt {
                        Text("· last seen \(Text(seen, style: .relative)) ago")
                    }
                }
                .font(.footnote)
                .foregroundStyle(.secondary)
                .lineLimit(1)
            }
            Spacer(minLength: 0)
            if pendingCount > 0 {
                Text("\(pendingCount)")
                    .font(.footnote.weight(.semibold))
                    .padding(.horizontal, 8)
                    .padding(.vertical, 2)
                    .background(Color.accentColor.opacity(0.15), in: Capsule())
            }
        }
        .padding(.vertical, 2)
    }
}

private struct NotificationRow: View {
    @Environment(AppStore.self) private var store
    @Environment(PushCoordinator.self) private var push
    @State private var saveFailed = false

    var body: some View {
        Toggle(isOn: Binding(
            get: { push.urgentNotifications },
            set: { enabled in
                do { try push.setUrgentNotifications(enabled) }
                catch { saveFailed = true }
            }
        )) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Urgent notifications")
                Text("Questions and permission requests from all paired computers can break through Sleep or Do Not Disturb when Time Sensitive Notifications are allowed. Silent mode still mutes sounds.")
                    .font(.footnote).foregroundStyle(.secondary)
            }
        }
        .accessibilityIdentifier("urgent-notifications")
        .alert("Could not save", isPresented: $saveFailed) {
            Button("OK", role: .cancel) {}
        } message: {
            Text("Your notification settings haven’t changed.")
        }

        switch push.authorization {
        case .authorized:
            LabeledContent("Notifications") {
                HStack(spacing: 6) {
                    StatusDot(color: statusColor)
                    Text(statusText)
                }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("push-status")
            }
            LabeledContent("Time Sensitive Notifications") {
                switch push.timeSensitiveSetting {
                case .enabled: Text("On")
                case .disabled: Text("Off")
                case .notSupported: Text("Not supported")
                @unknown default: Text("Unknown")
                }
            }
            .accessibilityIdentifier("time-sensitive-status")
            if push.soundSetting == .disabled {
                Label("Notification sounds are off", systemImage: "speaker.slash")
                    .font(.footnote).foregroundStyle(.secondary)
            }
            if push.urgentNotifications {
                Text("In Settings → Focus → Sleep or Do Not Disturb → Apps, allow Time Sensitive Notifications. This also lets them through from other apps.")
                    .font(.footnote).foregroundStyle(.secondary)
            }
            Button("Open Settings") { push.openSystemSettings() }
        case .notDetermined, .unknown:
            VStack(alignment: .leading, spacing: 8) {
                Text("Turn on notifications so a new question reaches you even when AskHuman is closed.").font(.footnote).foregroundStyle(.secondary)
                Button("Turn on notifications") { Task { await push.requestAuthorization() } }
            }
        case .denied:
            VStack(alignment: .leading, spacing: 8) {
                Label("Notifications are off for AskHuman", systemImage: "bell.slash.fill").foregroundStyle(.orange)
                Text("Without them you only see new questions while the app is open.").font(.footnote).foregroundStyle(.secondary)
                Button("Open Settings") { push.openSystemSettings() }
            }
        }
    }

    private var statusText: LocalizedStringKey {
        switch store.state.push {
        case .registered: "On"
        case .registering: "Registering…"
        case .noToken: "Waiting for Apple"
        case .noRelay: "No push relay configured"
        case .failed: "Registration failed"
        }
    }

    private var statusColor: Color {
        switch store.state.push {
        case .registered: .green
        case .registering, .noToken: .orange
        case .noRelay, .failed: .red
        }
    }
}

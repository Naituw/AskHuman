import SwiftUI
import AHCore
import AHProtocol

struct MacDetailScreen: View {
    let macId: String
    @Environment(AppStore.self) private var store
    @Environment(\.dismiss) private var dismiss
    @State private var renaming = false
    @State private var alias = ""
    @State private var confirmUnpair = false
    @State private var taking = false
    @State private var showMode = false
    @State private var problem: String?

    var body: some View {
        if let mac = store.macs.first(where: { $0.id == macId }) {
            List {
                Section {
                    LabeledContent("Name") {
                        Button(mac.name) {
                            alias = mac.alias ?? ""
                            renaming = true
                        }
                    }
                    if mac.alias != nil {
                        LabeledContent("Computer name", value: mac.macName)
                    }
                    DeviceIconMenuRow(
                        title: "Icon",
                        selected: DeviceIcon(wireValue: mac.iconOverride),
                        defaultIcon: DeviceIcon(wireValue: mac.macIcon),
                        defaultBadge: String(localized: "Default"),
                        fallback: .defaultComputer
                    ) { chosen in
                        Task { await store.setIcon(mac, to: chosen?.rawValue) }
                    }
                    .accessibilityIdentifier("mac-icon-picker")
                    LabeledContent("Status") {
                        HStack(spacing: 6) {
                            StatusDot(color: mac.isUpdating ? .secondary : mac.link.color)
                            if mac.isUpdating { Text("Updating…") } else if mac.update == "pending" { Text("Update pending") } else { Text(mac.link.title) }
                        }
                    }
                    if mac.isDirectMode || mac.link == .online {
                        LabeledContent("Connection") {
                            if mac.isDirectMode { Text("Direct mode") }
                            else { Text(mac.directConnected ? "Direct" : "Via broker") }
                        }
                        .accessibilityIdentifier("mac-connection-path")
                    }
                    if let seen = mac.lastSeenAt {
                        LabeledContent("Last seen") { Text("\(Text(seen, style: .relative)) ago") }
                    }
                    LabeledContent("Paired") { Text(mac.pairedAt, format: .dateTime.year().month().day()) }
                } footer: {
                    Text("The name and icon are only changed on this device.")
                        .accessibilityIdentifier("mac-detail")
                }

                Section {
                    LabeledContent("Waiting for you", value: "\(store.inboxRowCountsByMac[macId, default: 0])")
                    if let slot = mac.slot {
                        if slot.autoActivation {
                            LabeledContent("Questions go to") {
                                Text(slot.active ? "This device" : "Another channel")
                            }
                            if !slot.active {
                                Button {
                                    takeOver(mac)
                                } label: {
                                    HStack {
                                        Text("Send questions to this device")
                                        if taking { Spacer(); ProgressView() }
                                    }
                                }
                                .disabled(taking || mac.link != .online)
                                .accessibilityIdentifier("take-slot")
                            }
                        } else {
                            Label("Every question is sent to this device.", systemImage: "iphone.radiowaves.left.and.right")
                                .font(.footnote)
                        }
                    }
                    if let entry = store.away.macs.first(where: { $0.id == macId }), entry.supported {
                        Button {
                            showMode = true
                        } label: {
                            LabeledContent("Question mode") {
                                Text(AwayTexts.status(entry.mode))
                                Image(systemName: "chevron.right").font(.footnote)
                            }
                        }
                        .disabled(!entry.online)
                        .accessibilityIdentifier("computer-question-mode")
                    }
                } header: {
                    Text("Questions")
                }

                Section("Push notifications") {
                    LabeledContent("Registered on this computer") { Text(pushText(mac.pushStatus)) }
                }

                Section {
                    Button("Unpair this computer", role: .destructive) { confirmUnpair = true }
                } footer: {
                    Text("The computer is told, and its keys are removed from this device. You can pair again at any time.")
                }
            }
            .sheet(isPresented: $showMode) { AwayStartSheet(computerID: macId) }
            .navigationTitle(mac.name)
            .navigationBarTitleDisplayMode(.inline)
            .alert("Rename computer", isPresented: $renaming) {
                TextField(mac.macName, text: $alias)
                Button("Save") { Task { await store.rename(mac, to: alias) } }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("Leave it empty to use the computer’s own name.")
            }
            .alert("Could not switch", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) {
                Button("OK", role: .cancel) {}
            } message: {
                Text(problem ?? "")
            }
            .confirmationDialog("Unpair \(mac.name)?", isPresented: $confirmUnpair, titleVisibility: .visible) {
                Button("Unpair", role: .destructive) {
                    Task {
                        await store.unpair(mac)
                        dismiss()
                    }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("Usage already recorded this month is kept in the estimate.")
            }
        } else {
            ContentUnavailableView("This computer is no longer paired", systemImage: "desktopcomputer.slash")
        }
    }

    private func takeOver(_ mac: MacState) {
        taking = true
        Task {
            do { try await store.takeSlot(mac) } catch { problem = error.userMessage }
            taking = false
        }
    }

    private func pushText(_ status: String?) -> LocalizedStringKey {
        switch status {
        case "ok": "Yes"
        case "missing": "Not yet"
        case "gone": "Expired — refreshing"
        case "error": "Error"
        default: "Unknown"
        }
    }
}

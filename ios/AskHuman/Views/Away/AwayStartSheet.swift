import SwiftUI
import AHCore

/// The existing Agents toolbar slot opens the picker or ends one active mode.
struct AwayToolbarButton: View {
    @Binding var showSheet: Bool
    @Environment(AppStore.self) private var store
    @State private var ending = false
    @State private var problem = false

    var body: some View {
        let overview = store.away
        let on = !overview.active.isEmpty
        let paused = !overview.paused.isEmpty
        let manage = on && overview.singleActive?.online != true
        let label: LocalizedStringKey = manage ? "Manage" : paused ? "Resume AskHuman" : on ? "End away mode" : "Away & pause"
        let value: LocalizedStringKey = on ? "On" : "Off"
        Group {
            if on {
                Button(action: tap) { Image(systemName: manage ? "slider.horizontal.3" : paused ? "pause.fill" : "moon.fill") }
                    .buttonStyle(.borderedProminent)
                    .tint(paused ? AwayStyle.paused : AwayStyle.tint)
            } else {
                Button(action: tap) { Image(systemName: "moon") }
            }
        }
        .disabled(ending)
        .accessibilityLabel(label)
        .accessibilityIdentifier("away-moon")
        .accessibilityValue(value)
        .alert("Could not change question mode", isPresented: $problem) {
            Button("OK", role: .cancel) {}
        } message: {
            Text("The computer did not answer. Try again when it is online.")
        }
    }

    private func tap() {
        if let mac = store.away.singleActive, mac.online {
            ending = true
            Task {
                let failed = await store.setMode(.normal, macIds: [mac.id])
                ending = false
                if !failed.isEmpty { problem = true }
            }
        } else {
            showSheet = true
        }
    }
}

/// A single computer can be configured from its detail page. The toolbar can target several.
struct AwayStartSheet: View {
    var computerID: String?
    @State private var mode: ComputerMode = .away
    @State private var managing = false
    @State private var confirming = false
    @Environment(AppStore.self) private var store
    @Environment(\.dismiss) private var dismiss
    @State private var picked: Set<String> = []
    @State private var seeded = false
    @State private var note = ""
    @State private var sending = false
    @State private var problem: String?
    @FocusState private var noteFocused: Bool

    private var targets: [AwayOverview.Entry] {
        store.away.macs.filter { computerID == nil || $0.id == computerID }
    }

    private var selected: [AwayOverview.Entry] {
        targets.filter { picked.contains($0.id) && $0.canSet(mode) && $0.mode != mode }
    }

    private var tint: Color { mode == .away ? AwayStyle.tint : AwayStyle.paused }

    private var actionTitle: LocalizedStringKey {
        if managing { return "Choose computers and mode" }
        switch mode {
        case .away: return "Turn on away mode"
        case .paused: return "Pause AskHuman"
        case .normal: return targets.first?.mode == .away ? "End away mode" : "Resume AskHuman"
        }
    }

    var body: some View {
        let away = store.away
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if managing {
                        management
                    } else {
                        configuration(away)
                    }
                    if let problem {
                        Label(problem, systemImage: "exclamationmark.triangle")
                            .font(.footnote)
                            .foregroundStyle(.orange)
                            .accessibilityIdentifier("away-problem")
                    }
                }
                .readableWidth()
                .pageMargins()
                .padding(.vertical)
            }
            .background(Color(.systemGroupedBackground))
            .scrollDismissesKeyboard(.interactively)
            .navigationTitle(computerID == nil ? String(localized: "Away & pause") : targets.first?.name ?? "")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Image(systemName: "xmark") }
                        .accessibilityLabel("Close")
                        .accessibilityIdentifier("away-close")
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                Button(action: applySelection) {
                    Group {
                        if sending { ProgressView() } else { Text(actionTitle) }
                    }
                    .font(.headline)
                    .frame(maxWidth: .infinity)
                }
                .barPrimaryButton()
                .disabled((!managing && selected.isEmpty) || sending)
                .pageMargins()
                .padding(.vertical, 10)
                .accessibilityIdentifier("away-start")
            }
        }
        .tint(tint)
        .presentationDetents([.large])
        .onAppear {
            managing = computerID == nil && !away.active.isEmpty
            if computerID != nil, let current = targets.first { mode = current.mode }
            seed()
        }
        .onChange(of: mode) { _, _ in seed() }
        .onChange(of: away) { _, _ in if !seeded { seed() } }
        .confirmationDialog("Change question mode?", isPresented: $confirming, titleVisibility: .visible) {
            Button(actionTitle) { send(mode, ids: selected.map(\.id)) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(selected.map(\.name).joined(separator: ", "))
        }
    }

    private var management: some View {
        VStack(spacing: 12) {
            ForEach(targets) { mac in
                HStack {
                    VStack(alignment: .leading) {
                        Text(mac.name)
                        HStack {
                            Text(AwayTexts.status(mac.mode))
                            if !mac.online { Text("Last known · offline") }
                        }
                        .font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    if mac.online && mac.mode != .normal {
                        Button(mac.mode == .paused ? "Resume" : "End") { send(.normal, ids: [mac.id]) }
                            .disabled(sending)
                    }
                }
            }
        }
        .card()
    }

    @ViewBuilder private func configuration(_ away: AwayOverview) -> some View {
        if targets.contains(where: { $0.muteAll != nil }) || computerID != nil {
            Picker("Question mode", selection: $mode) {
                if computerID != nil { Text("Normal").tag(ComputerMode.normal) }
                Text("Away mode").tag(ComputerMode.away)
                if targets.contains(where: { $0.muteAll != nil }) { Text("Pause AskHuman").tag(ComputerMode.paused) }
            }
            .pickerStyle(.segmented)
            .disabled(sending)
            .accessibilityIdentifier("question-mode")
        }
        Group {
            switch mode {
            case .away:
                Text("Away mode automatically tells the Agent you’re away and asks it to use its own judgment. If it cannot continue, it asks again and you get a notification on this device and your computer.")
            case .paused:
                Text("Answer in the original chat or terminal for existing and new sessions. Resuming only affects new questions. Sessions you turned off stay off.")
            case .normal:
                Text("New questions follow your existing settings. Sessions you turned off stay off.")
            }
        }
        .font(.subheadline).foregroundStyle(.secondary).padding(.horizontal, 4)
        if targets.count > 1 { macs(away) }
        if !targets.contains(where: { $0.canSet(mode) }) {
            Label("No computer is online with away mode right now.", systemImage: "desktopcomputer.trianglebadge.exclamationmark")
                .font(.footnote).foregroundStyle(.orange).accessibilityIdentifier("away-none")
        }
        if mode == .away { noteCard }
        if mode == .paused {
            Text("Approvals, errors and native Codex questions may still appear. You can still answer pending questions.")
                .font(.footnote).foregroundStyle(.secondary).padding(.horizontal, 4)
        }
    }

    private func seed() {
        seeded = !targets.isEmpty
        picked = Set(targets.filter {
            $0.canSet(mode) && (targets.count == 1 || (mode == .away && $0.mode == .normal))
        }.map(\.id))
    }

    private func macs(_ away: AwayOverview) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Applies to these computers")
                .font(.subheadline.weight(.semibold))
                .padding(.bottom, 6)
            ForEach(Array(away.macs.enumerated()), id: \.element.id) { index, mac in
                if index > 0 { Divider() }
                macRow(mac)
            }
        }
        .card()
    }

    private func macRow(_ mac: AwayOverview.Entry) -> some View {
        let reason: LocalizedStringKey? = mode == .paused && mac.muteAll == nil
            ? "Update AskHuman on this computer first" : AwayTexts.unavailable(mac)
        let on = selected.contains { $0.id == mac.id }
        return Button {
            if on { picked.remove(mac.id) } else { picked.insert(mac.id) }
        } label: {
            HStack(spacing: 12) {
                Image(systemName: on ? "checkmark.circle.fill" : "circle")
                    .font(.title3)
                    .foregroundStyle(on ? tint : Color.secondary.opacity(0.5))
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: mac.name).foregroundStyle(reason == nil ? .primary : .secondary)
                    if let reason {
                        Text(reason).font(.caption).foregroundStyle(.secondary)
                    } else {
                        Text(mac.mode == .normal ? "Online" : AwayTexts.status(mac.mode)).font(.caption).foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(reason != nil || mac.mode == mode || sending)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityIdentifier("away-mac-\(mac.id)")
    }

    private var noteCard: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Note (optional)")
                .font(.subheadline.weight(.semibold))
            TextField("", text: $note, prompt: Text("Go with your best judgement; ask again if you are stuck"), axis: .vertical)
                .lineLimit(2...5)
                .focused($noteFocused)
                .padding(10)
                .background(Color(.tertiarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .onChange(of: note) { _, text in
                    if text.count > AwayNote.maxCharacters { note = String(text.prefix(AwayNote.maxCharacters)) }
                }
                .accessibilityIdentifier("away-note")
            Text("Every automatic reply carries this sentence while away mode is on.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .card()
    }

    private func applySelection() {
        if managing {
            managing = false
            seed()
        } else if mode != .normal && selected.contains(where: { $0.mode != .normal }) {
            confirming = true
        } else {
            send(mode, ids: selected.map(\.id))
        }
    }

    private func send(_ mode: ComputerMode, ids: [String]) {
        noteFocused = false
        sending = true
        problem = nil
        Task {
            let failed = await store.setMode(mode, macIds: ids, note: note)
            sending = false
            if failed.isEmpty {
                dismiss()
            } else if failed.count < ids.count {
                // Some are on: the strip shows, and the user is told which Mac did not take it.
                let names = store.away.macs.filter { failed.contains($0.id) }.map(\.name).joined(separator: ", ")
                problem = String(localized: "Not turned on for \(names): it did not answer.")
                picked.subtract(ids.filter { !failed.contains($0) })
            } else {
                problem = String(localized: "The computer did not answer. Try again when it is online.")
            }
        }
    }
}

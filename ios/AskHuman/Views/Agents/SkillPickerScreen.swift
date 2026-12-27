import SwiftUI
import AHCore
import AHProtocol

struct SkillPickerScreen: View {
    let composer: TaskComposer

    @Environment(AppStore.self) private var store
    @State private var query = ""

    var body: some View {
        let state = store.taskSkillsState(for: composer)
        let catalog: TaskSkills? = if case .ready(let catalog)? = state, catalog.status == "ok" { catalog } else { nil }
        let groups = SkillSlashHelper.groups(in: catalog?.skills ?? [], matching: query)
        List {
            if let catalog {
                if catalog.truncated == true {
                    Label("The computer could only send part of the skill list.", systemImage: "info.circle")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                if composer.selectedSkills.count >= Wire.maxTaskSkills {
                    Text("You can select up to \(Wire.maxTaskSkills) skills per task.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                ForEach(groups) { group in
                    Section {
                        ForEach(group.skills) { skill in row(skill) }
                    } header: {
                        Text(TaskTexts.skillScope(group.scope))
                    }
                }
            }
        }
        .emptyState {
            if groups.isEmpty { status(state) }
        }
        .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: Text("Search skills"))
        .navigationTitle("Skills")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button("Refresh skills", systemImage: "arrow.clockwise") {
                    store.loadTaskSkills(forceReload: true)
                }
                .labelStyle(.iconOnly)
                .accessibilityIdentifier("skill-picker-refresh")
            }
        }
        .accessibilityIdentifier("skill-picker")
    }

    @ViewBuilder
    private func status(_ state: TaskSkillsState?) -> some View {
        switch state {
        case .loading, nil:
            ProgressView("Loading skills…")
        case .ready(let catalog) where catalog.status == "ok":
            if catalog.skills.isEmpty {
                ContentUnavailableView("No skills available", systemImage: "sparkles")
            } else {
                ContentUnavailableView("No matching skills", systemImage: "magnifyingglass")
                    .allowsHitTesting(false)
            }
        default:
            ContentUnavailableView {
                Label("Could not load skills", systemImage: "exclamationmark.triangle")
            } actions: {
                Button("Try again") { store.loadTaskSkills(forceReload: true) }
            }
        }
    }

    private func row(_ skill: SkillOption) -> some View {
        let selected = composer.selectedSkills.contains(skill.name)
        return Button {
            composer.toggleSkill(skill.name)
        } label: {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: skill.displayName ?? "/\(skill.name)")
                        .foregroundStyle(Color.primary)
                    if skill.displayName != nil {
                        Text(verbatim: "/\(skill.name)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    if let detail = skill.description, !detail.isEmpty {
                        Text(verbatim: detail)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                    }
                    if skill.scope == .builtin {
                        Text(TaskTexts.skillScope(.builtin))
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(Color.secondary.opacity(0.1), in: Capsule())
                    }
                }
                Spacer(minLength: 0)
                if selected {
                    Image(systemName: "checkmark").foregroundStyle(.blue).fontWeight(.semibold)
                        .accessibilityHidden(true)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!selected && composer.selectedSkills.count >= Wire.maxTaskSkills)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("skill-option-\(skill.name)")
    }
}

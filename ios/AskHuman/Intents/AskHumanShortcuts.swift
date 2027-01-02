import AppIntents

/// Curated Siri, Spotlight, and Action Button shortcuts (8 entries, within Apple's 10-shortcut limit).
struct AskHumanShortcuts: AppShortcutsProvider {
    static var shortcutTileColor: ShortcutTileColor { .blue }

    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: SetAwayModeIntent(),
            phrases: [
                "Toggle Away Mode in \(.applicationName)",
                "Switch Away Mode in \(.applicationName)",
            ],
            shortTitle: "Toggle Away Mode",
            systemImageName: "moon.fill"
        )
        AppShortcut(
            intent: SetComputerModeIntent(),
            phrases: [
                "Set \(.applicationName) computer mode to \(\.$mode)",
                "Switch \(.applicationName) to \(\.$mode) mode",
            ],
            shortTitle: "Computer Mode",
            systemImageName: "slider.horizontal.3"
        )
        AppShortcut(
            intent: GetComputerStatusIntent(),
            phrases: [
                "Check my computers in \(.applicationName)",
                "Get computer status in \(.applicationName)",
            ],
            shortTitle: "Computer Status",
            systemImageName: "desktopcomputer"
        )
        AppShortcut(
            intent: GetPendingQuestionsIntent(),
            phrases: [
                "Any pending questions in \(.applicationName)?",
                "Check pending requests in \(.applicationName)",
            ],
            shortTitle: "Pending Requests",
            systemImageName: "tray.full"
        )
        AppShortcut(
            intent: GetActiveAgentsIntent(),
            phrases: [
                "Show active agents in \(.applicationName)",
                "Check active agents in \(.applicationName)",
            ],
            shortTitle: "Active Agents",
            systemImageName: "person.2.wave.2"
        )
        AppShortcut(
            intent: AddTodoIntent(),
            phrases: [
                "Add a todo in \(.applicationName)",
                "New todo in \(.applicationName)",
            ],
            shortTitle: "Add Todo",
            systemImageName: "checklist"
        )
        AppShortcut(
            intent: AcknowledgeAllNotesIntent(),
            phrases: [
                "Acknowledge all notes in \(.applicationName)",
                "Mark all notes received in \(.applicationName)",
            ],
            shortTitle: "Acknowledge All Notes",
            systemImageName: "checkmark.circle"
        )
        AppShortcut(
            intent: OpenNewTaskIntent(),
            phrases: [
                "Open a new task in \(.applicationName)",
                "Draft a new task in \(.applicationName)",
            ],
            shortTitle: "Open New Task",
            systemImageName: "square.and.pencil"
        )
    }
}

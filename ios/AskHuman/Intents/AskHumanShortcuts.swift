import AppIntents

/// Curated Siri, Spotlight, and Action Button shortcuts (8 entries, within Apple's 10-shortcut limit).
struct AskHumanShortcuts: AppShortcutsProvider {
    static var shortcutTileColor: ShortcutTileColor { .blue }

    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: SetAwayModeIntent(),
            phrases: [
                "Toggle away mode in \(.applicationName)",
                "Switch away mode in \(.applicationName)",
            ],
            shortTitle: "Away Mode",
            systemImageName: "moon.fill"
        )
        AppShortcut(
            intent: SetComputerModeIntent(),
            phrases: [
                "Set \(.applicationName) to \(\.$mode)",
                "Switch \(.applicationName) mode to \(\.$mode)",
            ],
            shortTitle: "Computer Mode",
            systemImageName: "slider.horizontal.3"
        )
        AppShortcut(
            intent: GetComputerStatusIntent(),
            phrases: [
                "Check status in \(.applicationName)",
                "Get computer status in \(.applicationName)",
                "How are my agents in \(.applicationName)",
            ],
            shortTitle: "Computer Status",
            systemImageName: "desktopcomputer"
        )
        AppShortcut(
            intent: GetPendingQuestionsIntent(),
            phrases: [
                "Check pending questions in \(.applicationName)",
                "Any pending questions in \(.applicationName)",
            ],
            shortTitle: "Pending Questions",
            systemImageName: "tray.full"
        )
        AppShortcut(
            intent: GetActiveAgentsIntent(),
            phrases: [
                "Check active agents in \(.applicationName)",
                "List agents in \(.applicationName)",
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
                "Acknowledge notes in \(.applicationName)",
                "Mark notes received in \(.applicationName)",
            ],
            shortTitle: "Acknowledge Notes",
            systemImageName: "checkmark.circle"
        )
        AppShortcut(
            intent: OpenNewTaskIntent(),
            phrases: [
                "Start a new task in \(.applicationName)",
                "New agent task in \(.applicationName)",
            ],
            shortTitle: "New Task",
            systemImageName: "square.and.pencil"
        )
    }
}

import AppIntents
import Foundation
import AHCore

// MARK: - Get Computer Status

struct GetComputerStatusIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Computer Status"
    static let description = IntentDescription(
        "Check online state, Away or Pause mode, pending questions, escalations, and working agents.",
        categoryName: "Status"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Devices", description: "Leave empty to check all paired devices.")
    var devices: [PairedDeviceEntity]?

    static var parameterSummary: some ParameterSummary {
        Summary("Get status of \(\.$devices)")
    }

    func perform() async throws -> some IntentResult & ReturnsValue<ComputerStatusEntity> & ProvidesDialog {
        let service = await IntentRuntime.service()
        do {
            let summary = try await service.computerStatus(targetMacIds: devices?.map(\.id))
            let entity = ComputerStatusEntity(summary: summary)
            return .result(value: entity, dialog: IntentFormatting.statusDialog(summary))
        } catch {
            throw IntentError.from(error)
        }
    }
}

// MARK: - Get Pending Questions

struct GetPendingQuestionsIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Pending Requests"
    static let description = IntentDescription(
        "List pending questions, confirmations, and notes waiting in your inbox.",
        categoryName: "Inbox"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Device", description: "Leave empty to check all paired devices.")
    var device: PairedDeviceEntity?

    @Parameter(title: "Include Notes", default: true)
    var includeNotes: Bool

    static var parameterSummary: some ParameterSummary {
        Summary("Get pending requests from \(\.$device)") {
            \.$includeNotes
        }
    }

    func perform() async throws -> some IntentResult & ReturnsValue<[PendingRequestEntity]> & ProvidesDialog {
        let service = await IntentRuntime.service()
        do {
            let report = try await service.pendingQuestions(macId: device?.id, includeNotes: includeNotes)
            let entities = report.items.map(PendingRequestEntity.init(snapshot:))
            return .result(value: entities, dialog: IntentFormatting.pendingQuestionsDialog(report, includeNotes: includeNotes))
        } catch {
            throw IntentError.from(error)
        }
    }
}

// MARK: - Get Active Agents

struct GetActiveAgentsIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Active Agents"
    static let description = IntentDescription(
        "List Agent sessions with optional device, agent type, and state filters. Active means waiting or working.",
        categoryName: "Agents"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Device", description: "Leave empty to check all paired devices.")
    var device: PairedDeviceEntity?

    @Parameter(title: "Agent Type")
    var agentKind: AgentKindOption?

    @Parameter(title: "State", default: .active)
    var state: AgentStateFilterOption

    static var parameterSummary: some ParameterSummary {
        Summary("Get agent sessions") {
            \.$device
            \.$agentKind
            \.$state
        }
    }

    func perform() async throws -> some IntentResult & ReturnsValue<[AgentSessionEntity]> & ProvidesDialog {
        let service = await IntentRuntime.service()
        do {
            let report = try await service.activeAgents(
                macId: device?.id, agentKind: agentKind?.rawValue, stateFilter: state.queryFilter
            )
            let entities = report.agents.map(AgentSessionEntity.init(snapshot:))
            return .result(value: entities, dialog: IntentFormatting.activeAgentsDialog(report))
        } catch {
            throw IntentError.from(error)
        }
    }
}

// MARK: - Add Todo

struct AddTodoIntent: AppIntent {
    static let title: LocalizedStringResource = "Add Todo"
    static let description = IntentDescription(
        "Add a todo to a project or your default Quick Todo project. Fails cleanly if unreachable.",
        categoryName: "Todos"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Todo")
    var text: String

    @Parameter(title: "Project", description: "Leave empty to use your default Quick Todo project.")
    var project: TodoProjectEntity?

    static var parameterSummary: some ParameterSummary {
        Summary("Add \(\.$text) to \(\.$project)")
    }

    func perform() async throws -> some IntentResult & ReturnsValue<TodoItemEntity> & ProvidesDialog {
        let service = await IntentRuntime.service()
        let target: TodoProjectTarget
        if let explicit = project {
            target = explicit.target
        } else {
            let resolution: TodoTargetResolution
            do {
                resolution = try await service.resolveTodoTarget(explicit: nil)
            } catch {
                throw IntentError.from(error)
            }
            // Request interactive project selection outside the generic catch so AppIntents handles
            // prompting and unattended cancellation natively.
            switch resolution {
            case .resolved(let resolved):
                target = resolved
            case .needsSelection:
                let chosen = try await $project.requestValue("Which project should this todo go to?")
                target = chosen.target
            }
        }

        do {
            let added = try await service.addTodo(text: text, project: target)
            let entity = TodoItemEntity(added: added)
            return .result(
                value: entity,
                dialog: "Added to \(added.project.projectName)."
            )
        } catch IntentServiceError.timedOut {
            throw IntentError("Couldn’t confirm whether the todo was added. Check the project before trying again.")
        } catch {
            throw IntentError.from(error)
        }
    }
}

// MARK: - Get Todos

struct GetTodosIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Todos"
    static let description = IntentDescription(
        "Fetch open todos from a project or your default Quick Todo project.",
        categoryName: "Todos"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Project", description: "Leave empty to use your default Quick Todo project.")
    var project: TodoProjectEntity?

    @Parameter(title: "Include Completed", default: false)
    var includeCompleted: Bool

    static var parameterSummary: some ParameterSummary {
        Summary("Get todos from \(\.$project)") {
            \.$includeCompleted
        }
    }

    func perform() async throws -> some IntentResult & ReturnsValue<[TodoItemEntity]> & ProvidesDialog {
        let service = await IntentRuntime.service()
        let target: TodoProjectTarget
        if let explicit = project {
            target = explicit.target
        } else {
            let resolution: TodoTargetResolution
            do {
                resolution = try await service.resolveTodoTarget(explicit: nil)
            } catch {
                throw IntentError.from(error)
            }
            switch resolution {
            case .resolved(let resolved):
                target = resolved
            case .needsSelection:
                let chosen = try await $project.requestValue("Which project’s todos would you like to get?")
                target = chosen.target
            }
        }

        do {
            let result = try await service.getTodos(project: target, includeCompleted: includeCompleted)
            let entities = result.items.map(TodoItemEntity.init(snapshot:))
            return .result(
                value: entities,
                dialog: IntentFormatting.todosDialog(result, includeCompleted: includeCompleted)
            )
        } catch {
            throw IntentError.from(error)
        }
    }
}

// MARK: - Complete Todo

struct CompleteTodoIntent: AppIntent {
    static let title: LocalizedStringResource = "Complete Todo"
    static let description = IntentDescription(
        "Mark a todo as completed on its paired device or via iCloud sync.",
        categoryName: "Todos"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Todo")
    var todo: TodoItemEntity

    @Parameter(title: "Project", description: "Optional project used when manually browsing todos to complete.")
    var project: TodoProjectEntity?

    static var parameterSummary: some ParameterSummary {
        Summary("Complete \(\.$todo)") {
            \.$project
        }
    }

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let service = await IntentRuntime.service()
        do {
            let outcome = try await service.completeTodo(project: todo.projectTarget, todoId: todo.todoId)
            switch outcome {
            case .completed:
                let preview = IntentFormatting.truncatedPreview(todo.text)
                return .result(dialog: "Completed “\(preview)”.")
            case .notOpen:
                return .result(dialog: "This todo is no longer open.")
            }
        } catch {
            throw IntentError.from(error)
        }
    }
}

// MARK: - Acknowledge All Notes

struct AcknowledgeAllNotesIntent: AppIntent {
    static let title: LocalizedStringResource = "Acknowledge All Notes"
    static let description = IntentDescription(
        "Mark non-blocking notes and away reports as received without affecting interactive questions or running agents.",
        categoryName: "Inbox"
    )
    static let openAppWhenRun = false

    @Parameter(title: "Devices", description: "Leave empty to acknowledge notes across all paired devices.")
    var devices: [PairedDeviceEntity]?

    static var parameterSummary: some ParameterSummary {
        Summary("Acknowledge all notes on \(\.$devices)")
    }

    func perform() async throws -> some IntentResult & ReturnsValue<Int> & ProvidesDialog {
        let service = await IntentRuntime.service()
        do {
            let report = try await service.acknowledgeAllNotes(targetMacIds: devices?.map(\.id))
            return .result(value: report.acknowledgedCount, dialog: IntentFormatting.acknowledgeNotesDialog(report))
        } catch {
            throw IntentError.from(error)
        }
    }
}

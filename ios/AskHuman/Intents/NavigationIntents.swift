import AppIntents
import Foundation
import AHCore

// MARK: - Open AskHuman Section

struct OpenAskHumanSectionIntent: AppIntent {
    static let title: LocalizedStringResource = "Open AskHuman Section"
    static let description = IntentDescription(
        "Open AskHuman directly to Inbox, Agents, Todos, History, or Connect.",
        categoryName: "Navigation"
    )
    static let openAppWhenRun = true

    @Parameter(title: "Section", default: .inbox)
    var section: AppSectionOption

    static var parameterSummary: some ParameterSummary {
        Summary("Open \(\.$section) in AskHuman")
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        let store = await IntentRuntime.foregroundStore()
        store.tab = section.appTab
        return .result()
    }
}

// MARK: - Open Pending Question

struct OpenPendingQuestionIntent: AppIntent {
    static let title: LocalizedStringResource = "Open Pending Question"
    static let description = IntentDescription(
        "Open a specific pending request in AskHuman, or jump to the top visible item in Inbox.",
        categoryName: "Navigation"
    )
    static let openAppWhenRun = true

    @Parameter(title: "Request", description: "Leave empty to open the top visible item in Inbox.")
    var request: PendingRequestEntity?

    static var parameterSummary: some ParameterSummary {
        Summary("Open \(\.$request)")
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        let store = await IntentRuntime.foregroundStore()
        if let request {
            store.open(macId: request.macId, requestId: request.requestId)
        } else {
            store.openTopPendingRequest()
        }
        return .result()
    }
}

// MARK: - Open Agent Session

struct OpenAgentSessionIntent: AppIntent {
    static let title: LocalizedStringResource = "Open Agent Session"
    static let description = IntentDescription(
        "Open an Agent session's live view in AskHuman.",
        categoryName: "Navigation"
    )
    static let openAppWhenRun = true

    @Parameter(title: "Session")
    var session: AgentSessionEntity

    static var parameterSummary: some ParameterSummary {
        Summary("Open \(\.$session)")
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        let store = await IntentRuntime.foregroundStore()
        store.openAgent(macId: session.macId, agentKey: session.agentKey)
        return .result()
    }
}

// MARK: - Open New Task (Safe Prefill Only)

struct OpenNewTaskIntent: AppIntent {
    static let title: LocalizedStringResource = "Open New Task"
    static let description = IntentDescription(
        "Open the New Task form with an optional device and prompt prefilled. Workspace, permissions, and Face ID confirmation stay manual.",
        categoryName: "Agents"
    )
    static let openAppWhenRun = true

    @Parameter(title: "Device", description: "Leave empty to use your last used eligible device.")
    var device: PairedDeviceEntity?

    @Parameter(title: "Prompt")
    var prompt: String?

    static var parameterSummary: some ParameterSummary {
        Summary("Open New Task on \(\.$device)") {
            \.$prompt
        }
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        let store = await IntentRuntime.foregroundStore()
        let outcome = store.openNewTask(macId: device?.id, prompt: prompt)
        if let error = IntentError.from(outcome) {
            throw error
        }
        return .result()
    }
}

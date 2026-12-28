import Foundation
import AHProtocol

/// Words for the codes a Mac gives when it cannot start a task.
enum TaskTexts {
    /// Why a Mac offers no task form.
    static func blocked(_ reason: String?) -> String {
        switch reason {
        case "disabled": String(localized: "Agent tasks are turned off in AskHuman Settings on the target device.")
        case "notReady": String(localized: "To start tasks, run the AskHuman background service in “Always running” mode on the target device.")
        case "noTerminal": String(localized: "No supported terminal, desktop app or connected Agent host is available on the target device. On headless Linux, install tmux.")
        case "noWorkspace": String(localized: "The target device has no workspace to start a task in yet. Open a project with an Agent first.")
        case "noAgent": String(localized: "No Agent on the target device is ready to start tasks.")
        case "timeout": String(localized: "The device did not answer in time.")
        default: String(localized: "The target device cannot start tasks right now.")
        }
    }

    /// Why a task that was sent did not start.
    static func failure(_ reason: String?) -> String {
        switch reason {
        case "connection": String(localized: "The connection dropped. The device may or may not have received the task.")
        case "disabled", "notReady", "noTerminal": blocked(reason)
        case "workspaceGone": String(localized: "The workspace folder no longer exists on the device.")
        case "agentNotReady": String(localized: "The Agent is not ready on the device.")
        case "permissionChanged": String(localized: "The permission setting on the device changed. Open the form again.")
        case "todoGone": String(localized: "That TODO is gone from the device.")
        case "modelUnavailable": String(localized: "The Agent on the device no longer offers that model. Open the form again and choose another.")
        case "effortUnavailable": String(localized: "That effort is not available for the chosen model. Open the form again and choose another.")
        case "skillUnavailable": String(localized: "A selected skill is no longer available on the device. Refresh the skill list and check your selection.")
        case "attachment": String(localized: "The task attachments are not available. Your task was not started. Please try again.")
        case "attachmentsUnsupported": String(localized: "Update AskHuman on the target device to start tasks with attachments.")
        case "maxRequired": String(localized: "That model needs Max, which this task does not allow. Turn on Allow Max or choose another model.")
        case "speedUnavailable": String(localized: "That speed is no longer available on the device. Open the form again and choose another.")
        case "markInvalid": String(localized: "The device did not accept the mark of this task. Check its symbol and label.")
        case "terminalFailed": String(localized: "The device could not open a terminal for the Agent.")
        case "invalid": String(localized: "The device did not accept this task.")
        case .some(let text) where !text.isEmpty: text
        default: String(localized: "The Agent could not be started.")
        }
    }

    static func skillScope(_ scope: SkillScope) -> String {
        switch scope {
        case .project: String(localized: "Project")
        case .user: String(localized: "User")
        case .plugin: String(localized: "Plugin")
        case .builtin: String(localized: "Built-in")
        }
    }

    static func skillDeliveryNote(_ mode: SkillDeliveryMode?, count: Int) -> String? {
        switch mode {
        case .firstNativeRestGuided where count >= 2:
            String(localized: "The Agent expands the first skill and receives reading instructions for the rest.")
        case .guidedAll where count >= 1:
            String(localized: "The Agent receives reading instructions for the selected skills.")
        default:
            nil
        }
    }

    // MARK: model and effort

    /// The name of a reasoning effort: the levels the Agents document, else the code as the Mac gave it.
    static func effort(_ id: String) -> String {
        switch id {
        case "none": String(localized: "None")
        case "minimal": String(localized: "Minimal")
        case "low": String(localized: "Low")
        case "medium": String(localized: "Medium")
        case "high": String(localized: "High")
        case "xhigh": String(localized: "Extra high")
        case "max": String(localized: "Max")
        default: id.prefix(1).uppercased() + id.dropFirst()
        }
    }

    /// What the new task form calls "Default" for the effort: with the level it stands for, when known.
    static func defaultEffort(_ level: String?) -> String {
        guard let level else { return String(localized: "Default") }
        return String(localized: "Default (\(effort(level)))")
    }

    /// "Model: Opus · Effort: High" for what was picked in the form; "Default" stands for what was left alone.
    static func pick(modelLabel: String?, effort id: String?) -> String {
        var parts = [String(localized: "Model: \(modelLabel ?? String(localized: "Default"))")]
        if let id { parts.append(String(localized: "Effort: \(effort(id))")) }
        return parts.joined(separator: " · ")
    }

    /// "Model: x · Effort: y" for what an Agent session runs with; `nil` when the Mac told neither.
    static func running(model: String?, reasoning: String?) -> String? {
        var parts: [String] = []
        if let model { parts.append(String(localized: "Model: \(model)")) }
        if let reasoning { parts.append(String(localized: "Effort: \(effort(reasoning))")) }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    /// Compact single-line model summary for message headers, e.g. "GPT-5.4 (High)".
    static func compactModel(model: String?, reasoning: String?) -> String? {
        let m = model?.trimmingCharacters(in: .whitespacesAndNewlines)
        let r = reasoning?.trimmingCharacters(in: .whitespacesAndNewlines)
        let hasModel = m.map { !$0.isEmpty } ?? false
        let hasReasoning = r.map { !$0.isEmpty } ?? false
        switch (hasModel, hasReasoning) {
        case (true, true): return "\(m!) (\(effort(r!)))"
        case (true, false): return m!
        case (false, true): return effort(r!)
        case (false, false): return nil
        }
    }

    /// Format a token count concisely (`56.0k`, `1.2M`, `850`).
    static func tokenCount(_ value: UInt64) -> String {
        if value >= 1_000_000 {
            return String(format: "%.1fM", Double(value) / 1_000_000)
        }
        if value >= 1_000 {
            return String(format: "%.1fk", Double(value) / 1_000)
        }
        return "\(value)"
    }

    /// Extract the raw session id from an `agentKey` (`{kind}:{sessionId}`).
    static func sessionId(from agentKey: String?) -> String? {
        guard let agentKey, let colon = agentKey.firstIndex(of: ":") else { return nil }
        let raw = agentKey[agentKey.index(after: colon)...].trimmingCharacters(in: .whitespacesAndNewlines)
        return raw.isEmpty ? nil : raw
    }
}

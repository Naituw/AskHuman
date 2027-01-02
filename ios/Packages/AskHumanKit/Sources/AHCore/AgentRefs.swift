import Foundation
import AHMarkdown
import AHProtocol

/// Live or historical standing of an Agent session referenced inside a message (`docs/specs/agent-refs.md` §3.2).
public enum AgentRefState: String, Codable, Equatable, Hashable, Sendable {
    case working, waiting, idle, ended, gone

    public init(wire: String) {
        self = AgentRefState(rawValue: wire) ?? .gone
    }
}

/// One resolved inline Agent session reference ready for WebMarkdown (`options.agentRefs`) and tap routing
/// (`docs/specs/agent-refs.md` §3, §7).
public struct AgentRefEntry: Codable, Equatable, Hashable, Sendable {
    public var agentKind: String
    public var title: String?
    public var state: AgentRefState
    public var resolvedId: String?
    @OmitFalse public var ambiguous: Bool

    public init(
        agentKind: String,
        title: String? = nil,
        state: AgentRefState,
        resolvedId: String? = nil,
        ambiguous: Bool = false
    ) {
        self.agentKind = agentKind
        self.title = title
        self.state = state
        self.resolvedId = resolvedId
        self.ambiguous = ambiguous
    }

    /// Whether tapping this reference should navigate to `AgentDetailScreen`.
    public var isTappable: Bool {
        state != .gone && !ambiguous && resolvedId != nil
    }
}

/// Resolved inline Agent session references for a message, merging live `AppStore` agents for `macId`
/// over the message's pinned `RefView` sidecars (`docs/specs/agent-refs.md` §3, §7).
public struct AgentRefs: Equatable, Sendable {
    private struct LiveAgent: Equatable, Sendable {
        let key: String
        let kind: String
        let sessionId: String
        let state: AgentRefState
        let title: String?
    }

    /// The Mac that owns the referenced sessions (the one the message came from).
    public var macId: String
    /// Resolved sidecar entries keyed by normalized `"<kind>:<id_or_prefix>"`.
    public private(set) var entries: [String: AgentRefEntry]
    private var liveAgents: [LiveAgent]

    public init(macId: String, refs: [RefView], liveAgents: [AgentItem]) {
        self.macId = macId
        let snapshots: [LiveAgent] = liveAgents.compactMap { item in
            guard item.macId == macId else { return nil }
            let kind = item.view.kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let sessionId = item.view.sessionId.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !kind.isEmpty, !sessionId.isEmpty else { return nil }
            return LiveAgent(
                key: item.agentKey,
                kind: kind,
                sessionId: sessionId,
                state: Self.liveState(of: item.view.state),
                title: Self.cleanTitle(item.view.title) ?? Self.cleanTitle(item.view.spawnLabel)
            )
        }
        self.liveAgents = snapshots

        var merged: [String: AgentRefEntry] = [:]
        for ref in refs where ref.kind == "agent" {
            let parsed = AgentRefLink.parseKey(ref.id)
            let key = parsed?.key ?? ref.id
            let kind = ref.agentKind?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                ?? parsed?.kind.rawValue
                ?? ""
            let pinnedTitle = Self.cleanTitle(ref.title)

            if ref.ambiguous {
                merged[key] = AgentRefEntry(
                    agentKind: kind,
                    title: nil,
                    state: .gone,
                    resolvedId: nil,
                    ambiguous: true
                )
                continue
            }

            if let pinnedResolvedId = ref.resolvedId?.trimmingCharacters(in: .whitespacesAndNewlines), !pinnedResolvedId.isEmpty {
                if let live = Self.findExact(resolvedId: pinnedResolvedId, in: snapshots) {
                    merged[key] = AgentRefEntry(
                        agentKind: live.kind,
                        title: live.title ?? pinnedTitle,
                        state: live.state,
                        resolvedId: live.key,
                        ambiguous: false
                    )
                } else {
                    // Session is evicted or the Mac is offline: keep historical title & pinned ID,
                    // but report `gone` so tapping never navigates to a missing AgentDetailScreen.
                    merged[key] = AgentRefEntry(
                        agentKind: kind,
                        title: pinnedTitle,
                        state: .gone,
                        resolvedId: pinnedResolvedId,
                        ambiguous: false
                    )
                }
                continue
            }

            if let parsed {
                merged[key] = Self.resolveTarget(parsed, fallbackTitle: pinnedTitle, in: snapshots)
            } else {
                merged[key] = AgentRefEntry(
                    agentKind: kind,
                    title: pinnedTitle,
                    state: .gone,
                    resolvedId: nil,
                    ambiguous: false
                )
            }
        }
        self.entries = merged
    }

    public var isEmpty: Bool { entries.isEmpty }

    /// Resolve one parsed target (used when a user taps a link or when rendering links not pre-listed in `refs`).
    public func resolve(_ target: AgentRefLink.Target) -> AgentRefEntry {
        if let entry = entries[target.key] {
            return entry
        }
        return Self.resolveTarget(target, fallbackTitle: nil, in: liveAgents)
    }

    /// Map passed to WebMarkdown `options.agentRefs` for `text`: includes all pinned sidecar entries
    /// plus any inline `askhuman://agent/...` links present in `text` resolved against live agents.
    public func webEntries(for text: String) -> [String: AgentRefEntry] {
        var result = entries
        if AgentRefLink.mayContain(text) {
            for found in AgentRefLink.find(in: text) where result[found.target.key] == nil {
                result[found.target.key] = Self.resolveTarget(found.target, fallbackTitle: nil, in: liveAgents)
            }
        }
        return result
    }

    // MARK: private helpers

    private static func liveState(of raw: String) -> AgentRefState {
        switch raw {
        case "working": .working
        case "waiting": .waiting
        case "idle": .idle
        case "ended": .ended
        default: .idle
        }
    }

    private static func cleanTitle(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let collapsed = raw.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return collapsed.isEmpty ? nil : collapsed
    }

    private static func findExact(resolvedId: String, in liveAgents: [LiveAgent]) -> LiveAgent? {
        if let direct = liveAgents.first(where: { $0.key == resolvedId }) {
            return direct
        }
        guard let colon = resolvedId.firstIndex(of: ":") else { return nil }
        let kind = resolvedId[..<colon].lowercased()
        let sessionId = String(resolvedId[resolvedId.index(after: colon)...])
        return liveAgents.first { $0.kind == kind && $0.sessionId == sessionId }
    }

    private static func resolveTarget(
        _ target: AgentRefLink.Target,
        fallbackTitle: String?,
        in liveAgents: [LiveAgent]
    ) -> AgentRefEntry {
        let kind = target.kind.rawValue
        // Exact match wins unconditionally over prefix matches (docs/specs/agent-refs.md §3.1).
        if let exact = liveAgents.first(where: { $0.kind == kind && $0.sessionId == target.id }) {
            return AgentRefEntry(
                agentKind: exact.kind,
                title: exact.title ?? fallbackTitle,
                state: exact.state,
                resolvedId: exact.key,
                ambiguous: false
            )
        }
        let matches = liveAgents.filter { $0.kind == kind && $0.sessionId.hasPrefix(target.id) }
        switch matches.count {
        case 1:
            let live = matches[0]
            return AgentRefEntry(
                agentKind: live.kind,
                title: live.title ?? fallbackTitle,
                state: live.state,
                resolvedId: live.key,
                ambiguous: false
            )
        case 2...:
            return AgentRefEntry(
                agentKind: kind,
                title: nil,
                state: .gone,
                resolvedId: nil,
                ambiguous: true
            )
        default:
            return AgentRefEntry(
                agentKind: kind,
                title: fallbackTitle,
                state: .gone,
                resolvedId: nil,
                ambiguous: false
            )
        }
    }
}

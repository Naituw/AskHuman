import Foundation
import AHProtocol
import AHCore
import AHStore

/// Sample inline Agent session references (`[label](askhuman://agent/<kind>:<id>)`, docs/specs/agent-refs.md)
/// covering all 7 official Agent kinds, all 5 states (`working`, `waiting`, `idle`, `ended`, `gone`),
/// live title override, ambiguous prefix fail-closed rendering, and a matching History entry.
extension MockData {
    public static let agentRefsRequestId = "req-agent-refs"
    public static let agentRefAntigravityKey = "antigravity:ag-track-lead"
    public static let agentRefGrokKey = "grok:grok-bench-01"
    public static let agentRefPiKey = "pi:pi-ext-01"
    public static let agentRefDshKey = "dsh:dsh-plugin-v2"

    private static let agentRefsProject = ProjectRef(
        key: "proj-humaninloop", name: "HumanInLoop", repo: "github.com/naituw/askhuman"
    )

    private static func makeAgentRefItem(
        mac: MacState,
        key: String,
        kindLabel: String,
        title: String,
        state: String,
        startedAgo: TimeInterval,
        activeAgo: TimeInterval,
        elapsed: UInt64 = 300,
        steps: UInt64 = 8,
        tool: String? = nil,
        now: Date
    ) -> AgentItem {
        let parts = key.split(separator: ":", maxSplits: 1).map(String.init)
        let view = AgentView(
            key: key,
            kind: parts[0],
            kindLabel: kindLabel,
            sessionId: parts[1],
            title: title,
            project: agentRefsProject,
            state: state,
            startedAt: ms(now.addingTimeInterval(-startedAgo)),
            lastActivityAt: ms(now.addingTimeInterval(-activeAgo)),
            activeElapsedSecs: elapsed,
            turnSteps: steps,
            currentTool: tool,
            canInterject: CanInterject(ok: state == "working", reason: state == "ended" ? "ended" : state == "working" ? nil : "notWorking"),
            followed: state == "working"
        )
        return AgentItem(macId: mac.id, macName: mac.name, view: view)
    }

    /// Live sessions on Home MacBook Pro backing the `agentRefs` scenario so chips show live titles
    /// and tapping any active or ended chip navigates straight into `AgentDetailScreen`.
    public static func agentRefsAgents(now: Date = Date()) -> [AgentItem] {
        let home = macs(now: now, messageRefs: true, agentRefs: true)[0]
        return agents(now: now) + [
            makeAgentRefItem(
                mac: home, key: agentRefAntigravityKey, kindLabel: "Antigravity",
                title: "协调多轨道发布与合并", state: "working",
                startedAgo: 900, activeAgo: 4, elapsed: 840, steps: 19, tool: "Edit: WebPage.swift", now: now
            ),
            makeAgentRefItem(
                mac: home, key: agentRefGrokKey, kindLabel: "Grok",
                title: "Benchmark relay throughput", state: "working",
                startedAgo: 620, activeAgo: 8, elapsed: 540, steps: 11, tool: "Shell: cargo test", now: now
            ),
            makeAgentRefItem(
                mac: home, key: agentRefPiKey, kindLabel: "Pi",
                title: "Audit Pi title sync extension", state: "idle",
                startedAgo: 3_600, activeAgo: 480, elapsed: 600, steps: 7, now: now
            ),
            makeAgentRefItem(
                mac: home, key: agentRefDshKey, kindLabel: "DeepSeek Harness",
                title: "重构 DeepSeek Harness 插件桥", state: "ended",
                startedAgo: 12_000, activeAgo: 3_900, elapsed: 1_400, steps: 24, now: now
            ),
        ]
    }

    /// A request showcasing all 7 Agent brand logos, all 5 states, live title substitution,
    /// evicted historical title (`gone`), and fail-closed ambiguous prefix rendering.
    public static func agentRefsAsk(now: Date = Date()) -> RequestView {
        func ref(_ label: String, _ key: String) -> String { "[\(label)](askhuman://agent/\(key))" }
        let message = [
            "## 协作会话进展",
            "",
            "主控会话 " + ref("旧标题：主控", "antigravity:ag-track") + " 正在推进本周发布，各子轨道实时状态如下：",
            "",
            "- 工作中：" + ref("弹窗测试", "claude:cc-flaky") + " 与 " + ref("压测脚本", "grok:grok-bench-01"),
            "- 等待回复：" + ref("数据库迁移", "cursor:cur-migrate"),
            "- 空闲：" + ref("发布说明草稿", "codex:cdx-notes") + " 与 " + ref("扩展审计", "pi:pi-ext-01"),
            "- 已结束（可查看）：" + ref("旧插件桥", "dsh:dsh-plugin-v2"),
            "- 已归档：" + ref("历史脚本", "codex:old-evicted-01"),
            "- 前缀冲突：" + ref("同名会话", "claude:dup9"),
            "",
            "轻点任意活跃或已结束会话即可直接进入详情页。",
        ].joined(separator: "\n")

        let sidecars: [RefView] = [
            RefView(
                kind: "agent", id: "antigravity:ag-track", state: "working",
                resolvedId: agentRefAntigravityKey, agentKind: "antigravity", title: "快照旧标题"
            ),
            RefView(
                kind: "agent", id: "claude:cc-flaky", state: "working",
                resolvedId: workingAgentKey, agentKind: "claude", title: "Fix flaky popup tests"
            ),
            RefView(
                kind: "agent", id: "grok:grok-bench-01", state: "working",
                resolvedId: agentRefGrokKey, agentKind: "grok", title: "Benchmark relay throughput"
            ),
            RefView(
                kind: "agent", id: "cursor:cur-migrate", state: "waiting",
                resolvedId: waitingAgentKey, agentKind: "cursor", title: "Plan the users table migration"
            ),
            RefView(
                kind: "agent", id: "codex:cdx-notes", state: "idle",
                resolvedId: idleAgentKey, agentKind: "codex", title: "Write release notes for v0.9"
            ),
            RefView(
                kind: "agent", id: "pi:pi-ext-01", state: "idle",
                resolvedId: agentRefPiKey, agentKind: "pi", title: "Audit Pi title sync extension"
            ),
            RefView(
                kind: "agent", id: "dsh:dsh-plugin-v2", state: "ended",
                resolvedId: agentRefDshKey, agentKind: "dsh", title: "重构 DeepSeek Harness 插件桥"
            ),
            RefView(
                kind: "agent", id: "codex:old-evicted-01", state: "gone",
                resolvedId: "codex:old-evicted-01-archive", agentKind: "codex", title: "Archived v0.8 migration script"
            ),
            RefView(
                kind: "agent", id: "claude:dup9", state: "gone",
                agentKind: "claude", ambiguous: true
            ),
        ]

        return RequestView(
            id: agentRefsRequestId,
            kind: "ask",
            createdAt: ms(now.addingTimeInterval(-25)),
            agent: AgentRef(kind: "antigravity", label: "Antigravity"),
            project: agentRefsProject,
            sessionTitle: "多会话协作进展汇报",
            agentKey: agentRefAntigravityKey,
            source: "antigravity",
            contentHash: hash("agent-refs"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: message, files: []),
                questions: [
                    QuestionView(
                        text: "要先处理 " + ref("数据库迁移", "cursor:cur-migrate") + " 的提问，还是先合并测试？",
                        options: [
                            OptionView(text: "先处理迁移提问", recommended: true),
                            OptionView(text: "继续跑完测试", recommended: false),
                        ]
                    ),
                ],
                selectOnly: false,
                single: true
            ),
            refs: sidecars
        )
    }

    public static func agentRefsInbox(now: Date = Date()) -> [InboxItem] {
        items([(homeMacId, "Home MacBook Pro", agentRefsAsk(now: now), true, -25)], now: now)
    }

    public static func agentRefsHistoryEntry(now: Date = Date()) -> HistoryEntry {
        let view = RequestView(
            id: "req-history-agent-refs",
            kind: "ask",
            createdAt: ms(now.addingTimeInterval(-3_600)),
            agent: AgentRef(kind: "codex", label: "Codex"),
            project: agentRefsProject,
            sessionTitle: "Review Stage 1 ref contracts",
            agentKey: idleAgentKey,
            source: "codex",
            contentHash: hash("history-agent-refs"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(
                    text: "已核对 [主控会话](askhuman://agent/antigravity:ag-track-lead) 与已归档的 [历史迁移](askhuman://agent/codex:old-evicted-01)。",
                    files: []
                ),
                questions: [
                    QuestionView(text: "确认继续进入 Stage 2 吗？", options: [
                        OptionView(text: "确认", recommended: true),
                        OptionView(text: "稍后", recommended: false),
                    ]),
                ],
                selectOnly: false,
                single: true
            ),
            refs: [
                RefView(
                    kind: "agent", id: "antigravity:ag-track-lead", state: "working",
                    resolvedId: agentRefAntigravityKey, agentKind: "antigravity", title: "协调多轨道发布与合并"
                ),
                RefView(
                    kind: "agent", id: "codex:old-evicted-01", state: "gone",
                    resolvedId: "codex:old-evicted-01-archive", agentKind: "codex", title: "Archived v0.8 migration script"
                ),
            ]
        )
        return HistoryEntry(
            id: CachedRequest.key(homeMacId, view.id),
            macId: homeMacId,
            macName: "Home MacBook Pro",
            request: view,
            outcome: .answered,
            answers: [AnswerItem(q: 0, sel: [0])],
            receivedAt: now.addingTimeInterval(-3_600),
            finishedAt: now.addingTimeInterval(-3_540)
        )
    }
}
